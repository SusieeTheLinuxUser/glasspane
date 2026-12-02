//! Play session history in `$XDG_DATA_HOME/glasspane/sessions.jsonl` (one JSON
//! object per line, atomic rewrite on save).

use std::io::Write;
use std::path::{Path, PathBuf};

use gtk4::glib;
use serde::{Deserialize, Serialize};

/// A game that started at most this long after the last session ended
/// continues it (two 30 s polls; a quick relaunch counts as one session).
const SAME_SESSION_SLACK_SECS: i64 = 60;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Session {
    pub game: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<u32>,
    /// Unix seconds.
    pub start: i64,
    /// Unix seconds.
    pub end: i64,
}

pub struct History {
    path: PathBuf,
    sessions: Vec<Session>,
    dirty: bool,
}

impl History {
    /// History at the default path: `$XDG_DATA_HOME/glasspane/sessions.jsonl`.
    pub fn open_default() -> History {
        History::open(
            glib::user_data_dir()
                .join("glasspane")
                .join("sessions.jsonl"),
        )
    }

    /// Loads the file; blank or unparsable lines are skipped (a crash may leave
    /// a torn last line), a missing file means an empty history. Never panics.
    pub fn open(path: PathBuf) -> History {
        let mut sessions = Vec::new();
        if let Ok(text) = std::fs::read_to_string(&path) {
            for line in text.lines() {
                if line.trim().is_empty() {
                    continue;
                }
                if let Ok(session) = serde_json::from_str::<Session>(line) {
                    sessions.push(session);
                }
            }
        }
        History {
            path,
            sessions,
            dirty: false,
        }
    }

    /// Records an observation: `(name, app_id, start_unix)` of the running game,
    /// or None when no game is running (then nothing changes). The same game
    /// that started before the last session's end (plus slack for the poll
    /// interval) extends that session: this covers the start time moving when
    /// a launcher process exits, and an overlay restart (the start comes from
    /// /proc). Anything else starts a new session, so sessions never overlap.
    pub fn observe(&mut self, now: i64, game: Option<(&str, Option<u32>, i64)>) {
        let Some((name, app_id, start)) = game else {
            return;
        };
        if let Some(last) = self.sessions.last_mut()
            && last.game == name
            && start <= last.end + SAME_SESSION_SLACK_SECS
        {
            let end = last.end.max(now);
            if end != last.end {
                last.end = end;
                self.dirty = true;
            }
            return;
        }
        self.sessions.push(Session {
            game: name.to_string(),
            app_id,
            start,
            end: now,
        });
        self.dirty = true;
    }

    /// Total seconds of `game` played within [from, to], clipped at both ends.
    pub fn total_between(&self, game: &str, from: i64, to: i64) -> i64 {
        self.sessions
            .iter()
            .filter(|s| s.game == game)
            .map(|s| (s.end.min(to) - s.start.max(from)).max(0))
            .sum()
    }

    /// Persists all sessions if anything changed since the last save.
    pub fn save_if_dirty(&mut self) {
        if !self.dirty {
            return;
        }
        match write_sessions(&self.path, &self.sessions) {
            Ok(()) => self.dirty = false,
            Err(e) => eprintln!("glasspane: could not save play history: {e}"),
        }
    }
}

