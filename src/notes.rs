//! Free-text notes in `$XDG_DATA_HOME/glasspane/notes.txt` (plain UTF-8 text,
//! atomic rewrite on save, shared with the play history's atomic_write). The
//! timers panel keeps its presets (timers.json) in the same kind of store.

use std::path::PathBuf;

use gtk4::glib;

/// Largest notes file read into memory. A bigger file is treated as
/// unreadable: it is not loaded and never overwritten this run, so a huge
/// file cannot be destroyed by an empty in-memory copy.
pub const MAX_NOTES_BYTES: u64 = 1024 * 1024;

pub struct Notes {
    path: PathBuf,
    text: String,
    dirty: bool,
    /// The file exists but couldn't be read (or is over the cap): never save
    /// over it this run.
    read_failed: bool,
    /// An edit over the cap was dropped: the textarea shows text that will
    /// never be saved, so the panel must say so.
    rejected: bool,
    /// The last save attempt failed (disk full, no write permission, the
    /// outside version could not be backed up): the edits are only in
    /// memory, so the panel must not claim "saved automatically".
    save_failed: bool,
    /// (mtime, len) of the file as last seen by us (on load or after a save);
    /// `None` = the file did not exist. Used to notice outside edits.
    stamp: Option<(std::time::SystemTime, u64)>,
}

