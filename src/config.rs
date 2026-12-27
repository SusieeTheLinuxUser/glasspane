//! Persisted HUD state in `$XDG_CONFIG_HOME/glasspane/config.ini` (glib KeyFile).

use std::path::{Path, PathBuf};

use gtk4::glib;

const GROUP: &str = "hud";
const KEY_PINNED: &str = "pinned";
const KEY_POSITION: &str = "position";
const KEY_OPACITY: &str = "opacity";
const GROUP_DISPLAY: &str = "display";
const KEY_MONITOR: &str = "monitor";

/// Where the HUD sits on the output, from `[hud] position` in config.ini
/// (set by hand; the app never writes it). A panel of the user's own has the
/// same choice in its `panel.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HudPosition {
    TopCenter,
    TopLeft,
    TopRight,
    BottomCenter,
    BottomLeft,
    BottomRight,
}

impl HudPosition {
    pub const ALL: [HudPosition; 6] = [
        HudPosition::TopCenter,
        HudPosition::TopLeft,
        HudPosition::TopRight,
        HudPosition::BottomCenter,
        HudPosition::BottomLeft,
        HudPosition::BottomRight,
    ];

    /// Parses a config value, case-insensitive, `-`/`_`/space as separators
    /// ("top-center", "Top_Center", "top center" all work).
    pub fn parse(value: &str) -> Option<HudPosition> {
        let normalized = value.trim().to_lowercase().replace(['_', ' '], "-");
        match normalized.as_str() {
            "top-center" => Some(HudPosition::TopCenter),
            "top-left" => Some(HudPosition::TopLeft),
            "top-right" => Some(HudPosition::TopRight),
            "bottom-center" => Some(HudPosition::BottomCenter),
            "bottom-left" => Some(HudPosition::BottomLeft),
            "bottom-right" => Some(HudPosition::BottomRight),
            _ => None,
        }
    }
}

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

/// Loads the key file at `path` into `file`. glib's parser knows only `#`
/// comments and treats a `;` one (the other INI style) as "not a key-value
/// pair, group, or comment", dropping everything after it, so after a parse
/// error the file is loaded again with `;` comment lines turned into `#` ones.
fn load_key_file(
    file: &glib::KeyFile,
    path: &Path,
    flags: glib::KeyFileFlags,
) -> Result<(), glib::Error> {
    let first = file.load_from_file(path, flags);
    if !first.as_ref().is_err_and(|e| e.is::<glib::KeyFileError>()) {
        return first;
    }
    // Unreadable after all, or not UTF-8 text: refuse like any other I/O
    // error, so a pin save cannot rewrite a file it could not read.
    let Ok(text) = std::fs::read_to_string(path) else {
        return Err(glib::Error::new(
            glib::FileError::Inval,
            "config.ini is not valid UTF-8",
        ));
    };
    // Windows Notepad and some editors start the file with this mark. glib
    // then treats the first line as garbage and drops every setting.
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    file.load_from_data(&with_hash_comments(text), flags)
}

/// The file's text with `;` comment lines rewritten as `#` comments: only a
/// line whose first non-blank character is `;`, because a `;` inside a value is
/// a list separator.
fn with_hash_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let first = line
            .find(|c: char| !matches!(c, ' ' | '\t'))
            .unwrap_or(line.len());
        if line[first..].starts_with(';') {
            out.push_str(&line[..first]);
            out.push('#');
            out.push_str(&line[first + 1..]);
        } else {
            out.push_str(line);
        }
    }
    out
}

