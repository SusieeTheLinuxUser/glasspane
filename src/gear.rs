//! The "Gear" panel's only data source: Rig Hub's read-only status file
//! `rig-hub-status.json` (see rig-hub's `write_status`). Glasspane never talks
//! to D-Bus, USB or any hardware itself; a missing, stale or garbled file just
//! means "Rig Hub not running".

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// A status file at least this old is only trusted while a rig-hub process is
/// alive: Rig Hub rewrites the file only when the values change, so an idle
/// Rig Hub can leave an older (but still current) file behind.
const STALE_AFTER: Duration = Duration::from_secs(10);

/// An mtime this far ahead of `now` still counts as fresh: a small skew (NTP,
/// filesystem timestamp granularity) must not make the file look stale.
/// Anything larger is a real clock step backwards and falls through to the
/// process check like any stale file.
const MAX_FUTURE_SKEW: Duration = Duration::from_secs(5);

/// Never read more than this from the status file; anything bigger is not ours.
const MAX_BYTES: u64 = 1 << 20;

/// Parsed `rig-hub-status.json`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct GearStatus {
    /// Compact headset battery for status-bar widgets ("75%", "" when unknown).
    pub panel: String,
    /// (label, value) rows, e.g. ("Liquid", "42.5 °C"). New rows Rig Hub adds
    /// (a mic mute/level row, say) show up here without a glasspane change.
    pub rows: Vec<(String, String)>,
}

/// Parses the status JSON the way Rig Hub's KDE widget does: `rows` must be an
/// array and rows that are not [string, string] are dropped; a missing or
/// non-string `panel` is "". `None` when the text is not the status JSON at
/// all (a garbled file).
pub fn parse(text: &str) -> Option<GearStatus> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let rows = v.get("rows")?.as_array()?;
    let panel = v
        .get("panel")
        .and_then(|p| p.as_str())
        .unwrap_or("")
        .to_string();
    let rows = rows
        .iter()
        .filter_map(|r| {
            let pair = r.as_array()?;
            Some((
                pair.first()?.as_str()?.to_string(),
                pair.get(1)?.as_str()?.to_string(),
            ))
        })
        .collect();
    Some(GearStatus { panel, rows })
}

/// `rig-hub-status.json` where Rig Hub writes it: XDG_RUNTIME_DIR when that is
/// an absolute path to a directory, else `${XDG_CACHE_HOME:-$HOME/.cache}/rig-hub`.
/// Read-only: unlike Rig Hub we never create the fallback directory.
pub fn status_path() -> Option<PathBuf> {
    status_path_in(runtime_dir(), cache_dir())
}

/// XDG_RUNTIME_DIR when set and absolute (what `dirs::runtime_dir` reports).
fn runtime_dir() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    p.is_absolute().then_some(p)
}

