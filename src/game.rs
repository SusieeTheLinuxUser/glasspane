//! Game detection by scanning /proc. No injection, no game memory access.

use std::path::{Path, PathBuf};

pub struct Game {
    pub name: String,
    /// Steam app id when known, None for the non-Steam .exe path.
    pub app_id: Option<u32>,
    pub elapsed_secs: u64,
}

struct ProcInfo {
    name: String,
    app_id: Option<u32>,
    rss_pages: u64,
    starttime: u64,
    is_exe: bool,
}

/// Scans /proc and returns the currently running game, if any.
pub fn detect() -> Option<Game> {
    let procs = scan_procs();

    // Steam games: the largest-RSS process carrying an app id is the game
    // (launchers, reaper, wineserver are small).
    let steam = procs
        .iter()
        .filter(|p| p.app_id.is_some())
        .max_by_key(|p| p.rss_pages);
    if let Some(biggest) = steam {
        let app_id = biggest.app_id?;
        let name = steam_game_name(app_id).unwrap_or_else(|| biggest.name.clone());
        let earliest = procs
            .iter()
            .filter(|p| p.app_id == Some(app_id))
            .map(|p| p.starttime)
            .min()
            .unwrap_or(0);
        return Some(Game {
            name,
            app_id: Some(app_id),
            elapsed_secs: elapsed_since(earliest),
        });
    }

    // Wine/Proton game outside Steam: largest-RSS process whose argv[0] is a .exe.
    let proc = procs
        .iter()
        .filter(|p| p.is_exe)
        .max_by_key(|p| p.rss_pages)?;
    Some(Game {
        name: proc.name.clone(),
        app_id: None,
        elapsed_secs: elapsed_since(proc.starttime),
    })
}

/// Formats seconds as e.g. "2h 13m", "13m", "0m".
pub fn format_elapsed(secs: u64) -> String {
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

fn scan_procs() -> Vec<ProcInfo> {
    let mut out = Vec::new();
    let entries = match std::fs::read_dir("/proc") {
        Ok(e) => e,
        Err(_) => return out,
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let file_name = file_name.to_string_lossy();
        if file_name.parse::<u32>().is_err() {
            continue;
        }
        let dir = entry.path();
        let Ok(environ) = std::fs::read(dir.join("environ")) else {
            continue;
        };
        let Ok(cmdline) = std::fs::read(dir.join("cmdline")) else {
            continue;
        };
        let Ok(statm) = std::fs::read_to_string(dir.join("statm")) else {
            continue;
        };
        // comm is truncated to 15 bytes by the kernel, so a non-ASCII exe name
        // can be cut mid-character; read raw bytes and convert lossily.
        let Ok(stat) = std::fs::read(dir.join("stat")) else {
            continue;
        };
        let stat = String::from_utf8_lossy(&stat);
        let rss_pages = statm
            .split_whitespace()
            .nth(1)
            .and_then(|f| f.parse().ok())
            .unwrap_or(0);
        let starttime = stat_starttime(&stat).unwrap_or(0);
        let name = match process_name(&cmdline) {
            Some(n) => n,
            None => match std::fs::read(dir.join("comm")) {
                Ok(comm) => String::from_utf8_lossy(&comm).trim().to_string(),
                Err(_) => continue,
            },
        };
        out.push(ProcInfo {
            name,
            app_id: steam_app_id(&environ),
            rss_pages,
            starttime,
            is_exe: ends_with_exe(argv0(&cmdline)),
        });
    }
    out
}

fn argv0(cmdline: &[u8]) -> &[u8] {
    let end = cmdline
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(cmdline.len());
    &cmdline[..end]
}

fn ends_with_exe(argv0: &[u8]) -> bool {
    argv0.len() >= 4 && argv0[argv0.len() - 4..].eq_ignore_ascii_case(b".exe")
}

fn elapsed_since(starttime_ticks: u64) -> u64 {
    let uptime_secs = std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|text| text.split_whitespace().next()?.parse::<f64>().ok())
        .unwrap_or(0.0);
    // ponytail: USER_HZ hardcoded to 100 (true on x86/arm64); use sysconf(_SC_CLK_TCK) if another arch needs it
    let started_secs = starttime_ticks as f64 / 100.0;
    (uptime_secs - started_secs).max(0.0) as u64
}