/// Loads the KeyFile at `path`; `None` if the file is missing or unreadable.
/// A syntax error (a typo like `position top-left` or a broken `[hud`) is
/// reported with the offending line; glib keeps the keys parsed before it,
/// so those still apply and the rest falls back to defaults.
fn load(path: &Path) -> Option<glib::KeyFile> {
    let file = glib::KeyFile::new();
    match load_key_file(&file, path, glib::KeyFileFlags::NONE) {
        Ok(()) => Some(file),
        Err(e) if e.matches(glib::FileError::Noent) => None,
        Err(e) if e.is::<glib::KeyFileError>() => {
            eprintln!("glasspane: could not parse {}: {e}", path.display());
            Some(file)
        }
        // glib already read the keys above a non-UTF-8 line. Keep those for
        // this run; save_pinned_to still refuses to rewrite the file.
        Err(e) if e.matches(glib::FileError::Inval) => {
            eprintln!("glasspane: could not read {}: {e}", path.display());
            Some(file)
        }
        Err(e) => {
            eprintln!("glasspane: could not read {}: {e}", path.display());
            None
        }
    }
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

/// The HUD position from `[hud] position`; `TopCenter` when missing or invalid.
pub fn load_position() -> HudPosition {
    load_position_from(&config_path())
}

/// `TopCenter` if the file is missing, unreadable, or the key is not a known
/// position.
pub fn load_position_from(path: &Path) -> HudPosition {
    load(path)
        .and_then(|file| file.string(GROUP, KEY_POSITION).ok())
        .and_then(|value| HudPosition::parse(&value))
        .unwrap_or(HudPosition::TopCenter)
}

/// The HUD opacity from `[hud] opacity` in 0.0-1.0; out-of-range values are
/// clamped, unparsable or missing ones fall back to fully opaque (1.0).
pub fn load_opacity() -> f64 {
    load_opacity_from(&config_path())
}

pub fn load_opacity_from(path: &Path) -> f64 {
    load(path)
        .and_then(|file| file.string(GROUP, KEY_OPACITY).ok())
        .and_then(|value| parse_opacity(&value))
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(0.0, 1.0))
        .unwrap_or(1.0)
}

/// Parses an `[hud] opacity` value; a decimal comma ("0,5") is accepted as
/// well as a dot. `None` when unparsable.
fn parse_opacity(value: &str) -> Option<f64> {
    value.trim().replace(',', ".").parse::<f64>().ok()
}

