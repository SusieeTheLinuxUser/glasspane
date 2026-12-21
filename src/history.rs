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
    /// Earliest possible start after a detected sleep or clock step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resume_at: Option<i64>,
}

/// Temporary final JSON line when no game was detected after a gap.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PendingResume {
    pending_resume: i64,
}

pub struct History {
    path: PathBuf,
    sessions: Vec<Session>,
    dirty: bool,
    last_poll: Option<(i64, i64)>,
    pending_resume: Option<i64>,
    /// The file exists but couldn't be read: never save over it this run.
    read_failed: bool,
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
    /// a torn last line, even one cut inside a multibyte game name, so the file
    /// is read as bytes, not UTF-8 text), a missing file means an empty
    /// history. Any other read error (permissions, I/O) disables saving for
    /// this run, so an empty in-memory history never overwrites the real file.
    /// Never panics.
    pub fn open(path: PathBuf) -> History {
        let mut sessions = Vec::new();
        let mut pending_resume = None;
        let mut read_failed = false;
        match std::fs::read(&path) {
            Ok(bytes) => {
                for line in bytes.split(|b| *b == b'\n') {
                    if line.iter().all(|b| b.is_ascii_whitespace()) {
                        continue;
                    }
                    if let Ok(session) = serde_json::from_slice::<Session>(line) {
                        sessions.push(session);
                        pending_resume = None;
                    } else if let Ok(marker) = serde_json::from_slice::<PendingResume>(line) {
                        pending_resume = Some(marker.pending_resume);
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                eprintln!(
                    "glasspane: could not read play history {}: {e}; not saving this run",
                    path.display()
                );
                read_failed = true;
            }
        }
        History {
            path,
            sessions,
            dirty: false,
            last_poll: None,
            pending_resume,
            read_failed,
        }
    }

    pub fn poll(&mut self, now: i64, mono: i64, game: Option<(&str, Option<u32>, i64)>) {
        // Linux monotonic time pauses during suspend. A change in the offset
        // excludes sleep and clock steps but keeps awake time between polls.
        // Ignore small changes within the normal relaunch grace period.
        if let Some((wall, ticks)) = self.last_poll.replace((now, mono)) {
            let awake = mono.saturating_sub(ticks);
            let resume = now.saturating_sub(awake);
            if resume.saturating_sub(wall) > SAME_SESSION_SLACK_SECS {
                self.pending_resume = Some(resume);
                self.dirty = true;
            }
        }
        self.observe(now, game);
    }

    /// Records an observation: `(name, app_id, start_unix)` of the running game,
    /// or None when no game is running (then nothing changes). The same game
    /// that started before the last session's end (plus slack for the poll
    /// interval) extends that session: this covers the start time moving when
    /// a launcher process exits, and an overlay restart (the start comes from
    /// /proc). The start can also move earlier when an earlier process is only
    /// seen in a later scan — but only while `now` is at or past the session's
    /// recorded end. `end` tracks the last recorded `now`, so after a clock
    /// rollback later polls can still have `now < end` for a long time; during
    /// that whole window the recorded start is kept (`detect_and_record`
    /// derives start from wall-clock now minus process uptime, so a backwards
    /// correction would otherwise look like an earlier process start and
    /// inflate the session). The adjusted start never goes before the previous session's
    /// end (sessions never overlap) or past the session's own end (a stored
    /// session is never inverted, even with legacy overlapping files).
    /// Anything else starts a new session whose start is clamped to at
    /// least the previous session's end, so sessions never overlap (a new
    /// session starts no earlier than the previous one ended).
    pub fn observe(&mut self, now: i64, game: Option<(&str, Option<u32>, i64)>) {
        let Some((name, app_id, start)) = game else {
            return;
        };
        let resume_at = self.pending_resume.take();
        let start = start.max(resume_at.unwrap_or(i64::MIN));
        // An earlier start must still not reach into the previous session.
        let prev_end = match self.sessions.len() {
            n if n >= 2 => self.sessions[n - 2].end,
            _ => i64::MIN,
        };
        // After a rollback the previous end can reach the resume boundary.
        // Still split here so a later scan cannot extend across the gap.
        if resume_at.is_none()
            && let Some(last) = self.sessions.last_mut()
            && same_game(last, name, app_id)
            && start <= last.end.saturating_add(SAME_SESSION_SLACK_SECS)
        {
            let old_end = last.end;
            let end = old_end.max(now);
            // `end` tracks the last recorded `now`, so now < old_end means the
            // wall clock is behind the recorded end (after a rollback this can
            // hold for many polls): keep the recorded start then.
            let start = if now >= old_end {
                last.start
                    .min(start.max(last.resume_at.unwrap_or(i64::MIN)))
                    .max(prev_end)
                    .min(end)
            } else {
                last.start
            };
            if end != old_end || start != last.start {
                last.end = end;
                last.start = start;
                self.dirty = true;
            }
            return;
        }
        // The game may have switched back and forth, so the reported start can
        // precede the previous session's end; clamp so sessions never overlap.
        let start = match self.sessions.last() {
            Some(last) => start.max(last.end),
            None => start,
        };
        self.sessions.push(Session {
            game: name.to_string(),
            app_id,
            start,
            // A backwards clock step must never store an inverted session.
            end: now.max(start),
            resume_at,
        });
        self.dirty = true;
    }

    /// Total seconds of this game played within [from, to], clipped at both
    /// ends. Steam games are matched by app id; other games are matched by name.
    pub fn total_between(&self, game: &str, app_id: Option<u32>, from: i64, to: i64) -> i64 {
        self.sessions
            .iter()
            .filter(|s| same_game(s, game, app_id))
            .map(|s| s.end.min(to).saturating_sub(s.start.max(from)).max(0))
            .fold(0, i64::saturating_add)
    }

    /// Persists all sessions if anything changed since the last save.
    pub fn save_if_dirty(&mut self) {
        if !self.dirty || self.read_failed {
            return;
        }
        match write_sessions(&self.path, &self.sessions, self.pending_resume) {
            Ok(()) => self.dirty = false,
            // Not eprintln!: it panics on a closed stderr (SIGHUP after the
            // terminal closed), which would skip the notes save that follows
            // in the shutdown handler.
            Err(e) => {
                let _ = writeln!(
                    std::io::stderr(),
                    "glasspane: could not save play history: {e}"
                );
            }
        }
    }
}

fn same_game(session: &Session, name: &str, app_id: Option<u32>) -> bool {
    same_identity(&session.game, session.app_id, name, app_id)
}

/// Whether two (name, app_id) pairs identify the same game: Steam games by
/// app id, other games by name; a missing app id never matches a present one.
pub fn same_identity(a_name: &str, a_app: Option<u32>, b_name: &str, b_app: Option<u32>) -> bool {
    match (a_app, b_app) {
        (Some(x), Some(y)) => x == y,
        (None, None) => a_name == b_name,
        _ => false,
    }
}

/// Play totals for one game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameTotal {
    pub name: String,
    pub app_id: Option<u32>,
    pub today: i64,
    pub week: i64,
    pub total: i64,
}

impl History {
    /// Per-game totals over the whole history: today and this week are
    /// clipped to [today_start/week_start, now], total to [.., now]. Sorted
    /// by total descending, then by name, so the panel order is stable.
    pub fn per_game_totals(&self, now_local: &glib::DateTime, now: i64) -> Vec<GameTotal> {
        let today = today_start(now_local);
        let week = week_start(now_local);
        let mut out: Vec<GameTotal> = Vec::new();
        for s in &self.sessions {
            let entry = match out
                .iter_mut()
                .find(|t| same_identity(&t.name, t.app_id, &s.game, s.app_id))
            {
                Some(entry) => entry,
                None => {
                    out.push(GameTotal {
                        name: s.game.clone(),
                        app_id: s.app_id,
                        today: 0,
                        week: 0,
                        total: 0,
                    });
                    out.last_mut().expect("just pushed")
                }
            };
            // Same clipping as total_between.
            let clipped = |from: i64| s.end.min(now).saturating_sub(s.start.max(from)).max(0);
            // Saturating like total_between: a legacy [i64::MIN, 0] session
            // clips to i64::MAX, and adding more must not overflow.
            entry.total = entry.total.saturating_add(clipped(i64::MIN));
            entry.today = entry.today.saturating_add(clipped(today));
            entry.week = entry.week.saturating_add(clipped(week));
        }
        out.sort_by(|a, b| b.total.cmp(&a.total).then_with(|| a.name.cmp(&b.name)));
        out
    }