/// Steam installation roots: the home-relative candidates (default, symlink,
/// flatpak), canonicalized and de-duplicated.
fn steam_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let Some(home) = std::env::var_os("HOME") else {
        return roots;
    };
    let home = PathBuf::from(home);
    for rel in [
        ".local/share/Steam",
        ".steam/steam",
        ".var/app/com.valvesoftware.Steam/.local/share/Steam",
    ] {
        let root = home.join(rel);
        let root = std::fs::canonicalize(&root).unwrap_or(root);
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    roots
}

fn steam_libraries() -> Vec<PathBuf> {
    let mut libraries: Vec<PathBuf> = Vec::new();
    for root in steam_roots() {
        libraries.push(root.clone());
        let vdf_path = root.join("steamapps").join("libraryfolders.vdf");
        if let Ok(text) = std::fs::read_to_string(vdf_path) {
            for path in vdf_values(&text, "path") {
                let lib = std::fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path));
                if !libraries.contains(&lib) {
                    libraries.push(lib);
                }
            }
        }
    }
    libraries
}

/// Small square game icon from the Steam library cache:
/// `<root>/appcache/librarycache/<app_id>/<40 hex chars>.jpg`. No fallback to
/// header.jpg (that is a wide banner, not an icon).
pub fn steam_icon(app_id: u32) -> Option<PathBuf> {
    for root in steam_roots() {
        let dir = root
            .join("appcache")
            .join("librarycache")
            .join(app_id.to_string());
        if let Some(icon) = find_icon_in(&dir) {
            return Some(icon);
        }
    }
    None
}

/// First regular file in `dir` whose name is a library-cache icon; fixed-name
/// art (header.jpg, logo.png) and 40-hex subdirectories are skipped.
fn find_icon_in(dir: &Path) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
        if is_file && is_icon_name(&entry.file_name().to_string_lossy()) {
            return Some(entry.path());
        }
    }
    None
}

/// A library-cache icon file name: exactly 40 ASCII hex digits + ".jpg".
fn is_icon_name(name: &str) -> bool {
    let Some(hex) = name.strip_suffix(".jpg") else {
        return false;
    };
    hex.len() == 40 && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

fn steam_game_name(app_id: u32) -> Option<String> {
    for library in steam_libraries() {
        let manifest = library
            .join("steamapps")
            .join(format!("appmanifest_{app_id}.acf"));
        if let Ok(text) = std::fs::read_to_string(manifest)
            && let Some(name) = vdf_values(&text, "name").first()
        {
            return Some((*name).to_string());
        }
    }
    None
}

/// Collects the values of `key` from a Valve KeyValues text: on any line with
/// exactly two double-quoted tokens whose first token equals `key`
/// (case-insensitive), the second token is a value.
fn vdf_values<'a>(text: &'a str, key: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    for line in text.lines() {
        let tokens = quoted_tokens(line);
        if tokens.len() == 2 && tokens[0].eq_ignore_ascii_case(key) {
            out.push(tokens[1]);
        }
    }
    out
}

fn quoted_tokens(line: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find('"') {
        let after = &rest[start + 1..];
        match after.find('"') {
            Some(end) => {
                tokens.push(&after[..end]);
                rest = &after[end + 1..];
            }
            None => break,
        }
    }
    tokens
}

/// Reads the Steam app id from a NUL-separated environ block. SteamAppId wins
/// over STEAM_COMPAT_APP_ID; zero or unparsable values are ignored.
fn steam_app_id(environ: &[u8]) -> Option<u32> {
    let mut compat = None;
    for entry in environ.split(|&b| b == 0) {
        let entry = String::from_utf8_lossy(entry);
        let Some((key, value)) = entry.split_once('=') else {
            continue;
        };
        let parsed = value.parse::<u32>().ok().filter(|&id| id != 0);
        if key == "SteamAppId" {
            if let Some(id) = parsed {
                return Some(id);
            }
        } else if key == "STEAM_COMPAT_APP_ID" && parsed.is_some() {
            compat = parsed;
        }
    }
    compat
}