// ponytail: the whole file is rewritten on each save — fine for thousands of
// sessions; switch to append-only if it ever grows huge.
fn write_sessions(path: &Path, sessions: &[Session]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp_name = path.file_name().unwrap_or_default().to_owned();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    let mut file = std::fs::File::create(&tmp)?;
    for session in sessions {
        let mut line = serde_json::to_string(session).map_err(std::io::Error::other)?;
        line.push('\n');
        file.write_all(line.as_bytes())?;
    }
    file.sync_all()?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Unix time of midnight at the start of `now_local`'s day, in `now_local`'s
/// own timezone.
pub fn today_start(now_local: &glib::DateTime) -> i64 {
    midnight(now_local, 0).to_unix()
}

/// Unix time of midnight of this week's Monday (day_of_week: 1 = Monday), in
/// `now_local`'s own timezone; add_days keeps wall-clock time, so DST is handled.
pub fn week_start(now_local: &glib::DateTime) -> i64 {
    midnight(now_local, -(now_local.day_of_week() - 1)).to_unix()
}

/// Midnight of the day `day_offset` days away from `now_local`'s day.
/// Falls back to `now_local` itself rather than panicking in a UI timer.
fn midnight(now_local: &glib::DateTime, day_offset: i32) -> glib::DateTime {
    glib::DateTime::new(
        &now_local.timezone(),
        now_local.year(),
        now_local.month(),
        now_local.day_of_month(),
        0,
        0,
        0.0,
    )
    .and_then(|day| day.add_days(day_offset))
    .unwrap_or_else(|_| now_local.clone())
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

    fn session(game: &str, start: i64, end: i64) -> Session {
        Session {
            game: game.to_string(),
            app_id: None,
            start,
            end,
        }
    }

    #[test]
    fn observe_extend_and_new_sessions() {
        let dir = temp_dir("observe");
        let mut h = History::open(dir.join("sessions.jsonl"));
        h.observe(1000, Some(("Deadlock", Some(1422450), 900)));
        assert_eq!(
            h.sessions,
            vec![Session {
                game: "Deadlock".to_string(),
                app_id: Some(1422450),
                start: 900,
                end: 1000,
            }]
        );
        // Same game, start jittered by a second: extends end.
        h.observe(1100, Some(("Deadlock", Some(1422450), 901)));
        assert_eq!(h.sessions.len(), 1);
        assert_eq!(h.sessions[0].end, 1100);
        // Earlier now never shrinks end.
        h.observe(1050, Some(("Deadlock", Some(1422450), 901)));
        assert_eq!(h.sessions[0].end, 1100);
        // Launcher exited, so the earliest start moved later: still one session.
        h.observe(1130, Some(("Deadlock", Some(1422450), 960)));
        assert_eq!(h.sessions.len(), 1);
        assert_eq!((h.sessions[0].start, h.sessions[0].end), (900, 1130));
        // Started well after the last session ended: a second session.
        h.observe(2000, Some(("Deadlock", Some(1422450), 1500)));
        assert_eq!(h.sessions.len(), 2);
        assert_eq!(h.sessions[1].start, 1500);
        // A different game: another new session.
        h.observe(2100, Some(("Other", None, 2050)));
        assert_eq!(h.sessions.len(), 3);
        // None changes nothing.
        h.observe(2200, None);
        assert_eq!(h.sessions.len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn total_between_clips_and_filters() {
        let dir = temp_dir("total");
        let mut h = History::open(dir.join("sessions.jsonl"));
        h.sessions = vec![
            session("A", 100, 200),
            session("A", 300, 500),
            session("B", 0, 1000),
        ];
        // Overlap clipped at both ends: [100,200]∩[150,350] + [300,500]∩[150,350].
        assert_eq!(h.total_between("A", 150, 350), 100);
        // Sessions fully outside contribute 0.
        assert_eq!(h.total_between("A", 600, 700), 0);
        // Other games are ignored.
        assert_eq!(h.total_between("B", 250, 350), 100);
        assert_eq!(h.total_between("A", 0, 1000), 300);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_open_roundtrip() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("sessions.jsonl");
        let mut h = History::open(path.clone());
        h.observe(1000, Some(("Deadlock", Some(1422450), 900)));
        h.observe(2000, Some(("Other", None, 1900)));
        h.save_if_dirty();
        // No .tmp file is left behind.
        assert!(!dir.join("sessions.jsonl.tmp").exists());
        // app_id is omitted when None.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.lines().next().unwrap().contains("\"app_id\":1422450"));
        assert!(!text.lines().nth(1).unwrap().contains("app_id"));
        // Round-trips.
        let h2 = History::open(path.clone());
        assert_eq!(h2.sessions, h.sessions);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_tolerates_torn_last_line_and_missing_file() {
        let dir = temp_dir("torn");
        let path = dir.join("sessions.jsonl");
        let mut h = History::open(path.clone());
        h.observe(1000, Some(("Deadlock", Some(1422450), 900)));
        h.observe(2000, Some(("Other", None, 1900)));
        h.save_if_dirty();
        // Simulate a crash mid-write: append a torn line.
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str("{\"game\": \"tor");
        std::fs::write(&path, text).unwrap();
        let h2 = History::open(path.clone());
        assert_eq!(h2.sessions.len(), 2);
        // Missing file = empty history.
        let h3 = History::open(dir.join("missing.jsonl"));
        assert!(h3.sessions.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn today_and_week_start_in_utc() {
        let tz = glib::TimeZone::utc();
        // Wednesday 2026-12-02 15:30 UTC.
        let now = glib::DateTime::new(&tz, 2026, 12, 2, 15, 30, 0.0).unwrap();
        assert_eq!(now.day_of_week(), 3);
        let today = glib::DateTime::new(&tz, 2026, 12, 2, 0, 0, 0.0)
            .unwrap()
            .to_unix();
        let monday = glib::DateTime::new(&tz, 2026, 11, 30, 0, 0, 0.0)
            .unwrap()
            .to_unix();
        assert_eq!(today, 1796169600);
        assert_eq!(monday, 1795996800);
        assert_eq!(today_start(&now), today);
        assert_eq!(week_start(&now), monday);
        // Sunday 2026-12-06 belongs to the week that started Monday 2026-11-30.
        let sunday = glib::DateTime::new(&tz, 2026, 12, 6, 10, 0, 0.0).unwrap();
        assert_eq!(week_start(&sunday), monday);
        // Monday itself starts its own week.
        let monday_dt = glib::DateTime::new(&tz, 2026, 11, 30, 8, 0, 0.0).unwrap();
        assert_eq!(week_start(&monday_dt), monday);
    }
}
