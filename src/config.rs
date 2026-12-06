//! Persisted HUD state in `$XDG_CONFIG_HOME/glasspane/config.ini` (glib KeyFile).

use std::path::{Path, PathBuf};

use gtk4::glib;

const GROUP: &str = "hud";
const KEY_PINNED: &str = "pinned";
const GROUP_DISPLAY: &str = "display";
const KEY_MONITOR: &str = "monitor";

/// The config file path, honoring XDG_CONFIG_HOME.
fn config_path() -> PathBuf {
    glib::user_config_dir().join("glasspane").join("config.ini")
}

/// Loads the persisted `pinned` flag; `false` if missing or unreadable.
pub fn load_pinned() -> bool {
    load_pinned_from(&config_path())
}

/// Persists the `pinned` flag, keeping any other keys already in the file.
pub fn save_pinned(pinned: bool) {
    if let Err(e) = save_pinned_to(&config_path(), pinned) {
        eprintln!("glasspane: could not save config: {e}");
    }
}

/// Loads the KeyFile at `path`; `None` if the file is missing or unreadable.
fn load(path: &Path) -> Option<glib::KeyFile> {
    let file = glib::KeyFile::new();
    file.load_from_file(path, glib::KeyFileFlags::NONE).ok()?;
    Some(file)
}

/// `false` if the file is missing, unreadable, or has no valid `pinned` key.
pub fn load_pinned_from(path: &Path) -> bool {
    load(path)
        .and_then(|file| file.boolean(GROUP, KEY_PINNED).ok())
        .unwrap_or(false)
}

/// Loads the monitor connector name set by hand in `[display] monitor`
/// (e.g. "DP-1"); `None` if unset.
pub fn load_monitor() -> Option<String> {
    load_monitor_from(&config_path())
}