    /// The `limit` most recent sessions by end time, newest first, for the
    /// stats panel's "Recent sessions" section. `end` is clipped at `now` (a
    /// session still running shows its elapsed so far); sessions that start
    /// entirely in the future (a legacy or rolled-back file) are skipped
    /// before the limit, so they never use up slots.
    pub fn recent_sessions(&self, now: i64, limit: usize) -> Vec<RecentSession> {
        let mut by_end: Vec<&Session> = self.sessions.iter().collect();
        by_end.sort_by_key(|s| std::cmp::Reverse(s.end));
        by_end
            .into_iter()
            .filter(|s| s.start <= now)
            .take(limit)
            .map(|s| RecentSession {
                name: s.game.clone(),
                app_id: s.app_id,
                start: s.start,
                end: s.end.min(now),
            })
            .collect()
    }
}

/// One row of the stats panel's "Recent sessions" section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentSession {
    pub name: String,
    pub app_id: Option<u32>,
    /// Unix seconds, as recorded.
    pub start: i64,
    /// Unix seconds, clipped at the `now` passed to `recent_sessions`.
    pub end: i64,
}

// ponytail: the whole file is rewritten on each save — fine for thousands of
// sessions; switch to append-only if it ever grows huge.
fn write_sessions(
    path: &Path,
    sessions: &[Session],
    pending_resume: Option<i64>,
) -> std::io::Result<()> {
    let mut bytes = Vec::new();
    for session in sessions {
        let mut line = serde_json::to_string(session).map_err(std::io::Error::other)?;
        line.push('\n');
        bytes.extend_from_slice(line.as_bytes());
    }
    if let Some(pending_resume) = pending_resume {
        let marker = PendingResume { pending_resume };
        let line = serde_json::to_string(&marker).map_err(std::io::Error::other)?;
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');
    }
    atomic_write(path, &bytes)
}

