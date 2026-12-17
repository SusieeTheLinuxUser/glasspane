//! Free-text notes in `$XDG_DATA_HOME/glasspane/notes.txt` (plain UTF-8 text,
//! atomic rewrite on save, shared with the play history's atomic_write).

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
    /// The file exists but couldn't be read: never save over it this run.
    read_failed: bool,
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
        match std::fs::read(&path) {
            Ok(bytes) => {
                if bytes.len() as u64 > MAX_NOTES_BYTES {
                    eprintln!(
                        "glasspane: notes file {} is over the {} MiB cap; not loading or saving it this run",
                        path.display(),
                        MAX_NOTES_BYTES / (1024 * 1024),
                    );
                    read_failed = true;
                } else {
                    text = String::from_utf8_lossy(&bytes).into_owned();
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                eprintln!(
                    "glasspane: could not read notes {}: {e}; not saving this run",
                    path.display()
                );
                read_failed = true;
            }
        }
        Notes {
            path,
            text,
            dirty: false,
            read_failed,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Replaces the text; marks dirty only when it actually changed.
    pub fn set_text(&mut self, text: String) {
        if text.len() as u64 > MAX_NOTES_BYTES {
            eprintln!("glasspane: notes over the size cap are dropped, not saved");
            return;
        }
        if text != self.text {
            self.text = text;
            self.dirty = true;
        }
    }

    /// Persists the notes if anything changed since the last save.
    pub fn save_if_dirty(&mut self) {
        if !self.dirty || self.read_failed {
            return;
        }
        match crate::history::atomic_write(&self.path, self.text.as_bytes()) {
            Ok(()) => self.dirty = false,
            Err(e) => eprintln!("glasspane: could not save notes: {e}"),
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
    fn oversized_incoming_text_is_dropped() {
        let dir = temp_dir("notes-drop-big");
        let mut n = Notes::open(dir.join("notes.txt"));
        n.set_text("keep me".to_string());
        n.set_text("y".repeat(MAX_NOTES_BYTES as usize + 1));
        assert_eq!(n.text(), "keep me", "over-cap text is rejected, not stored");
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
        let _ = std::fs::remove_dir_all(&dir);
    }
}