/// XDG_CACHE_HOME when set and absolute, else $HOME/.cache (what `dirs::cache_dir` reports).
fn cache_dir() -> Option<PathBuf> {
    if let Some(c) = std::env::var_os("XDG_CACHE_HOME") {
        let p = PathBuf::from(c);
        if p.is_absolute() {
            return Some(p);
        }
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache"))
}

/// `status_path` with the environment sources as parameters, so tests can point
/// them at temp dirs.
pub fn status_path_in(runtime: Option<PathBuf>, cache: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(dir) = runtime.filter(|d| d.is_dir()) {
        return Some(dir.join("rig-hub-status.json"));
    }
    cache.map(|c| c.join("rig-hub").join("rig-hub-status.json"))
}

/// Reads and parses the status file; `None` ("Rig Hub not running") when it is
/// missing, unreadable, too big, garbled, or stale with no rig-hub process
/// alive — the file outlives Rig Hub, and stale numbers would look live.
pub fn read(path: &Path) -> Option<GearStatus> {
    read_with(path, SystemTime::now(), process_alive)
}

/// `read` with `now` for the staleness check and `alive` for the process check,
/// so tests can supply both.
fn read_with(path: &Path, now: SystemTime, alive: impl FnOnce() -> bool) -> Option<GearStatus> {
    use std::io::Read;
    let meta = std::fs::metadata(path).ok()?;
    // Not a regular file (a FIFO would block the read) or too big: not ours.
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    // Cap the read itself: the file could grow between the metadata check and here.
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() > MAX_BYTES as usize {
        return None;
    }
    let status = parse(&text)?;
    // An mtime in the future counts as fresh only within a small skew; a real
    // clock step backwards must not make an arbitrarily old file look live.
    let fresh = meta
        .modified()
        .ok()
        .is_some_and(|m| match now.duration_since(m) {
            Ok(age) => age < STALE_AFTER,
            Err(_) => m
                .duration_since(now)
                .is_ok_and(|skew| skew <= MAX_FUTURE_SKEW),
        });
    if fresh || alive() { Some(status) } else { None }
}

/// The default status file, read; `None` when Rig Hub is not running.
pub fn read_default() -> Option<GearStatus> {
    read(&status_path()?)
}

/// Whether a process named `rig-hub` is running — the KDE widget's `pgrep -x rig-hub`.
fn process_alive() -> bool {
    process_alive_in(Path::new("/proc"))
}

/// `process_alive` with the proc mount as a parameter, so tests can fake it.
fn process_alive_in(proc: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(proc) else {
        return false;
    };
    entries.flatten().any(|e| {
        std::fs::read_to_string(e.path().join("comm"))
            .map(|c| c.trim() == "rig-hub")
            .unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = include_str!("../tests/fixtures/rig-hub-status.json");
    const MINIMAL: &str = include_str!("../tests/fixtures/rig-hub-status-minimal.json");
    const GARBLED: &str = include_str!("../tests/fixtures/rig-hub-status-garbled.json");

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("glasspane-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_full_fixture() {
        let s = parse(FULL).expect("fixture parses");
        assert_eq!(s.panel, "75%");
        assert_eq!(s.rows.len(), 7);
        assert!(
            s.rows
                .iter()
                .any(|(l, v)| l.contains("Headset") && v.starts_with("75%"))
        );
        assert!(
            s.rows
                .iter()
                .any(|(l, v)| l.contains("Liquid") && v == "42.5 °C")
        );
        assert!(
            s.rows
                .iter()
                .any(|(l, v)| l.contains("Pump") && v == "2450 rpm")
        );
        assert!(
            s.rows
                .iter()
                .any(|(l, v)| l.contains("Fans") && v == "1180 rpm")
        );
        assert!(
            s.rows
                .iter()
                .any(|(l, v)| l.contains("Mouse") && v == "1600 DPI")
        );
    }

    #[test]
    fn parses_minimal_fixture() {
        let s = parse(MINIMAL).expect("fixture parses");
        assert_eq!(s.panel, "");
        assert_eq!(s.rows.len(), 6);
        assert!(s.rows.iter().all(|(_, v)| v == "–"));
    }

    #[test]
    fn garbled_fixture_is_none() {
        assert!(parse(GARBLED).is_none());
        assert!(parse("").is_none());
        assert!(parse("not json").is_none());
        assert!(parse("[]").is_none());
        assert!(parse("{}").is_none());
        assert!(parse(r#"{"rows":"nope"}"#).is_none());
    }

    #[test]
    fn parse_drops_bad_rows_and_defaults_panel() {
        let s = parse(r#"{"panel":5,"rows":[["a",1],["b","c"],["only-one"],null,"x"]}"#)
            .expect("rows array is enough");
        assert_eq!(s.panel, "");
        assert_eq!(s.rows, vec![("b".to_string(), "c".to_string())]);
    }

    #[test]
    fn status_path_prefers_runtime_dir_when_it_is_a_dir() {
        let dir = temp_dir("path");
        let runtime = dir.join("run");
        std::fs::create_dir_all(&runtime).unwrap();
        let cache = dir.join("cache");
        assert_eq!(
            status_path_in(Some(runtime.clone()), Some(cache.clone())),
            Some(runtime.join("rig-hub-status.json"))
        );
        // not a directory (or relative): fall back to the cache dir
        assert_eq!(
            status_path_in(Some(dir.join("missing")), Some(cache.clone())),
            Some(cache.join("rig-hub").join("rig-hub-status.json"))
        );
        assert_eq!(
            status_path_in(Some(PathBuf::from("relative")), Some(cache.clone())),
            Some(cache.join("rig-hub").join("rig-hub-status.json"))
        );
        // no runtime at all: cache fallback; no cache either: None
        assert_eq!(
            status_path_in(None, Some(cache.clone())),
            Some(cache.join("rig-hub").join("rig-hub-status.json"))
        );
        assert_eq!(status_path_in(None, None), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn read_returns_parsed_status_when_fresh() {
        let dir = temp_dir("read-fresh");
        let path = dir.join("rig-hub-status.json");
        std::fs::write(&path, FULL).unwrap();
        let s = read_with(&path, SystemTime::now(), || false).expect("fresh file");
        assert_eq!(s.panel, "75%");
        assert_eq!(s.rows.len(), 7);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn read_treats_old_file_as_not_running_without_a_process() {
        let dir = temp_dir("read-old");
        let path = dir.join("rig-hub-status.json");
        std::fs::write(&path, FULL).unwrap();
        let old = SystemTime::now() - Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert!(read_with(&path, SystemTime::now(), || false).is_none());
        // ...but a live rig-hub process makes the same old file count again
        let s = read_with(&path, SystemTime::now(), || true).expect("alive");
        assert_eq!(s.rows.len(), 7);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn read_staleness_boundary_is_strict() {
        let dir = temp_dir("read-boundary");
        let path = dir.join("rig-hub-status.json");
        std::fs::write(&path, FULL).unwrap();
        let mtime = SystemTime::now() - Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        // One second below the threshold: fresh. Exactly at it: stale.
        assert!(
            read_with(&path, mtime + STALE_AFTER - Duration::from_secs(1), || {
                false
            })
            .is_some()
        );
        assert!(read_with(&path, mtime + STALE_AFTER, || false).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn read_handles_missing_garbled_and_oversized() {
        let dir = temp_dir("read-bad");
        let now = SystemTime::now();
        assert!(read_with(&dir.join("missing.json"), now, || true).is_none());

        let garbled = dir.join("garbled.json");
        std::fs::write(&garbled, GARBLED).unwrap();
        assert!(read_with(&garbled, now, || true).is_none());

        let big = dir.join("big.json");
        std::fs::write(&big, vec![b' '; (MAX_BYTES + 1) as usize]).unwrap();
        assert!(read_with(&big, now, || true).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[cfg(unix)]
    fn read_rejects_non_regular_files() {
        let dir = temp_dir("read-nonregular");
        // A directory at the status path is not a status file.
        let sub = dir.join("rig-hub-status.json");
        std::fs::create_dir_all(&sub).unwrap();
        assert!(read_with(&sub, SystemTime::now(), || true).is_none());
        std::fs::remove_dir_all(&sub).ok();

        // A FIFO must not be opened either: the read would block until a writer appears.
        let fifo = dir.join("fifo");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if made {
            assert!(read_with(&fifo, SystemTime::now(), || true).is_none());
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn read_counts_small_future_mtime_as_fresh() {
        let dir = temp_dir("read-future-skew");
        let path = dir.join("rig-hub-status.json");
        std::fs::write(&path, MINIMAL).unwrap();
        // A small skew (timestamp granularity, NTP) is still fresh.
        let skewed = SystemTime::now() + Duration::from_secs(2);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(skewed)
            .unwrap();
        assert!(read_with(&path, SystemTime::now(), || false).is_some());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn read_large_future_mtime_needs_a_live_process() {
        let dir = temp_dir("read-future-step");
        let path = dir.join("rig-hub-status.json");
        std::fs::write(&path, MINIMAL).unwrap();
        // A real clock step back (mtime an hour ahead of now): stale without a
        // rig-hub process, live with one.
        let future = SystemTime::now() + Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(future)
            .unwrap();
        assert!(read_with(&path, SystemTime::now(), || false).is_none());
        assert!(read_with(&path, SystemTime::now(), || true).is_some());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn process_alive_scans_proc_comm() {
        let dir = temp_dir("proc");
        let pid = dir.join("1234");
        std::fs::create_dir_all(&pid).unwrap();
        std::fs::write(pid.join("comm"), "rig-hub\n").unwrap();
        assert!(process_alive_in(&dir));

        std::fs::write(pid.join("comm"), "rig-hubd\n").unwrap();
        assert!(!process_alive_in(&dir));
        std::fs::write(pid.join("comm"), "bash\n").unwrap();
        assert!(!process_alive_in(&dir));

        assert!(!process_alive_in(&dir.join("missing")));
        std::fs::remove_dir_all(&dir).ok();
    }
}