/// Atomically rewrites `path` with `bytes` (tmp file + fsync + rename), following
/// a symlink chain to its final target so a linked file (dotfiles) is written
/// through and the intermediate links stay intact. The existing file's mode is
/// kept. Shared by the play history and the notes file.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    // Follow the whole link chain (a dangling chain cannot be canonicalized);
    // the rename then lands on the final target. A chain that loops or runs
    // too deep is an error, never a replaced link.
    let Some(resolved) = resolve_links(path) else {
        return Err(std::io::Error::other(
            "glasspane: path is a symlink chain that loops or is too deep",
        ));
    };
    let path = resolved.as_path();
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    // The tmp file gets a unique name and is created exclusively
    // (O_CREAT|O_EXCL): a plain <name>.tmp could collide with a symlink (say
    // the chain notes.txt -> target.<pid>.0.tmp -> target), and
    // File::create would follow that link and truncate the real target before
    // the rename. On collision, try the next name; an occupied pathname is
    // never removed here — only a tmp file this save created is cleaned up.
    let base = path.file_name().unwrap_or_default().to_owned();
    let mut created = None;
    for attempt in 0..16 {
        let mut tmp_name = base.clone();
        tmp_name.push(format!(".{}.{attempt}.tmp", std::process::id()));
        let candidate = path.with_file_name(&tmp_name);
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        // A new file is private (0600); an existing file's mode is copied
        // over it below, so user choices stay.
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&candidate) {
            Ok(file) => {
                created = Some((candidate, file));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let Some((tmp, mut file)) = created else {
        return Err(std::io::Error::other(
            "glasspane: no free temporary name for the save",
        ));
    };
    let outcome = (|file: &mut std::fs::File| -> std::io::Result<()> {
        // Keep the existing file's mode: a 0600 file must not come back 0644.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = std::fs::metadata(path) {
                file.set_permissions(std::fs::Permissions::from_mode(meta.permissions().mode()))?;
            }
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)?;
        // fsync the directory too, so the rename itself survives a power cut.
        std::fs::File::open(dir)?.sync_all()?;
        Ok(())
    })(&mut file);
    if outcome.is_err() {
        // Remove only the tmp file this save created (the rename may already
        // have consumed it; then this is a no-op).
        let _ = std::fs::remove_file(&tmp);
    }
    outcome
}

