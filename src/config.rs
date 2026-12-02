//! Persisted HUD state in `$XDG_CONFIG_HOME/glasspane/config.ini` (glib KeyFile).

use std::path::{Path, PathBuf};

use gtk4::glib;

const GROUP: &str = "hud";
const KEY_PINNED: &str = "pinned";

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

/// `false` if the file is missing, unreadable, or has no valid `pinned` key.
pub fn load_pinned_from(path: &Path) -> bool {
    let file = glib::KeyFile::new();
    match file.load_from_file(path, glib::KeyFileFlags::NONE) {
        Ok(()) => file.boolean(GROUP, KEY_PINNED).unwrap_or(false),
        Err(_) => false,
    }
}

/// Writes `pinned` to `path`, creating the parent dir; existing keys are kept.
pub fn save_pinned_to(path: &Path, pinned: bool) -> Result<(), std::io::Error> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Load first (ignore errors) so other groups/keys survive the rewrite.
    let file = glib::KeyFile::new();
    let _ = file.load_from_file(path, glib::KeyFileFlags::KEEP_COMMENTS);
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
    fn garbage_file_is_false() {
        let dir = temp_dir("garbage");
        let path = dir.join("config.ini");
        std::fs::write(&path, "this is not a [keyfile\nat all {{{").unwrap();
        assert!(!load_pinned_from(&path));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_keeps_unrelated_keys() {
        let dir = temp_dir("keeps-keys");
        let path = dir.join("config.ini");
        std::fs::write(&path, "[other]\nfoo = bar\n").unwrap();
        save_pinned_to(&path, true).unwrap();
        let file = glib::KeyFile::new();
        file.load_from_file(&path, glib::KeyFileFlags::NONE)
            .unwrap();
        assert_eq!(file.string("other", "foo").unwrap(), "bar");
        assert!(load_pinned_from(&path));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