/// Process name from a NUL-separated cmdline: basename of argv[0] (splitting
/// on '/' and '\'), with a trailing .exe stripped case-insensitively. None if
/// argv[0] is empty.
fn process_name(cmdline: &[u8]) -> Option<String> {
    let argv0 = argv0(cmdline);
    if argv0.is_empty() {
        return None;
    }
    let argv0 = String::from_utf8_lossy(argv0);
    let base = argv0.rsplit(['/', '\\']).next().unwrap_or(&argv0);
    let name = match base.get(base.len().saturating_sub(4)..) {
        Some(suffix) if suffix.eq_ignore_ascii_case(".exe") => &base[..base.len() - 4],
        _ => base,
    };
    Some(name.to_string())
}

/// starttime (field 22) from /proc/<pid>/stat. Fields are parsed after the
/// LAST ')' because comm may contain spaces and parens; after the ')' the
/// first field is field 3, so starttime is index 19 of the whitespace split.
fn stat_starttime(stat: &str) -> Option<u64> {
    let close = stat.rfind(')')?;
    stat[close + 1..].split_whitespace().nth(19)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIBRARYFOLDERS_VDF: &str = r#"
"libraryfolders"
{
	"0"
	{
		"path"		"/home/alice/.local/share/Steam"
		"label"		""
		"apps"
		{
			"1422450"		"123456789"
			"440"		"987654321"
		}
	}
	"1"
	{
		"path"		"/mnt/games/SteamLibrary"
		"label"		"Games"
		"apps"
		{
			"730"		"555555555"
		}
	}
}
"#;

    const APPMANIFEST_1422450_ACF: &str = r#"
"AppState"
{
	"appid"		"1422450"
	"Universe"		"1"
	"name"		"Deadlock"
	"StateFlags"		"4"
	"UserConfig"
	{
		"language"		"english"
	}
	"InstalledDepots"
	{
		"1422451"
		{
			"manifest"		"111222333"
		}
	}
}
"#;

    #[test]
    fn vdf_values_libraryfolders() {
        assert_eq!(
            vdf_values(LIBRARYFOLDERS_VDF, "path"),
            vec!["/home/alice/.local/share/Steam", "/mnt/games/SteamLibrary"]
        );
    }

    #[test]
    fn vdf_values_appmanifest_name() {
        let names = vdf_values(APPMANIFEST_1422450_ACF, "name");
        assert_eq!(names.first(), Some(&"Deadlock"));
    }

    #[test]
    fn steam_app_id_prefers_steam_app_id() {
        assert_eq!(
            steam_app_id(b"SteamAppId=123\0STEAM_COMPAT_APP_ID=730\0"),
            Some(123)
        );
    }

    #[test]
    fn steam_app_id_compat_fallback() {
        assert_eq!(
            steam_app_id(b"PATH=/usr/bin\0STEAM_COMPAT_APP_ID=730\0"),
            Some(730)
        );
    }

    #[test]
    fn steam_app_id_zero_ignored() {
        assert_eq!(steam_app_id(b"SteamAppId=0\0"), None);
        assert_eq!(
            steam_app_id(b"SteamAppId=0\0STEAM_COMPAT_APP_ID=730\0"),
            Some(730)
        );
    }

    #[test]
    fn steam_app_id_unparsable_or_missing() {
        assert_eq!(steam_app_id(b"SteamAppId=abc\0"), None);
        assert_eq!(steam_app_id(b"HOME=/home/alice\0"), None);
        assert_eq!(steam_app_id(b""), None);
    }

    #[test]
    fn process_name_windows_path() {
        assert_eq!(
            process_name(b"C:\\Games\\Deadlock\\project8.exe\0--arg\0"),
            Some("project8".to_string())
        );
    }

    #[test]
    fn process_name_unix_path() {
        assert_eq!(process_name(b"/usr/bin/foo\0"), Some("foo".to_string()));
    }

    #[test]
    fn process_name_exe_suffix_case_insensitive() {
        assert_eq!(process_name(b"Z:\\x\\Game.EXE"), Some("Game".to_string()));
    }

    #[test]
    fn process_name_empty_argv0() {
        assert_eq!(process_name(b""), None);
        assert_eq!(process_name(b"\0foo\0"), None);
    }

    #[test]
    fn stat_starttime_with_parens_and_spaces_in_comm() {
        let mut tokens = vec!["S".to_string()];
        for field in 4..22 {
            tokens.push(field.to_string());
        }
        tokens.push("98765".to_string());
        let stat = format!("1234 (weird) comm (x)) {}", tokens.join(" "));
        assert_eq!(stat_starttime(&stat), Some(98765));
    }

    #[test]
    fn stat_starttime_plain() {
        let mut tokens = vec!["S".to_string()];
        for field in 4..22 {
            tokens.push(field.to_string());
        }
        tokens.push("42".to_string());
        let stat = format!("7 (bash) {}", tokens.join(" "));
        assert_eq!(stat_starttime(&stat), Some(42));
    }

    #[test]
    fn stat_starttime_tolerates_invalid_utf8_in_comm() {
        // comm is cut to 15 bytes by the kernel, so a non-ASCII exe name (here
        // ゲーム名 truncated mid-character) is not valid UTF-8; the lossy
        // conversion must still parse field 22 after the last ')'.
        let mut tokens = vec!["S".to_string()];
        for field in 4..22 {
            tokens.push(field.to_string());
        }
        tokens.push("4242".to_string());
        let mut bytes = b"1234 (\xe3\x82\xb2\xe3\x83\xbc\xe3\x83\xa0\xe5\x90\x8d\xe5)".to_vec();
        bytes.push(b' ');
        bytes.extend_from_slice(tokens.join(" ").as_bytes());
        let stat = String::from_utf8_lossy(&bytes);
        assert_eq!(stat_starttime(&stat), Some(4242));
    }

    #[test]
    fn format_elapsed_examples() {
        assert_eq!(format_elapsed(7980), "2h 13m");
        assert_eq!(format_elapsed(780), "13m");
        assert_eq!(format_elapsed(59), "0m");
        assert_eq!(format_elapsed(3600), "1h 0m");
    }

    #[test]
    fn is_icon_name_accepts_library_cache_icon() {
        assert!(is_icon_name("f6da1420a173324d49bcd470fa3eee781ad0fa5e.jpg"));
    }

    #[test]
    fn is_icon_name_rejects_other_files() {
        assert!(!is_icon_name("header.jpg"));
        assert!(!is_icon_name("logo.png"));
        // 39 hex chars: too short.
        assert!(!is_icon_name("f6da1420a173324d49bcd470fa3eee781ad0fa5.jpg"));
        // 40 hex chars but not .jpg.
        assert!(!is_icon_name(
            "f6da1420a173324d49bcd470fa3eee781ad0fa5e.png"
        ));
        // 40 chars but not hex.
        let not_hex = format!("{}.jpg", "z".repeat(40));
        assert!(!is_icon_name(&not_hex));
    }

    #[test]
    fn find_icon_in_skips_dirs_and_fixed_names() {
        let dir =
            std::env::temp_dir().join(format!("glasspane-test-find-icon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // A 40-hex-named SUBDIRECTORY must be skipped.
        std::fs::create_dir_all(dir.join("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.jpg")).unwrap();
        std::fs::write(dir.join("header.jpg"), b"banner").unwrap();
        let icon = dir.join("f6da1420a173324d49bcd470fa3eee781ad0fa5e.jpg");
        std::fs::write(&icon, b"icon").unwrap();
        assert_eq!(find_icon_in(&dir), Some(icon));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn find_icon_in_missing_dir() {
        let dir = std::env::temp_dir().join(format!(
            "glasspane-test-find-icon-missing-{}",
            std::process::id()
        ));
        assert_eq!(find_icon_in(&dir), None);
    }

    #[test]
    fn ends_with_exe_detection() {
        assert!(ends_with_exe(b"game.exe"));
        assert!(ends_with_exe(b"GAME.EXE"));
        assert!(ends_with_exe(b".exe"));
        assert!(!ends_with_exe(b"exe"));
        assert!(!ends_with_exe(b".ex"));
        assert!(!ends_with_exe(b"game.exe.bak"));
        assert!(!ends_with_exe(b""));
    }

    #[test]
    fn argv0_nul_split() {
        assert_eq!(argv0(b"foo\0bar\0"), &b"foo"[..]);
        assert_eq!(argv0(b"foobar"), &b"foobar"[..]);
        assert_eq!(argv0(b""), &b""[..]);
        assert_eq!(argv0(b"\0x"), &b""[..]);
    }

    #[test]
    fn quoted_tokens_parsing() {
        assert_eq!(quoted_tokens("\"a\" \"b\""), vec!["a", "b"]);
        // Unterminated quote: tokens before it are kept, the rest is dropped.
        assert_eq!(quoted_tokens("\"a\" \"b"), vec!["a"]);
        assert_eq!(quoted_tokens("no quotes here"), Vec::<&str>::new());
        assert_eq!(quoted_tokens("\"\""), vec![""]);
    }

    #[test]
    fn vdf_values_key_match() {
        let text = "\"NAME\"\t\"Deadlock\"\n\"onlyone\"\n\"a\" \"b\" \"c\"\n\"apps\"\n";
        // Key match is case-insensitive; 1- or 3-token lines and nested-block
        // key lines yield nothing.
        assert_eq!(vdf_values(text, "name"), vec!["Deadlock"]);
        assert_eq!(vdf_values(text, "Name"), vec!["Deadlock"]);
        assert_eq!(vdf_values(text, "apps"), Vec::<&str>::new());
    }

    #[test]
    fn steam_app_id_priority_and_skips() {
        // STEAM_COMPAT_APP_ID first: SteamAppId still wins.
        assert_eq!(
            steam_app_id(b"STEAM_COMPAT_APP_ID=730\0SteamAppId=123\0"),
            Some(123)
        );
        // A non-UTF8 entry before a valid one does not break parsing.
        assert_eq!(steam_app_id(b"\xff\xfe\0SteamAppId=123\0"), Some(123));
        // Entries without '=' are skipped.
        assert_eq!(
            steam_app_id(b"JUSTKEY\0STEAM_COMPAT_APP_ID=730\0"),
            Some(730)
        );
        assert_eq!(steam_app_id(b"JUSTKEY"), None);
    }

    #[test]
    fn process_name_edge_cases() {
        // argv0 exactly ".exe" strips to an empty name.
        assert_eq!(process_name(b".exe"), Some(String::new()));
        // Multibyte char before ".exe".
        assert_eq!(
            process_name("Café.exe".as_bytes()),
            Some("Café".to_string())
        );
        // Short name: no panic when len < 4.
        assert_eq!(process_name(b"ab"), Some("ab".to_string()));
    }

    #[test]
    fn stat_starttime_rejects_bad_input() {
        // No ')' at all.
        assert_eq!(stat_starttime("1234 (bash"), None);
        // Too few fields after ')'.
        assert_eq!(stat_starttime("1234 (bash) S 1 2"), None);
        // Non-numeric starttime.
        let mut tokens = vec!["S".to_string()];
        for field in 4..22 {
            tokens.push(field.to_string());
        }
        tokens.push("abc".to_string());
        let stat = format!("1234 (bash) {}", tokens.join(" "));
        assert_eq!(stat_starttime(&stat), None);
    }

    #[test]
    fn format_elapsed_boundaries() {
        assert_eq!(format_elapsed(0), "0m");
        assert_eq!(format_elapsed(3599), "59m");
        assert_eq!(format_elapsed(90000), "25h 0m");
    }
}