/// `path` with its symlink chain followed to the final target: the first
/// non-link, or the last link when the chain dangles. Relative targets resolve
/// against the link's directory; an absolute target replaces the path. The
/// kernel resolves up to 40 links and fails with ELOOP on the 41st, so the
/// loop follows 40 links and then checks the result once more; a longer or
/// looping chain yields `None` so the caller can refuse instead of replacing
/// an intermediate link. Shared with the config save.
pub(crate) fn resolve_links(path: &Path) -> Option<PathBuf> {
    const MAX_LINKS: usize = 40;
    let mut current = path.to_path_buf();
    for _ in 0..=MAX_LINKS {
        match std::fs::read_link(&current) {
            Ok(target) => {
                current = match current.parent() {
                    Some(dir) if !dir.as_os_str().is_empty() => dir.join(target),
                    _ => target,
                };
            }
            // Not a link (or unreadable): this is the final target.
            Err(_) => return Some(current),
        }
    }
    None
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

/// "When" label for a session's start in the local timezone: "Today 18:32",
/// "Yesterday 21:05", otherwise "Mon 08 Dec 21:05" (plus the year when it is
/// not this year). Empty when the timestamp is out of glib's range.
pub fn session_when(start: i64, now_local: &glib::DateTime) -> String {
    let Some(at) = glib::DateTime::from_unix_local(start).ok() else {
        return String::new();
    };
    // Compare day boundaries in the session's own (local) timezone, so the
    // label is right even if `now_local` was built in another zone.
    let Some(now_at) = glib::DateTime::from_unix_local(now_local.to_unix()).ok() else {
        return String::new();
    };
    let time = at
        .format("%H:%M")
        .map(|t| t.to_string())
        .unwrap_or_default();
    let today = today_start(&now_at);
    let day = today_start(&at);
    let yesterday = midnight(&now_at, -1).to_unix();
    if day == today {
        format!("Today {time}")
    } else if day == yesterday {
        format!("Yesterday {time}")
    } else if at.year() == now_at.year() {
        let date = at
            .format("%a %d %b ")
            .map(|d| d.to_string())
            .unwrap_or_default();
        format!("{date}{time}")
    } else {
        let date = at
            .format("%a %d %b %Y ")
            .map(|d| d.to_string())
            .unwrap_or_default();
        format!("{date}{time}")
    }
}

/// Midnight of the day `day_offset` days away from `now_local`'s day.
/// Falls back to `now_local` itself rather than panicking in a UI timer.
fn midnight(now_local: &glib::DateTime, day_offset: i32) -> glib::DateTime {
    // Shift the date first, then build 00:00: on a day whose midnight is
    // skipped by DST, glib gives 01:00, which add_days would carry over.
    now_local
        .add_days(day_offset)
        .and_then(|day| {
            glib::DateTime::new(
                &now_local.timezone(),
                day.year(),
                day.month(),
                day.day_of_month(),
                0,
                0,
                0.0,
            )
        })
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
            resume_at: None,
        }
    }

    /// Non-symlink entries of `dir` whose name ends in ".tmp" (leftover tmp files).
    fn leftover_tmps(dir: &Path) -> Vec<std::ffi::OsString> {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name().to_string_lossy().ends_with(".tmp")
                    && !e
                        .path()
                        .symlink_metadata()
                        .map(|m| m.is_symlink())
                        .unwrap_or(false)
            })
            .map(|e| e.file_name())
            .collect()
    }

    #[test]
    fn missed_game_at_shutdown_keeps_sleep_gap() {
        let dir = temp_dir("missed-resume");
        let path = dir.join("sessions.jsonl");
        let mut h = History::open(path.clone());
        h.poll(100, 0, Some(("A", None, 90)));
        h.save_if_dirty();
        h.poll(3710, 10, None);
        h.save_if_dirty();
        let mut h = History::open(path.clone());
        h.poll(3711, 11, Some(("A", None, 90)));
        assert_eq!(h.total_between("A", None, 0, 3711), 21);
        h.save_if_dirty();
        let mut h = History::open(path);
        h.poll(3712, 12, Some(("A", None, 90)));
        assert_eq!(h.sessions.len(), 2);
        assert_eq!(h.total_between("A", None, 0, 3712), 22);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rollback_then_sleep_keeps_sleep_gap() {
        let dir = temp_dir("rollback-sleep");
        let path = dir.join("sessions.jsonl");
        let mut h = History::open(path.clone());
        h.poll(10000, 0, Some(("A", None, 9000)));
        h.poll(6400, 10, Some(("A", None, 5390)));
        h.poll(10010, 20, Some(("A", None, 5390)));
        h.save_if_dirty();
        let mut h = History::open(path);
        h.poll(10020, 30, Some(("A", None, 5390)));
        assert_eq!(h.total_between("A", None, 0, 10020), 1020);
        let _ = std::fs::remove_dir_all(dir);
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
                resume_at: None,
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
    fn same_name_steam_apps_start_separate_sessions() {
        let dir = temp_dir("same-name-apps");
        let mut h = History::open(dir.join("sessions.jsonl"));
        h.observe(100, Some(("Shared Name", Some(10), 90)));
        h.observe(200, Some(("Shared Name", Some(20), 150)));

        assert_eq!(h.sessions.len(), 2);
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
        assert_eq!(h.total_between("A", None, 150, 350), 100);
        // Sessions fully outside contribute 0.
        assert_eq!(h.total_between("A", None, 600, 700), 0);
        // Other games are ignored.
        assert_eq!(h.total_between("B", None, 250, 350), 100);
        assert_eq!(h.total_between("A", None, 0, 1000), 300);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn total_between_separates_same_name_steam_apps() {
        let dir = temp_dir("same-name-app-totals");
        let mut h = History::open(dir.join("sessions.jsonl"));
        h.sessions = vec![
            Session {
                game: "Shared Name".to_string(),
                app_id: Some(10),
                start: 100,
                end: 200,
                resume_at: None,
            },
            Session {
                game: "Shared Name".to_string(),
                app_id: Some(20),
                start: 300,
                end: 500,
                resume_at: None,
            },
        ];

        assert_eq!(h.total_between("Shared Name", Some(10), 0, 1000), 100);
        assert_eq!(h.total_between("Shared Name", Some(20), 0, 1000), 200);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extreme_timestamps_do_not_overflow() {
        let dir = temp_dir("extreme-timestamps");
        let mut h = History::open(dir.join("sessions.jsonl"));
        h.sessions = vec![session("A", i64::MIN, 0), session("A", 0, i64::MAX)];
        assert_eq!(h.total_between("A", None, i64::MIN, i64::MAX), i64::MAX);

        h.sessions = vec![session("A", 0, i64::MAX)];
        h.observe(i64::MAX, Some(("A", None, i64::MAX - 100)));
        assert_eq!(h.sessions.len(), 1);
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
        assert!(leftover_tmps(&dir).is_empty(), "no tmp file left behind");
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
    fn open_tolerates_line_with_invalid_utf8() {
        let dir = temp_dir("utf8");
        let path = dir.join("sessions.jsonl");
        // Two valid lines, then a torn line cut inside a multibyte char.
        let mut bytes = Vec::new();
        for s in [session("Alpha", 100, 200), session("Beta", 300, 400)] {
            bytes.extend_from_slice(serde_json::to_string(&s).unwrap().as_bytes());
            bytes.push(b'\n');
        }
        bytes.extend_from_slice(b"{\"game\":\"Caf\xc3");
        bytes.push(b'\n');
        std::fs::write(&path, bytes).unwrap();
        let h = History::open(path);
        assert_eq!(
            h.sessions,
            vec![session("Alpha", 100, 200), session("Beta", 300, 400)]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn observe_clamps_new_session_start_to_previous_end() {
        let dir = temp_dir("clamp");
        let mut h = History::open(dir.join("sessions.jsonl"));
        // Game switches A -> B -> A while both run; starts go backwards.
        h.observe(200, Some(("A", None, 100)));
        h.observe(220, Some(("B", None, 150)));
        h.observe(240, Some(("A", None, 100)));
        assert_eq!(h.sessions.len(), 3);
        assert_eq!(
            (h.sessions[0].start, h.sessions[0].end),
            (100, 200),
            "first A session is untouched"
        );
        assert_eq!(
            (
                h.sessions[1].game.as_str(),
                h.sessions[1].start,
                h.sessions[1].end
            ),
            ("B", 200, 220),
            "B starts no earlier than A ended"
        );
        assert_eq!(
            (
                h.sessions[2].game.as_str(),
                h.sessions[2].start,
                h.sessions[2].end
            ),
            ("A", 220, 240),
            "second A starts no earlier than B ended"
        );
        // No overlaps: 100..200 plus 220..240.
        assert_eq!(h.total_between("A", None, 0, 300), 120);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn observe_clock_step_back_never_overlaps() {
        let dir = temp_dir("clock-step-back");
        let mut h = History::open(dir.join("sessions.jsonl"));
        // The clock steps backwards between polls.
        h.observe(1000, Some(("A", None, 900)));
        h.observe(900, Some(("B", None, 850)));
        h.observe(950, Some(("C", None, 940)));
        assert!(
            h.sessions.iter().all(|s| s.end >= s.start),
            "no inverted session: {:?}",
            h.sessions
        );
        let total = h.total_between("A", None, 0, 2000)
            + h.total_between("B", None, 0, 2000)
            + h.total_between("C", None, 0, 2000);
        assert!(total <= 100, "no double counting, got {total}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_failure_keeps_dirty() {
        let dir = temp_dir("dirty");
        // A regular file where the parent dir should be: create_dir_all fails,
        // the error propagates out of write_sessions, and dirty stays true.
        // Open first (path missing = NotFound, so read_failed stays false and
        // the save really reaches the write path), then put the blocker in.
        let blocker = dir.join("blocker");
        let path = blocker.join("sessions.jsonl");
        let mut h = History::open(path.clone());
        assert!(!h.read_failed);
        std::fs::write(&blocker, b"not a dir").unwrap();
        h.observe(1000, Some(("Deadlock", None, 900)));
        assert!(h.dirty);
        h.save_if_dirty();
        assert!(h.dirty, "a failed save must not clear dirty");
        // Once the blocker is gone the retry writes the session and clears dirty.
        std::fs::remove_file(&blocker).unwrap();
        h.save_if_dirty();
        assert!(!h.dirty);
        assert!(std::fs::read_to_string(&path).unwrap().contains("Deadlock"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unreadable_file_is_never_overwritten() {
        let dir = temp_dir("unreadable");
        // A directory at the path: reading fails with an error other than
        // NotFound, so saving must be skipped instead of replacing it.
        let path = dir.join("sessions.jsonl");
        std::fs::create_dir_all(path.join("keep")).unwrap();
        let mut h = History::open(path.clone());
        assert!(h.read_failed);
        h.observe(1000, Some(("Deadlock", None, 900)));
        h.save_if_dirty();
        assert!(path.join("keep").is_dir(), "original must be untouched");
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

    #[test]
    fn observe_slack_boundary_60_extends_61_starts_new() {
        let dir = temp_dir("slack-boundary");
        // start == last.end + 60 still extends the session.
        let mut h = History::open(dir.join("extend.jsonl"));
        h.observe(1000, Some(("A", None, 900)));
        h.observe(2000, Some(("A", None, 1060)));
        assert_eq!(h.sessions.len(), 1);
        assert_eq!(h.sessions[0].end, 2000);

        // start == last.end + 61 is a new session.
        let mut h2 = History::open(dir.join("new.jsonl"));
        h2.observe(1000, Some(("A", None, 900)));
        h2.observe(2000, Some(("A", None, 1061)));
        assert_eq!(h2.sessions.len(), 2);
        assert_eq!((h2.sessions[1].start, h2.sessions[1].end), (1061, 2000));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn observe_moves_start_earlier_when_an_earlier_process_appears() {
        let dir = temp_dir("start-earlier");
        let mut h = History::open(dir.join("sessions.jsonl"));
        h.observe(1000, Some(("A", None, 900)));
        // A helper process with an earlier start is only seen in a later scan.
        h.observe(1100, Some(("A", None, 850)));
        assert_eq!(h.sessions.len(), 1);
        assert_eq!((h.sessions[0].start, h.sessions[0].end), (850, 1100));
        // A later start again does not move it back.
        h.observe(1200, Some(("A", None, 950)));
        assert_eq!((h.sessions[0].start, h.sessions[0].end), (850, 1200));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn observe_earlier_start_never_overlaps_previous_session() {
        let dir = temp_dir("start-earlier-clamp");
        let mut h = History::open(dir.join("sessions.jsonl"));
        h.observe(200, Some(("A", None, 100)));
        h.observe(300, Some(("B", None, 250)));
        // B's earliest process is seen late, starting before A ended: the start
        // moves earlier but is clamped to A's end, so sessions never overlap.
        h.observe(400, Some(("B", None, 150)));
        assert_eq!(h.sessions.len(), 2);
        assert_eq!(
            (h.sessions[1].start, h.sessions[1].end),
            (200, 400),
            "B starts no earlier than A ended"
        );
        assert_eq!(h.total_between("A", None, 0, 1000), 100);
        assert_eq!(h.total_between("B", None, 0, 1000), 200);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn observe_backwards_clock_step_does_not_move_start_earlier() {
        let dir = temp_dir("clock-step-start");
        let mut h = History::open(dir.join("sessions.jsonl"));
        h.observe(10000, Some(("A", None, 9900)));
        // The clock steps back one hour; uptime is unchanged, so the same
        // process now reports start = now - uptime one hour earlier. That is a
        // clock correction, not an earlier process: the session must not grow.
        h.observe(6430, Some(("A", None, 6300)));
        assert_eq!(h.sessions.len(), 1);
        assert_eq!(
            (h.sessions[0].start, h.sessions[0].end),
            (9900, 10000),
            "a wall-clock correction must not move the start earlier"
        );
        assert_eq!(h.total_between("A", None, 0, 20000), 100);
        // Later polls can still be below the recorded end after a rollback;
        // the guard holds for all of them, not just the first poll.
        h.observe(7000, Some(("A", None, 6800)));
        assert_eq!(
            (h.sessions[0].start, h.sessions[0].end),
            (9900, 10000),
            "the guard persists while now < recorded end"
        );
        // Once the clock is past the recorded end again, a genuinely earlier
        // process start is still picked up.
        h.observe(10100, Some(("A", None, 9800)));
        assert_eq!((h.sessions[0].start, h.sessions[0].end), (9800, 10100));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn observe_adjusted_start_is_capped_at_end_for_legacy_overlap() {
        let dir = temp_dir("legacy-overlap");
        let mut h = History::open(dir.join("sessions.jsonl"));
        // A file written before the 2026-12-05 clamp can already overlap:
        // A=[100,300], B=[200,250]. Observing B again must not store an
        // inverted session.
        h.sessions = vec![session("A", 100, 300), session("B", 200, 250)];
        h.observe(260, Some(("B", None, 200)));
        assert_eq!(h.sessions.len(), 2);
        assert!(
            h.sessions[1].start <= h.sessions[1].end,
            "never inverted: {:?}",
            h.sessions[1]
        );
        assert_eq!((h.sessions[1].start, h.sessions[1].end), (260, 260));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn save_writes_through_symlink_and_keeps_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("symlink-save");
        let target = dir.join("dotfiles").join("sessions.jsonl");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, "").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
        let link = dir.join("sessions.jsonl");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let mut h = History::open(link.clone());
        h.observe(1000, Some(("Deadlock", Some(1422450), 900)));
        h.save_if_dirty();
        assert!(
            std::fs::symlink_metadata(&link).unwrap().is_symlink(),
            "the rename must replace the target, not the link"
        );
        let text = std::fs::read_to_string(&target).unwrap();
        assert!(text.contains("Deadlock"));
        assert_eq!(
            std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o600,
            "the history keeps its mode across a save"
        );
        // No tmp file left behind next to the link or the target.
        assert!(leftover_tmps(&dir).is_empty());
        assert!(leftover_tmps(target.parent().unwrap()).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn save_writes_through_dangling_symlink() {
        let dir = temp_dir("dangling-save");
        let target = dir.join("dotfiles").join("sessions.jsonl");
        let link = dir.join("sessions.jsonl");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let mut h = History::open(link.clone());
        h.observe(1000, Some(("Deadlock", Some(1422450), 900)));
        h.save_if_dirty();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert!(
            std::fs::read_to_string(&target)
                .unwrap()
                .contains("Deadlock")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn save_follows_a_dangling_link_chain_to_the_final_target() {
        let dir = temp_dir("chain-save");
        // sessions.jsonl -> bridge.jsonl -> dotfiles/sessions.jsonl (missing).
        let final_target = dir.join("dotfiles").join("sessions.jsonl");
        let bridge = dir.join("bridge.jsonl");
        let link = dir.join("sessions.jsonl");
        std::os::unix::fs::symlink(&final_target, &bridge).unwrap();
        std::os::unix::fs::symlink(&bridge, &link).unwrap();
        let mut h = History::open(link.clone());
        h.observe(1000, Some(("Deadlock", Some(1422450), 900)));
        h.save_if_dirty();
        // Both links survive; the rename landed on the final target only.
        assert!(
            std::fs::symlink_metadata(&link).unwrap().is_symlink(),
            "the first link must stay a link"
        );
        assert!(
            std::fs::symlink_metadata(&bridge).unwrap().is_symlink(),
            "the middle link must stay a link"
        );
        assert!(
            std::fs::read_to_string(&final_target)
                .unwrap()
                .contains("Deadlock")
        );
        assert!(leftover_tmps(&dir).is_empty());
        assert!(leftover_tmps(final_target.parent().unwrap()).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn save_does_not_truncate_through_a_tmp_named_symlink_in_the_chain() {
        let dir = temp_dir("tmp-named-link");
        // sessions.jsonl -> target.tmp -> target: with the old fixed
        // "<name>.tmp" tmp name, File::create would follow the intermediate
        // link and truncate the real target. The pid-suffixed exclusive
        // create must leave the whole chain intact.
        let target = dir.join("target");
        std::fs::write(&target, "old history\n").unwrap();
        std::os::unix::fs::symlink("target", dir.join("target.tmp")).unwrap();
        let link = dir.join("sessions.jsonl");
        std::os::unix::fs::symlink("target.tmp", &link).unwrap();
        let mut h = History::open(link.clone());
        h.observe(1000, Some(("Deadlock", Some(1422450), 900)));
        h.save_if_dirty();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert!(
            std::fs::symlink_metadata(dir.join("target.tmp"))
                .unwrap()
                .is_symlink(),
            "the intermediate link must stay a link"
        );
        let text = std::fs::read_to_string(&target).unwrap();
        assert!(text.contains("Deadlock"));
        assert!(
            !text.contains("old history"),
            "the target is replaced by the rename, not truncated in place"
        );
        assert!(leftover_tmps(&dir).is_empty(), "no tmp file left behind");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn save_tries_another_tmp_name_on_collision_and_keeps_the_link() {
        let dir = temp_dir("tmp-collision");
        // sessions.jsonl -> target.<pid>.0.tmp -> target: the first candidate
        // tmp name is occupied by an intermediate symlink. The save must try
        // the next name and must not remove the occupied pathname.
        let target = dir.join("target");
        std::fs::write(&target, "").unwrap();
        let occupied = dir.join(format!("target.{}.0.tmp", std::process::id()));
        std::os::unix::fs::symlink("target", &occupied).unwrap();
        let link = dir.join("sessions.jsonl");
        std::os::unix::fs::symlink(&occupied, &link).unwrap();
        let mut h = History::open(link.clone());
        h.observe(1000, Some(("Deadlock", Some(1422450), 900)));
        h.save_if_dirty();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert!(
            std::fs::symlink_metadata(&occupied).unwrap().is_symlink(),
            "the occupied tmp pathname must not be removed"
        );
        assert!(
            std::fs::read_to_string(&target)
                .unwrap()
                .contains("Deadlock")
        );
        assert!(leftover_tmps(&dir).is_empty(), "no tmp file left behind");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn resolve_links_gives_up_on_a_symlink_cycle() {
        let dir = temp_dir("cycle");
        let link = dir.join("loop.jsonl");
        std::os::unix::fs::symlink(&link, &link).unwrap();
        assert!(resolve_links(&link).is_none());
        // A plain file resolves to itself.
        let plain = dir.join("plain.jsonl");
        std::fs::write(&plain, b"").unwrap();
        assert_eq!(resolve_links(&plain).as_deref(), Some(plain.as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn resolve_links_resolves_40_links_and_gives_up_on_41() {
        let dir = temp_dir("depth");
        // l0 -> l1 -> ... -> l39 -> target: 40 links, the kernel's own limit
        // (ELOOP only on the 41st), so it must still resolve.
        let target = dir.join("target");
        std::fs::write(&target, b"").unwrap();
        let mut prev = target.clone();
        for i in (0..40).rev() {
            let link = dir.join(format!("l{i}"));
            std::os::unix::fs::symlink(prev.file_name().unwrap(), &link).unwrap();
            prev = link;
        }
        assert_eq!(
            resolve_links(&prev).as_deref(),
            Some(target.as_path()),
            "a 40-link chain is within the kernel's limit and must resolve"
        );
        // One more link on top: 41 links, past the kernel's limit.
        let extra = dir.join("extra");
        std::os::unix::fs::symlink("l0", &extra).unwrap();
        assert!(
            resolve_links(&extra).is_none(),
            "a 41-link chain must give up, not replace an intermediate link"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_if_dirty_without_changes_writes_nothing() {
        let dir = temp_dir("save-clean");
        let path = dir.join("sessions.jsonl");
        let mut h = History::open(path.clone());
        // observe(None) on a missing path: not dirty, no file created.
        h.observe(1000, None);
        h.save_if_dirty();
        assert!(!path.exists());

        // An observe that does not move `end` leaves dirty false after a save.
        h.observe(1000, Some(("A", None, 900)));
        assert!(h.dirty);
        h.save_if_dirty();
        assert!(!h.dirty);
        h.observe(500, Some(("A", None, 900))); // now <= end: end unchanged
        assert!(!h.dirty);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn same_game_requires_matching_app_id_presence() {
        let dir = temp_dir("same-game-appid");
        let mut h = History::open(dir.join("sessions.jsonl"));
        h.sessions = vec![
            Session {
                game: "A".to_string(),
                app_id: Some(10),
                start: 100,
                end: 200,
                resume_at: None,
            },
            Session {
                game: "B".to_string(),
                app_id: None,
                start: 300,
                end: 500,
                resume_at: None,
            },
        ];
        // Session has Some(app_id), query None with the same name: not the same game.
        assert_eq!(h.total_between("A", None, 0, 1000), 0);
        // Session has None, query Some (app id no session has) with the same
        // name: not the same game.
        assert_eq!(h.total_between("B", Some(999), 0, 1000), 0);
        // Matching presence still counts.
        assert_eq!(h.total_between("A", Some(10), 0, 1000), 100);
        assert_eq!(h.total_between("B", None, 0, 1000), 200);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn same_identity_matches_app_id_or_name() {
        assert!(same_identity("A", Some(10), "A", Some(10)));
        assert!(same_identity("A", Some(10), "Renamed", Some(10)));
        assert!(!same_identity("A", Some(10), "A", Some(20)));
        assert!(same_identity("A", None, "A", None));
        assert!(!same_identity("A", None, "B", None));
        assert!(!same_identity("A", Some(10), "A", None));
        assert!(!same_identity("A", None, "A", Some(10)));
    }

    #[test]
    fn per_game_totals_groups_sorts_and_clips() {
        let dir = temp_dir("per-game");
        let mut h = History::open(dir.join("sessions.jsonl"));
        // Wednesday 2026-12-02 15:30 UTC; today starts 00:00 UTC, week Monday 2026-11-30.
        let tz = glib::TimeZone::utc();
        let now_local = glib::DateTime::new(&tz, 2026, 12, 2, 15, 30, 0.0).unwrap();
        let now = now_local.to_unix();
        let today = today_start(&now_local);
        let week = week_start(&now_local);
        assert!(week < today, "week starts before today");
        h.sessions = vec![
            // A: this morning (today + week + total) and earlier this week
            // (week + total only, before today).
            session("A", today + 100, today + 400), // 300 s today
            session("A", week + 100, week + 1100),  // 1000 s, before today
            // B: this afternoon, larger total.
            Session {
                game: "B".to_string(),
                app_id: Some(7),
                start: today + 1000,
                end: today + 5000,
                resume_at: None,
            },
            // Same name as B, different app id: a separate game.
            Session {
                game: "B".to_string(),
                app_id: Some(8),
                start: today + 6000,
                end: today + 6100,
                resume_at: None,
            },
        ];
        let totals = h.per_game_totals(&now_local, now);
        assert_eq!(totals.len(), 3);
        // Sorted by total descending: B/7 (4000) first, then A (1300), then B/8 (100).
        assert_eq!(totals[0].name, "B");
        assert_eq!(totals[0].app_id, Some(7));
        assert_eq!(
            (totals[0].today, totals[0].week, totals[0].total),
            (4000, 4000, 4000)
        );
        assert_eq!(totals[1].name, "A");
        assert_eq!(
            (totals[1].today, totals[1].week, totals[1].total),
            (300, 1300, 1300)
        );
        assert_eq!(totals[2].app_id, Some(8));
        assert_eq!(
            (totals[2].today, totals[2].week, totals[2].total),
            (100, 100, 100)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn per_game_totals_empty_history() {
        let dir = temp_dir("per-game-empty");
        let h = History::open(dir.join("sessions.jsonl"));
        let tz = glib::TimeZone::utc();
        let now_local = glib::DateTime::new(&tz, 2026, 12, 2, 15, 30, 0.0).unwrap();
        assert!(
            h.per_game_totals(&now_local, now_local.to_unix())
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn per_game_totals_clips_future_sessions_at_now() {
        let dir = temp_dir("per-game-future");
        let mut h = History::open(dir.join("sessions.jsonl"));
        let tz = glib::TimeZone::utc();
        let now_local = glib::DateTime::new(&tz, 2026, 12, 2, 15, 30, 0.0).unwrap();
        let now = now_local.to_unix();
        // A legacy/rolled-back file can hold a session reaching past now.
        h.sessions = vec![session("A", now - 100, now + 500)];
        let totals = h.per_game_totals(&now_local, now);
        assert_eq!(totals[0].total, 100, "total is clipped at now");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn per_game_totals_saturates_on_extreme_sessions() {
        let dir = temp_dir("per-game-extreme");
        let mut h = History::open(dir.join("sessions.jsonl"));
        let tz = glib::TimeZone::utc();
        let now_local = glib::DateTime::new(&tz, 2026, 12, 2, 15, 30, 0.0).unwrap();
        let now = now_local.to_unix();
        let today = today_start(&now_local);
        // [i64::MIN, 0] clips to i64::MAX; adding the next session's 60 s must
        // saturate, not panic (debug) or wrap negative (release).
        h.sessions = vec![session("A", i64::MIN, 0), session("A", today, today + 60)];
        let totals = h.per_game_totals(&now_local, now);
        assert_eq!(totals.len(), 1);
        assert_eq!(totals[0].total, i64::MAX);
        assert_eq!(totals[0].today, 60, "the in-today session still counts");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn today_and_week_start_in_fixed_offset_zone() {
        // +01:00 fixed offset: 2026-12-02 00:30 +01:00 == 2026-12-01 23:30 UTC.
        let tz = glib::TimeZone::from_offset(3600);
        let now = glib::DateTime::new(&tz, 2026, 12, 2, 0, 30, 0.0).unwrap();
        assert_eq!(now.to_unix(), 1796167800); // 2026-12-01 23:30 UTC
        // That zone's midnight of Dec 2 is 2026-12-01 23:00 UTC (1796166000),
        // not UTC's midnight of Dec 1 (1796083200).
        assert_eq!(today_start(&now), 1796166000);
        assert_ne!(today_start(&now), 1796083200);
        // Wednesday 2026-12-02: the week started Monday 2026-11-30, midnight +01:00
        // == 2026-11-29 23:00 UTC.
        assert_eq!(now.day_of_week(), 3);
        assert_eq!(week_start(&now), 1795993200);
    }

    #[test]
    fn recent_sessions_newest_first_with_limit() {
        let dir = temp_dir("recent-order");
        let mut h = History::open(dir.join("sessions.jsonl"));
        let now = 1_000_000;
        h.sessions = vec![
            session("A", 100, 200),
            Session {
                game: "B".to_string(),
                app_id: Some(7),
                start: 300,
                end: 900,
                resume_at: None,
            },
            session("C", 400, 500),
        ];
        let recent = h.recent_sessions(now, 2);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].name, "B", "largest end first");
        assert_eq!(recent[0].app_id, Some(7));
        assert_eq!((recent[0].start, recent[0].end), (300, 900));
        assert_eq!(recent[1].name, "C");
        // limit 0 and empty history give nothing.
        assert!(h.recent_sessions(now, 0).is_empty());
        let empty = History::open(dir.join("missing.jsonl"));
        assert!(empty.recent_sessions(now, 5).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recent_sessions_clips_end_at_now_and_skips_future_starts() {
        let dir = temp_dir("recent-clip");
        let mut h = History::open(dir.join("sessions.jsonl"));
        let now = 1_000_000;
        h.sessions = vec![
            // Still running: end reaches past now, clipped to now.
            session("A", now - 100, now + 500),
            // Legacy/rolled-back file: starts in the future, skipped.
            session("B", now + 10, now + 20),
        ];
        let recent = h.recent_sessions(now, 10);
        assert_eq!(recent.len(), 1, "future-start session is skipped");
        assert_eq!(recent[0].name, "A");
        assert_eq!(recent[0].end, now, "end is clipped at now");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recent_sessions_skips_future_starts_before_the_limit() {
        let dir = temp_dir("recent-future-limit");
        let mut h = History::open(dir.join("sessions.jsonl"));
        let now = 1_000_000;
        // Five future-start sessions (clock was ahead) plus two valid ones:
        // the future ones must not use up the limit.
        let mut sessions: Vec<Session> = (0..5)
            .map(|i| session("Future", now + 100 + i, now + 200 + i))
            .collect();
        sessions.push(session("A", 100, 200));
        sessions.push(session("B", 300, 400));
        h.sessions = sessions;
        let recent = h.recent_sessions(now, 5);
        assert_eq!(recent.len(), 2, "future sessions are filtered before take");
        assert_eq!(recent[0].name, "B");
        assert_eq!(recent[1].name, "A");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_when_labels_today_yesterday_and_older() {
        // Anchor "now" in the local timezone (like the app does), so the
        // expectations hold in any runner timezone; mid-December has no DST
        // transitions, so adding hours to a local midnight stays same-day.
        let now = glib::DateTime::new(&glib::TimeZone::utc(), 2026, 12, 16, 18, 0, 0.0)
            .unwrap()
            .to_unix();
        let now_local = glib::DateTime::from_unix_local(now).unwrap();
        let today = today_start(&now_local);
        let yesterday = today_start(&now_local.add_days(-1).unwrap());
        assert_eq!(
            session_when(today + 9 * 3600 + 5 * 60, &now_local),
            "Today 09:05"
        );
        assert_eq!(
            session_when(yesterday + 21 * 3600 + 5 * 60, &now_local),
            "Yesterday 21:05"
        );
        // 2026-12-08 was a Tuesday, same year: no year in the label.
        let older = glib::DateTime::from_local(2026, 12, 8, 21, 5, 0.0)
            .unwrap()
            .to_unix();
        assert_eq!(session_when(older, &now_local), "Tue 08 Dec 21:05");
        // 2025-12-08 was a Monday, another year: the year is shown.
        let last_year = glib::DateTime::from_local(2025, 12, 8, 21, 5, 0.0)
            .unwrap()
            .to_unix();
        assert_eq!(session_when(last_year, &now_local), "Mon 08 Dec 2025 21:05");
        // A session exactly at today's midnight is "Today", not "Yesterday".
        assert_eq!(session_when(today, &now_local), "Today 00:00");
    }
}