/// The file's (mtime, len), or `None` when it does not exist.
fn stamp_of(path: &std::path::Path) -> Option<(std::time::SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

impl Notes {
    /// Notes at the default path: `$XDG_DATA_HOME/glasspane/notes.txt`.
    pub fn open_default() -> Notes {
        Notes::open(glib::user_data_dir().join("glasspane").join("notes.txt"))
    }

    /// Loads the file (any bytes are valid notes, decoded lossily); a missing
    /// file means empty notes. Any other read error, or a file over the size
    /// cap, disables saving for this run. Never panics.
    pub fn open(path: PathBuf) -> Notes {
        let mut text = String::new();
        let mut read_failed = false;
        // Bound the read itself: check the size before reading, so a huge
        // file at the path cannot consume memory on startup.
        match std::fs::metadata(&path) {
            Ok(meta) if meta.len() > MAX_NOTES_BYTES => {
                eprintln!(
                    "glasspane: {} is over the {} MiB cap; not loading or saving it this run",
                    path.display(),
                    MAX_NOTES_BYTES / (1024 * 1024),
                );
                read_failed = true;
            }
            Ok(_) => match std::fs::read(&path) {
                Ok(bytes) => text = String::from_utf8_lossy(&bytes).into_owned(),
                Err(e) => {
                    eprintln!(
                        "glasspane: could not read {}: {e}; not saving it this run",
                        path.display()
                    );
                    read_failed = true;
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                eprintln!(
                    "glasspane: could not read {}: {e}; not saving it this run",
                    path.display()
                );
                read_failed = true;
            }
        }
        let stamp = if read_failed { None } else { stamp_of(&path) };
        Notes {
            path,
            text,
            dirty: false,
            read_failed,
            rejected: false,
            save_failed: false,
            stamp,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether the notes will actually be saved (the file loaded fine, is
    /// under the cap, no edit was dropped and the last save did not fail);
    /// the panel shows this as the "not saving" hint when false. This is a
    /// hint only: the textarea stays editable, so the user can delete a
    /// dropped over-cap edit back under the cap and have it accepted.
    pub fn save_ok(&self) -> bool {
        !self.read_failed && !self.rejected && !self.save_failed
    }

    /// Whether the textarea must be read-only: the file could not be loaded
    /// this run, so nothing may be saved over it. A dropped over-cap edit
    /// does NOT set this — it only affects the hint, or the panel would be
    /// stuck read-only for the rest of the run (a read-only textarea emits
    /// no input events, so no later edit could clear the dropped-edit flag).
    pub fn read_only(&self) -> bool {
        self.read_failed
    }

    /// Picks up changes made to the file outside the overlay (another editor,
    /// a sync), but only while there are no unsaved edits of our own, which
    /// a reload would lose. A failed or over-cap outside version disables
    /// saving rather than getting overwritten.
    pub fn reload_if_clean(&mut self) {
        if self.dirty || self.read_failed {
            return;
        }
        match std::fs::metadata(&self.path) {
            Ok(meta) if meta.len() > MAX_NOTES_BYTES => {
                eprintln!(
                    "glasspane: {} went over the size cap; not saving it this run",
                    self.path.display()
                );
                self.read_failed = true;
            }
            Ok(_) => match std::fs::read(&self.path) {
                Ok(bytes) => {
                    self.text = String::from_utf8_lossy(&bytes).into_owned();
                    self.stamp = stamp_of(&self.path);
                    // The store now matches the file again, so a dropped
                    // over-cap edit from before no longer applies.
                    self.rejected = false;
                }
                Err(e) => {
                    eprintln!(
                        "glasspane: could not reload {}: {e}; not saving it this run",
                        self.path.display()
                    );
                    self.read_failed = true;
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.text = String::new();
                self.stamp = None;
                self.rejected = false;
            }
            Err(e) => {
                eprintln!(
                    "glasspane: could not reload {}: {e}; not saving it this run",
                    self.path.display()
                );
                self.read_failed = true;
            }
        }
    }

    /// Replaces the text; marks dirty only when it actually changed. An edit
    /// over the cap is rejected (and flagged) rather than silently unsaved.
    pub fn set_text(&mut self, text: String) {
        if text.len() as u64 > MAX_NOTES_BYTES {
            eprintln!(
                "glasspane: an edit over the size cap of {} is dropped, not saved",
                self.path.display()
            );
            self.rejected = true;
            return;
        }
        self.rejected = false;
        if text != self.text {
            self.text = text;
            self.dirty = true;
        }
    }

    /// Persists the notes if anything changed since the last save. A change
    /// made to the file outside the overlay since we last looked must be
    /// preserved first: the save stops when the backup fails, when the
    /// outside version is over the cap, or when the file changed again
    /// between the backup and the write.
    pub fn save_if_dirty(&mut self) {
        if !self.dirty || self.read_failed {
            return;
        }
        let current = stamp_of(&self.path);
        if current != self.stamp {
            // Enforce the cap against the version we are about to replace,
            // not just the one loaded at startup.
            if let Some((_, len)) = current
                && len > MAX_NOTES_BYTES
            {
                eprintln!(
                    "glasspane: {} is over the size cap; not overwriting it this run",
                    self.path.display()
                );
                self.read_failed = true;
                return;
            }
            let mut bak = self.path.as_os_str().to_owned();
            bak.push(".bak");
            match std::fs::copy(&self.path, &bak) {
                // Not eprintln!: it panics when stderr is gone (the terminal
                // that started us closed, SIGHUP -> shutdown save), and that
                // panic would abort before the write below.
                Ok(_) => {
                    use std::io::Write;
                    let _ = writeln!(
                        std::io::stderr(),
                        "glasspane: {} changed outside the overlay; kept that version as {}",
                        self.path.display(),
                        bak.display()
                    );
                }
                // Nothing there to preserve: a plain save.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                // Preservation is a precondition for replacing an external
                // version: if the backup fails, keep our edit in memory and
                // do not overwrite the file.
                Err(e) => {
                    eprintln!(
                        "glasspane: could not back up the outside-changed {} ({e}); not saving it yet",
                        self.path.display()
                    );
                    self.save_failed = true;
                    return;
                }
            }
            // Changed again between the backup and now: abort this round
            // and keep the dirty edit for the next save.
            if stamp_of(&self.path) != current {
                eprintln!(
                    "glasspane: {} changed again during the save; retrying next round",
                    self.path.display()
                );
                return;
            }
        }
        match crate::history::atomic_write(&self.path, self.text.as_bytes()) {
            Ok(()) => {
                self.dirty = false;
                self.save_failed = false;
                self.stamp = stamp_of(&self.path);
            }
            Err(e) => {
                // The rename can have succeeded even when a later step
                // (directory fsync) failed: if the live file already holds
                // our text, the save did land and must not be retried as
                // an "external edit".
                if self.live_file_is_ours() {
                    self.dirty = false;
                    self.save_failed = false;
                    self.stamp = stamp_of(&self.path);
                } else {
                    eprintln!("glasspane: could not save {}: {e}", self.path.display());
                    self.save_failed = true;
                }
            }
        }
    }

    /// Whether the file at the path currently holds exactly our text (bounded
    /// read: an over-cap file is never read here).
    fn live_file_is_ours(&self) -> bool {
        match std::fs::metadata(&self.path) {
            Ok(meta) if meta.len() > MAX_NOTES_BYTES => false,
            Ok(meta) if meta.len() as usize == self.text.len() => {
                std::fs::read(&self.path).is_ok_and(|b| b == self.text.as_bytes())
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("glasspane-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn missing_file_means_empty_notes() {
        let dir = temp_dir("notes-missing");
        let n = Notes::open(dir.join("notes.txt"));
        assert_eq!(n.text(), "");
        assert!(!n.read_failed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_and_reload_roundtrip() {
        let dir = temp_dir("notes-roundtrip");
        let path = dir.join("notes.txt");
        let mut n = Notes::open(path.clone());
        n.set_text("rush B\nmid lane ward".to_string());
        assert!(n.dirty);
        n.save_if_dirty();
        assert!(!n.dirty);
        let reloaded = Notes::open(path);
        assert_eq!(reloaded.text(), "rush B\nmid lane ward");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_text_only_marks_dirty_on_change() {
        let dir = temp_dir("notes-dirty");
        let mut n = Notes::open(dir.join("notes.txt"));
        n.set_text("same".to_string());
        assert!(n.dirty);
        n.save_if_dirty();
        n.set_text("same".to_string());
        assert!(!n.dirty, "unchanged text is not dirty again");
        n.set_text("changed".to_string());
        assert!(n.dirty);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_if_dirty_without_changes_writes_nothing() {
        let dir = temp_dir("notes-noop");
        let path = dir.join("notes.txt");
        let mut n = Notes::open(path.clone());
        n.save_if_dirty();
        assert!(!path.exists(), "no file is created when nothing changed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_utf8_is_loaded_lossily() {
        let dir = temp_dir("notes-lossy");
        let path = dir.join("notes.txt");
        std::fs::write(&path, b"ok \xff\xfe broken").unwrap();
        let n = Notes::open(path);
        assert!(n.text().starts_with("ok "));
        assert!(
            n.text().contains('\u{fffd}'),
            "lossy replacement: {:?}",
            n.text()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_file_is_not_loaded_and_never_saved_over() {
        let dir = temp_dir("notes-oversized");
        let path = dir.join("notes.txt");
        let big = vec![b'x'; MAX_NOTES_BYTES as usize + 1];
        std::fs::write(&path, &big).unwrap();
        let mut n = Notes::open(path.clone());
        assert_eq!(n.text(), "");
        assert!(n.read_failed);
        n.set_text("small".to_string());
        n.save_if_dirty();
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            big.len() as u64,
            "the oversized file is untouched"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_incoming_text_is_dropped_and_flagged() {
        let dir = temp_dir("notes-drop-big");
        let mut n = Notes::open(dir.join("notes.txt"));
        n.set_text("keep me".to_string());
        assert!(n.save_ok());
        n.set_text("y".repeat(MAX_NOTES_BYTES as usize + 1));
        assert_eq!(n.text(), "keep me", "over-cap text is rejected, not stored");
        assert!(!n.save_ok(), "a dropped edit is surfaced as not-saved");
        n.set_text("fine".to_string());
        assert!(n.save_ok(), "an accepted edit clears the flag");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dropped_edit_does_not_make_the_store_read_only() {
        let dir = temp_dir("notes-readonly");
        let path = dir.join("notes.txt");
        std::fs::write(&path, "good").unwrap();
        let mut n = Notes::open(path.clone());
        // A dropped over-cap edit only affects the hint, not editability:
        // read_only stays false so the user can delete the paste back under
        // the cap (a read-only textarea emits no input events, so nothing
        // could ever clear the flag again).
        n.set_text("y".repeat(MAX_NOTES_BYTES as usize + 1));
        assert!(!n.save_ok(), "the dropped edit shows as not-saved");
        assert!(!n.read_only(), "but the textarea stays editable");
        // Deleting back under the cap is accepted and clears the flag.
        n.set_text("good again".to_string());
        assert!(n.save_ok());
        assert!(!n.read_only());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_only_only_when_the_file_could_not_be_loaded() {
        let dir = temp_dir("notes-readonly-failed");
        let path = dir.join("notes.txt");
        std::fs::write(&path, vec![b'x'; MAX_NOTES_BYTES as usize + 1]).unwrap();
        let n = Notes::open(path);
        assert!(n.read_only(), "an unloadable file is read-only");
        assert!(!n.save_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clean_reload_clears_a_dropped_edit_flag() {
        let dir = temp_dir("notes-reload-clears-rejected");
        let path = dir.join("notes.txt");
        std::fs::write(&path, "v1").unwrap();
        let mut n = Notes::open(path.clone());
        n.set_text("y".repeat(MAX_NOTES_BYTES as usize + 1));
        assert!(!n.save_ok());
        // The file changes outside; reopening the panel reloads it while
        // clean, and the store matches the file again, so the dropped edit
        // no longer counts as unsaved.
        std::fs::write(&path, "v2 outside").unwrap();
        n.reload_if_clean();
        assert_eq!(n.text(), "v2 outside");
        assert!(n.save_ok(), "a clean reload clears the dropped-edit flag");
        assert!(!n.read_only());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_stops_when_the_outside_backup_fails() {
        let dir = temp_dir("notes-bak-fails");
        let path = dir.join("notes.txt");
        std::fs::write(&path, "original").unwrap();
        let mut n = Notes::open(path.clone());
        n.set_text("from the panel".to_string());
        std::fs::write(&path, "edited outside").unwrap();
        // The backup target is a directory: the backup fails.
        std::fs::create_dir(dir.join("notes.txt.bak")).unwrap();
        n.save_if_dirty();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "edited outside",
            "the external version is not overwritten when it could not be preserved"
        );
        assert!(n.dirty, "the edit stays in memory for a later save");
        assert!(!n.save_ok(), "the panel must say the edit is not saved");
        assert!(!n.read_only(), "the edit can still be copied or changed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_does_not_replace_an_oversized_outside_version() {
        let dir = temp_dir("notes-outside-big");
        let path = dir.join("notes.txt");
        std::fs::write(&path, "original").unwrap();
        let mut n = Notes::open(path.clone());
        n.set_text("from the panel".to_string());
        let big = vec![b'x'; MAX_NOTES_BYTES as usize + 1];
        std::fs::write(&path, &big).unwrap();
        n.save_if_dirty();
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            big.len() as u64,
            "the over-cap outside version is not overwritten"
        );
        assert!(!n.save_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reload_failure_disables_saving() {
        let dir = temp_dir("notes-reload-fail");
        let path = dir.join("notes.txt");
        std::fs::write(&path, "v1").unwrap();
        let mut n = Notes::open(path.clone());
        assert!(n.save_ok());
        // Swap the file for a directory mid-run: metadata works, the read
        // fails with a non-NotFound error.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        n.reload_if_clean();
        assert!(!n.save_ok(), "a failed clean reload disables saving");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_writes_through_symlink_and_keeps_mode() {
        let dir = temp_dir("notes-symlink");
        let target = dir.join("real-notes.txt");
        std::fs::write(&target, "old").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let link = dir.join("notes.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let mut n = Notes::open(link.clone());
        assert_eq!(n.text(), "old");
        n.set_text("new".to_string());
        n.save_if_dirty();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
                0o600,
                "the mode is kept"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_keeps_an_outside_changed_version_as_bak() {
        let dir = temp_dir("notes-outside");
        let path = dir.join("notes.txt");
        std::fs::write(&path, "original").unwrap();
        let mut n = Notes::open(path.clone());
        n.set_text("from the panel".to_string());
        // Someone edits the file in another program before our save.
        std::fs::write(&path, "edited outside").unwrap();
        n.save_if_dirty();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "from the panel");
        let bak = dir.join("notes.txt.bak");
        assert_eq!(
            std::fs::read_to_string(&bak).unwrap(),
            "edited outside",
            "the outside version is kept as a backup"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_without_outside_changes_writes_no_bak() {
        let dir = temp_dir("notes-no-bak");
        let path = dir.join("notes.txt");
        let mut n = Notes::open(path.clone());
        n.set_text("x".to_string());
        n.save_if_dirty();
        assert!(!dir.join("notes.txt.bak").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reload_if_clean_picks_up_outside_edits_only_without_unsaved_edits() {
        let dir = temp_dir("notes-reload");
        let path = dir.join("notes.txt");
        std::fs::write(&path, "v1").unwrap();
        let mut n = Notes::open(path.clone());
        std::fs::write(&path, "v2 outside").unwrap();
        n.reload_if_clean();
        assert_eq!(n.text(), "v2 outside", "clean store reloads outside edits");
        n.set_text("mine".to_string());
        std::fs::write(&path, "v3 outside").unwrap();
        n.reload_if_clean();
        assert_eq!(n.text(), "mine", "unsaved edits are not lost to a reload");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_ok_is_false_when_the_file_could_not_be_loaded() {
        let dir = temp_dir("notes-save-ok");
        let path = dir.join("notes.txt");
        std::fs::write(&path, vec![b'x'; MAX_NOTES_BYTES as usize + 1]).unwrap();
        let n = Notes::open(path);
        assert!(!n.save_ok());
        let mut n = Notes::open(dir.join("missing.txt"));
        assert!(n.save_ok());
        n.set_text("hi".to_string());
        assert!(n.save_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_file_is_created_with_mode_0600() {
        let dir = temp_dir("notes-mode");
        let path = dir.join("notes.txt");
        let mut n = Notes::open(path.clone());
        n.set_text("private".to_string());
        n.save_if_dirty();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600,
                "a new notes file is private"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_failure_keeps_dirty() {
        let dir = temp_dir("notes-dirty-fail");
        let blocker = dir.join("blocker");
        let path = blocker.join("notes.txt");
        let mut n = Notes::open(path.clone());
        assert!(!n.read_failed);
        std::fs::write(&blocker, b"not a dir").unwrap();
        n.set_text("x".to_string());
        n.save_if_dirty();
        assert!(n.dirty, "a failed save stays dirty for the next try");
        assert!(
            !n.save_ok(),
            "the panel must not claim \"saved automatically\" while saves fail"
        );
        // Once the blocker is gone the next save lands and the hint clears.
        std::fs::remove_file(&blocker).unwrap();
        n.save_if_dirty();
        assert!(!n.dirty);
        assert!(n.save_ok(), "a successful save clears the failed-save hint");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "x");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