/// `None` if the file is missing, unreadable, or the key is empty after trimming.
fn load_monitor_from(path: &Path) -> Option<String> {
    let value = load(path)?.string(GROUP_DISPLAY, KEY_MONITOR).ok()?;
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Writes `pinned` to `path`, creating the parent dir; existing keys are kept.
pub fn save_pinned_to(path: &Path, pinned: bool) -> Result<(), std::io::Error> {
    // A symlinked config (dotfiles) is written through to its target, so the
    // atomic rename does not replace the link with a plain file. A dangling
    // link cannot be canonicalized, so follow it one level by hand.
    // ponytail: one level only; a chain of dangling links is replaced.
    let resolved = std::fs::canonicalize(path).ok().or_else(|| {
        let target = std::fs::read_link(path).ok()?;
        Some(
            path.parent()
                .map_or(target.clone(), |dir| dir.join(&target)),
        )
    });
    let path = resolved.as_deref().unwrap_or(path);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Load first so other groups, keys, comments and translations survive the
    // rewrite. Only a missing file starts empty; a broken file is left alone.
    let file = glib::KeyFile::new();
    let flags = glib::KeyFileFlags::KEEP_COMMENTS | glib::KeyFileFlags::KEEP_TRANSLATIONS;
    if let Err(e) = file.load_from_file(path, flags)
        && !e.matches(glib::FileError::Noent)
    {
        return Err(std::io::Error::other(e));
    }
    file.set_boolean(GROUP, KEY_PINNED, pinned);
    file.save_to_file(path).map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unique temp dir per test (pid + test name); the caller removes it.
    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("glasspane-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn missing_file_is_false() {
        let dir = temp_dir("missing");
        assert!(!load_pinned_from(&dir.join("config.ini")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_true_then_load_is_true() {
        let dir = temp_dir("save-true");
        let path = dir.join("config.ini");
        save_pinned_to(&path, true).unwrap();
        assert!(load_pinned_from(&path));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_false_is_false() {
        let dir = temp_dir("save-false");
        let path = dir.join("config.ini");
        save_pinned_to(&path, true).unwrap();
        save_pinned_to(&path, false).unwrap();
        assert!(!load_pinned_from(&path));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_keeps_symlink() {
        let dir = temp_dir("symlink");
        let target = dir.join("dotfiles.ini");
        std::fs::write(&target, "[display]\nmonitor=DP-1\n").unwrap();
        let link = dir.join("config.ini");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        save_pinned_to(&link, true).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert!(load_pinned_from(&target));
        assert_eq!(load_monitor_from(&target).as_deref(), Some("DP-1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_keeps_dangling_symlink() {
        let dir = temp_dir("dangling");
        let target = dir.join("dotfiles").join("glasspane.ini");
        let link = dir.join("config.ini");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        save_pinned_to(&link, true).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert!(load_pinned_from(&target));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn garbage_file_is_false() {
        let dir = temp_dir("garbage");
        let path = dir.join("config.ini");
        std::fs::write(&path, "this is not a [keyfile\nat all {{{").unwrap();
        assert!(!load_pinned_from(&path));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_refuses_to_overwrite_broken_file() {
        let dir = temp_dir("broken");
        let path = dir.join("config.ini");
        let garbage = "not a keyfile {{{\n[other]\nfoo = bar\n";
        std::fs::write(&path, garbage).unwrap();
        assert!(save_pinned_to(&path, true).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), garbage);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_keeps_unrelated_keys() {
        let dir = temp_dir("keeps-keys");
        let path = dir.join("config.ini");
        std::fs::write(&path, "# note\n[other]\nfoo = bar\ntitle[de] = Deutsch\n").unwrap();
        save_pinned_to(&path, true).unwrap();
        let file = glib::KeyFile::new();
        file.load_from_file(&path, glib::KeyFileFlags::NONE)
            .unwrap();
        assert_eq!(file.string("other", "foo").unwrap(), "bar");
        assert!(load_pinned_from(&path));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# note") && text.contains("title[de]=Deutsch"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_file_monitor_is_none() {
        let dir = temp_dir("monitor-missing");
        assert_eq!(load_monitor_from(&dir.join("config.ini")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn monitor_value_is_read_trimmed() {
        let dir = temp_dir("monitor-value");
        let path = dir.join("config.ini");
        std::fs::write(&path, "[display]\nmonitor = DP-2\n").unwrap();
        assert_eq!(load_monitor_from(&path).as_deref(), Some("DP-2"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn monitor_empty_is_none() {
        let dir = temp_dir("monitor-empty");
        let path = dir.join("config.ini");
        std::fs::write(&path, "[display]\nmonitor =\n").unwrap();
        assert_eq!(load_monitor_from(&path), None);
        std::fs::write(&path, "[display]\nmonitor =   \n").unwrap();
        assert_eq!(load_monitor_from(&path), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn monitor_and_pinned_coexist() {
        let dir = temp_dir("monitor-coexist");
        let path = dir.join("config.ini");
        std::fs::write(
            &path,
            "[hud]\npinned = true\n[display]\nmonitor = HDMI-A-1\n",
        )
        .unwrap();
        assert!(load_pinned_from(&path));
        assert_eq!(load_monitor_from(&path).as_deref(), Some("HDMI-A-1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_pinned_keeps_monitor_key() {
        let dir = temp_dir("monitor-save-keeps");
        let path = dir.join("config.ini");
        std::fs::write(&path, "[display]\nmonitor = DP-2\n").unwrap();
        save_pinned_to(&path, true).unwrap();
        assert_eq!(load_monitor_from(&path).as_deref(), Some("DP-2"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_pinned_from_rejects_non_boolean_value() {
        let dir = temp_dir("notabool");
        let path = dir.join("config.ini");
        std::fs::write(&path, "[hud]\npinned = notabool\n").unwrap();
        assert!(!load_pinned_from(&path));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_pinned_to_creates_missing_parent_dirs() {
        let dir = temp_dir("deep-parents");
        let path = dir.join("a").join("b").join("config.ini");
        assert!(!path.parent().unwrap().exists());
        save_pinned_to(&path, true).unwrap();
        assert!(path.is_file());
        assert!(load_pinned_from(&path));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