/// Writes `pinned` to `path`, creating the parent dir; existing keys are kept.
pub fn save_pinned_to(path: &Path, pinned: bool) -> Result<(), std::io::Error> {
    // A symlinked config (dotfiles) is written through to its target, so the
    // rename does not replace the link with a plain file. Follow the whole
    // link chain (dangling chains included) like the history save does; a
    // chain that loops or runs too deep is refused, never replaced.
    let Some(resolved) = crate::history::resolve_links(path) else {
        return Err(std::io::Error::other(
            "glasspane: config path is a symlink chain that loops or is too deep",
        ));
    };
    let path = resolved.as_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Load first so other groups, keys, comments and translations survive the
    // rewrite. A missing file starts empty; a file with a syntax error is
    // reported but still saved over (glib kept the keys parsed before the
    // broken line), so pinning keeps working and the file becomes valid again.
    // Any other I/O error (permissions, ...) must never overwrite the file.
    let file = glib::KeyFile::new();
    let flags = glib::KeyFileFlags::KEEP_COMMENTS | glib::KeyFileFlags::KEEP_TRANSLATIONS;
    if let Err(e) = load_key_file(&file, path, flags) {
        if e.matches(glib::FileError::Noent) {
            // A missing file starts empty.
        } else if e.is::<glib::KeyFileError>() {
            // glib drops everything after the broken line, so keep the
            // original as config.ini.bak first; no backup, no rewrite.
            let backup = path.with_extension("ini.bak");
            std::fs::copy(path, &backup)?;
            eprintln!(
                "glasspane: could not parse {}, saving over the broken line (original kept as {}): {e}",
                path.display(),
                backup.display()
            );
        } else {
            return Err(std::io::Error::other(e));
        }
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
    #[cfg(unix)]
    fn save_follows_a_dangling_link_chain_to_the_final_target() {
        let dir = temp_dir("dangling-chain");
        // config.ini -> bridge.ini -> dotfiles/config.ini (missing): the save
        // must land on the final target and leave BOTH links as links; an
        // intermediate link must never be replaced by a plain file.
        let final_target = dir.join("dotfiles").join("config.ini");
        let bridge = dir.join("bridge.ini");
        let link = dir.join("config.ini");
        std::os::unix::fs::symlink(&final_target, &bridge).unwrap();
        std::os::unix::fs::symlink(&bridge, &link).unwrap();
        save_pinned_to(&link, true).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert!(
            std::fs::symlink_metadata(&bridge).unwrap().is_symlink(),
            "the intermediate link must stay a link"
        );
        assert!(load_pinned_from(&final_target));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn save_refuses_a_symlink_loop_and_keeps_the_link() {
        let dir = temp_dir("loop");
        let link = dir.join("config.ini");
        std::os::unix::fs::symlink(&link, &link).unwrap();
        assert!(save_pinned_to(&link, true).is_err());
        assert!(
            std::fs::symlink_metadata(&link).unwrap().is_symlink(),
            "a looping chain must be refused, not replaced"
        );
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
    fn broken_line_keeps_settings_parsed_before_it() {
        let dir = temp_dir("broken-load");
        let path = dir.join("config.ini");
        std::fs::write(
            &path,
            "[hud]\nposition = bottom-left\nopacity = 0.5\nbroken line here\n[display]\nmonitor = DP-1\n",
        )
        .unwrap();
        // The parse error is reported, the keys before the broken line still
        // apply, and the rest falls back to defaults.
        assert_eq!(load_position_from(&path), HudPosition::BottomLeft);
        assert_eq!(load_opacity_from(&path), 0.5);
        assert!(!load_pinned_from(&path));
        assert_eq!(load_monitor_from(&path), None, "after the broken line");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn semicolon_comment_lines_are_comments() {
        let dir = temp_dir("semicolon-comments");
        let path = dir.join("config.ini");
        std::fs::write(
            &path,
            "[hud]\n; where the HUD sits\nposition = bottom-left\nopacity = 0.8\n\n[display]\n  ; indented, main monitor\nmonitor = DP-1\n",
        )
        .unwrap();
        assert_eq!(load_position_from(&path), HudPosition::BottomLeft);
        assert_eq!(load_opacity_from(&path), 0.8);
        assert_eq!(load_monitor_from(&path).as_deref(), Some("DP-1"));
        // A pin save keeps every key and makes no backup: a comment is not a
        // syntax error.
        save_pinned_to(&path, true).unwrap();
        assert!(load_pinned_from(&path));
        assert_eq!(load_position_from(&path), HudPosition::BottomLeft);
        assert_eq!(load_opacity_from(&path), 0.8);
        assert_eq!(load_monitor_from(&path).as_deref(), Some("DP-1"));
        assert!(!dir.join("config.ini.bak").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn semicolon_inside_a_value_stays_in_the_value() {
        let dir = temp_dir("semicolon-in-value");
        let path = dir.join("config.ini");
        // A `;` after a value is a list separator, not a comment: the value
        // stays whole and the key after it loads as before.
        std::fs::write(
            &path,
            "[hud]\npinned = true\nstuff = a; b\nposition = top-left\n",
        )
        .unwrap();
        assert_eq!(load_position_from(&path), HudPosition::TopLeft);
        save_pinned_to(&path, false).unwrap();
        let file = glib::KeyFile::new();
        file.load_from_file(&path, glib::KeyFileFlags::NONE)
            .unwrap();
        assert_eq!(file.string("hud", "stuff").unwrap(), "a; b");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_refuses_unreadable_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("unreadable");
        let path = dir.join("config.ini");
        let content = "[hud]\nposition = top-left\n";
        std::fs::write(&path, content).unwrap();
        // Write-only: reading fails with EACCES, an I/O error, not a syntax
        // error — the file must not be overwritten.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o200)).unwrap();
        if std::fs::read_to_string(&path).is_ok() {
            // Running as root (e.g. the CI container): permission bits are
            // not enforced, so this scenario cannot be reproduced.
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        assert!(save_pinned_to(&path, true).is_err());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_over_broken_file_still_saves_pinned_and_keeps_parsed_keys() {
        let dir = temp_dir("broken-save");
        let path = dir.join("config.ini");
        std::fs::write(&path, "[display]\nmonitor = DP-1\nbroken line {{{\n").unwrap();
        save_pinned_to(&path, true).unwrap();
        assert!(load_pinned_from(&path), "pinning still saves over a typo");
        assert_eq!(load_monitor_from(&path).as_deref(), Some("DP-1"));
        // The rewritten file parses cleanly again.
        let file = glib::KeyFile::new();
        assert!(file.load_from_file(&path, glib::KeyFileFlags::NONE).is_ok());
        // The original, broken line included, is kept as a backup.
        let backup = std::fs::read_to_string(dir.join("config.ini.bak")).unwrap();
        assert!(backup.contains("broken line {{{"));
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

    #[test]
    fn position_parse_accepts_all_six_case_insensitive() {
        use HudPosition::*;
        assert_eq!(HudPosition::parse("top-center"), Some(TopCenter));
        assert_eq!(HudPosition::parse("Top-Left"), Some(TopLeft));
        assert_eq!(HudPosition::parse("TOP_RIGHT"), Some(TopRight));
        assert_eq!(HudPosition::parse(" bottom center "), Some(BottomCenter));
        assert_eq!(HudPosition::parse("bottom_left"), Some(BottomLeft));
        assert_eq!(HudPosition::parse("Bottom Right"), Some(BottomRight));
        assert_eq!(HudPosition::parse("middle"), None);
        assert_eq!(HudPosition::parse(""), None);
        assert_eq!(HudPosition::parse("top-center-left"), None);
    }

    #[test]
    fn load_position_defaults_to_top_center() {
        let dir = temp_dir("position-missing");
        assert_eq!(
            load_position_from(&dir.join("config.ini")),
            HudPosition::TopCenter
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_position_reads_and_falls_back_on_invalid() {
        let dir = temp_dir("position-value");
        let path = dir.join("config.ini");
        std::fs::write(&path, "[hud]\nposition = bottom-right\n").unwrap();
        assert_eq!(
            load_position_from(&path),
            HudPosition::BottomRight,
            "known position"
        );
        std::fs::write(&path, "[hud]\nposition = diagonal\n").unwrap();
        assert_eq!(
            load_position_from(&path),
            HudPosition::TopCenter,
            "invalid value falls back"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_opacity_defaults_to_one() {
        let dir = temp_dir("opacity-missing");
        assert_eq!(load_opacity_from(&dir.join("config.ini")), 1.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_opacity_reads_trims_and_clamps() {
        let dir = temp_dir("opacity-value");
        let path = dir.join("config.ini");
        for (raw, want) in [
            ("0.5", 0.5),
            ("  0.75  ", 0.75),
            ("1.5", 1.0),
            ("-0.2", 0.0),
            ("0", 0.0),
            ("abc", 1.0),
            ("NaN", 1.0),
            ("inf", 1.0),
        ] {
            std::fs::write(&path, format!("[hud]\nopacity = {raw}\n")).unwrap();
            assert_eq!(load_opacity_from(&path), want, "opacity = {raw}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_opacity_accepts_decimal_comma() {
        let dir = temp_dir("opacity-comma");
        let path = dir.join("config.ini");
        std::fs::write(&path, "[hud]\nopacity = 0,5\n").unwrap();
        assert_eq!(load_opacity_from(&path), 0.5);
        std::fs::write(&path, "[hud]\nopacity = 0,25\n").unwrap();
        assert_eq!(load_opacity_from(&path), 0.25);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn position_and_opacity_coexist_with_pinned_and_monitor() {
        let dir = temp_dir("position-coexist");
        let path = dir.join("config.ini");
        std::fs::write(
            &path,
            "[hud]\npinned = true\nposition = top-left\nopacity = 0.8\n[display]\nmonitor = DP-1\n",
        )
        .unwrap();
        assert!(load_pinned_from(&path));
        assert_eq!(load_position_from(&path), HudPosition::TopLeft);
        assert_eq!(load_opacity_from(&path), 0.8);
        assert_eq!(load_monitor_from(&path).as_deref(), Some("DP-1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_pinned_keeps_position_and_opacity_keys() {
        let dir = temp_dir("position-save-keeps");
        let path = dir.join("config.ini");
        std::fs::write(&path, "[hud]\nposition = bottom-left\nopacity = 0.65\n").unwrap();
        save_pinned_to(&path, true).unwrap();
        assert_eq!(load_position_from(&path), HudPosition::BottomLeft);
        assert_eq!(load_opacity_from(&path), 0.65);
        assert!(load_pinned_from(&path));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn utf8_bom_does_not_drop_settings_or_rewrite_the_file() {
        let dir = temp_dir("utf8-bom");
        let path = dir.join("config.ini");
        std::fs::write(
            &path,
            "\u{feff}[hud]\nposition = bottom-left\nopacity = 0.8\n[display]\nmonitor = DP-1\n",
        )
        .unwrap();
        assert_eq!(load_position_from(&path), HudPosition::BottomLeft);
        assert_eq!(load_opacity_from(&path), 0.8);
        assert_eq!(load_monitor_from(&path).as_deref(), Some("DP-1"));
        save_pinned_to(&path, true).unwrap();
        assert!(load_pinned_from(&path));
        assert_eq!(load_position_from(&path), HudPosition::BottomLeft);
        assert_eq!(load_opacity_from(&path), 0.8);
        assert_eq!(load_monitor_from(&path).as_deref(), Some("DP-1"));
        assert!(!dir.join("config.ini.bak").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_utf8_config_is_not_saved_over() {
        let dir = temp_dir("non-utf8");
        let path = dir.join("config.ini");
        let bytes = b"[hud]\nposition = bottom-left\n; pozycja \xa5\n[display]\nmonitor = DP-1\n";
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(load_position_from(&path), HudPosition::BottomLeft);
        assert!(save_pinned_to(&path, true).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert!(!dir.join("config.ini.bak").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
