//! The timers panel's data: a stopwatch, plus one countdown per saved preset
//! (`$XDG_DATA_HOME/glasspane/timers.json`). Nothing in here ticks. A running
//! timer is only the moment it was started on the boot clock, so its time is
//! right whenever somebody looks, however long the panel was hidden or the PC
//! slept.

use std::path::PathBuf;

use gtk4::glib;
use serde::{Deserialize, Serialize};

use crate::notes::Notes;

/// Longest countdown the panel can add (99:59:59).
const MAX_SECS: u32 = 99 * 3600 + 59 * 60 + 59;
/// Longest name of a preset, in characters.
const MAX_NAME: usize = 40;

/// The presets shown until the user adds or removes one.
const DEFAULTS: [(&str, u32); 3] = [("1 min", 60), ("5 min", 5 * 60), ("15 min", 15 * 60)];

/// Milliseconds since boot. This clock counts on while the PC sleeps (the
/// monotonic clock that glib timeouts use stands still) and does not jump when
/// the wall clock is set. `None` only when /proc cannot be read.
pub fn now_ms() -> Option<i64> {
    parse_uptime_ms(&std::fs::read_to_string("/proc/uptime").ok()?)
}

/// First field of /proc/uptime ("8634.34 114872.00") in milliseconds.
fn parse_uptime_ms(text: &str) -> Option<i64> {
    let secs: f64 = text.split_whitespace().next()?.parse().ok()?;
    Some((secs * 1000.0).round() as i64)
}

/// One saved countdown, as stored in timers.json.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Preset {
    name: String,
    secs: u32,
}

/// A name without control characters: glib panics on a NUL in debug builds.
pub fn clean(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).collect()
}

/// What the page asks for when a button is pressed, as JSON
/// (`{"op":"start","id":2}`).
#[derive(Debug, PartialEq, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Action {
    Start { id: u32 },
    Pause { id: u32 },
    Reset { id: u32 },
    Remove { id: u32 },
    Add { name: String, secs: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Idle,
    Running,
    Paused,
    /// A countdown that reached zero and was not looked at yet.
    Ended,
}

/// One timer as the page shows it.
#[derive(Debug, PartialEq, Serialize)]
pub struct Row {
    pub id: u32,
    pub name: String,
    /// true: counts down; false: the stopwatch.
    pub down: bool,
    pub state: State,
    /// The time to show while it stands still, in ms.
    pub ms: i64,
    /// While it runs: the boot time (ms) at which it reads zero. The page
    /// counts from here on its own, so a running row does not change.
    pub zero: Option<i64>,
}

struct Timer {
    /// Never reused during a run, so a click cannot land on another timer.
    id: u32,
    name: String,
    /// Where a countdown starts, in ms; `None` for the stopwatch.
    limit: Option<i64>,
    /// Time counted before the last start, in ms.
    counted: i64,
    /// Boot time of the last start; `None` while it stands still.
    since: Option<i64>,
}

impl Timer {
    fn state(&self) -> State {
        match self.since {
            Some(_) => State::Running,
            None if self.counted == 0 => State::Idle,
            None if self.limit.is_some_and(|limit| self.counted >= limit) => State::Ended,
            None => State::Paused,
        }
    }

    /// Boot time at which a running countdown is over.
    fn end(&self) -> Option<i64> {
        Some(self.since? + self.limit? - self.counted)
    }

    fn row(&self) -> Row {
        Row {
            id: self.id,
            name: self.name.clone(),
            down: self.limit.is_some(),
            state: self.state(),
            ms: self
                .limit
                .map_or(self.counted, |limit| (limit - self.counted).max(0)),
            zero: self
                .since
                .map(|since| since + self.limit.unwrap_or(0) - self.counted),
        }
    }
}

pub struct Timers {
    /// The stopwatch, then the presets in the order they were added.
    timers: Vec<Timer>,
    next_id: u32,
    /// timers.json. The notes store already saves with care: atomic write,
    /// size cap, a .bak of outside edits, and it never replaces a file it
    /// could not read.
    file: Notes,
    /// timers.json is not a preset list (a typo, say): shown as "not saving"
    /// and left alone for this run.
    garbled: bool,
}

impl Timers {
    /// Timers with the presets of `$XDG_DATA_HOME/glasspane/timers.json`.
    pub fn open_default() -> Timers {
        Timers::open(glib::user_data_dir().join("glasspane").join("timers.json"))
    }

    pub fn open(path: PathBuf) -> Timers {
        let file = Notes::open(path.clone());
        // No file yet: the defaults. They are written once the user changes them.
        let parsed = (!file.text().trim().is_empty())
            .then(|| serde_json::from_str::<Vec<Preset>>(file.text()));
        let garbled = matches!(parsed, Some(Err(_)));
        let presets = match parsed {
            Some(Ok(presets)) => presets,
            other => {
                if let Some(Err(e)) = other {
                    eprintln!(
                        "glasspane: {} is not a list of timer presets ({e}); not saving it this run",
                        path.display()
                    );
                }
                DEFAULTS
                    .map(|(name, secs)| Preset {
                        name: name.to_string(),
                        secs,
                    })
                    .into()
            }
        };
        let mut timers = Timers {
            timers: Vec::new(),
            next_id: 0,
            file,
            garbled,
        };
        timers.push("Stopwatch".to_string(), None);
        for preset in presets {
            timers.push(clean(&preset.name), Some(preset.secs));
        }
        timers
    }

    fn push(&mut self, name: String, secs: Option<u32>) {
        self.timers.push(Timer {
            id: self.next_id,
            name,
            limit: secs.map(|secs| i64::from(secs) * 1000),
            counted: 0,
            since: None,
        });
        self.next_id += 1;
    }

    /// Carries out a button press from the page at boot time `now`. An unknown
    /// id (the timer is gone) does nothing.
    pub fn act(&mut self, action: Action, now: i64) {
        match action {
            Action::Start { id } => {
                if let Some(t) = self.find(id)
                    && t.since.is_none()
                {
                    if t.state() == State::Ended {
                        t.counted = 0;
                    }
                    t.since = Some(now);
                }
            }
            Action::Pause { id } => {
                // A countdown that is already over is not paused: `ring`
                // reports it.
                if let Some(t) = self.find(id)
                    && let Some(since) = t.since
                    && t.end().is_none_or(|end| end > now)
                {
                    t.counted += now - since;
                    t.since = None;
                }
            }
            Action::Reset { id } => {
                if let Some(t) = self.find(id) {
                    t.counted = 0;
                    t.since = None;
                }
            }
            Action::Remove { id } => {
                self.timers.retain(|t| t.id != id || t.limit.is_none());
                self.save_presets();
            }
            Action::Add { name, secs } => {
                let name: String = clean(&name).chars().take(MAX_NAME).collect();
                let name = name.trim();
                if name.is_empty() || !(1..=MAX_SECS).contains(&secs) {
                    return;
                }
                self.push(name.to_string(), Some(secs));
                self.save_presets();
            }
        }
    }

    fn find(&mut self, id: u32) -> Option<&mut Timer> {
        self.timers.iter_mut().find(|t| t.id == id)
    }

    /// Ends every countdown that is over at boot time `now` and returns its
    /// name and how long ago it ended in ms, for the on-screen cue (the PC may
    /// have slept past the end). Each end is reported once.
    pub fn ring(&mut self, now: i64) -> Vec<(String, i64)> {
        let mut ended = Vec::new();
        for t in &mut self.timers {
            if let (Some(limit), Some(end)) = (t.limit, t.end())
                && end <= now
            {
                t.counted = limit;
                t.since = None;
                ended.push((t.name.clone(), now - end));
            }
        }
        ended
    }

    /// Boot time of the next countdown end; `None` while no countdown runs.
    pub fn next_end(&self) -> Option<i64> {
        self.timers.iter().filter_map(Timer::end).min()
    }

    /// Puts ended countdowns back to their full time, once the user saw them.
    pub fn clear_ended(&mut self) {
        for t in &mut self.timers {
            if t.state() == State::Ended {
                t.counted = 0;
            }
        }
    }

    pub fn rows(&self) -> Vec<Row> {
        self.timers.iter().map(Timer::row).collect()
    }

    /// How many timers are running, paused or just ended.
    pub fn in_use(&self) -> usize {
        self.timers
            .iter()
            .filter(|t| t.state() != State::Idle)
            .count()
    }

    /// Whether added and removed presets reach the file; the page shows "not
    /// saving" when they do not.
    pub fn save_ok(&self) -> bool {
        !self.garbled && self.file.save_ok()
    }

    /// Retries a preset save that failed earlier.
    pub fn save_if_dirty(&mut self) {
        self.file.save_if_dirty();
    }

    fn save_presets(&mut self) {
        if self.garbled {
            return;
        }
        let presets: Vec<Preset> = self
            .timers
            .iter()
            .filter_map(|t| {
                Some(Preset {
                    name: t.name.clone(),
                    secs: u32::try_from(t.limit? / 1000).ok()?,
                })
            })
            .collect();
        self.file
            .set_text(serde_json::to_string_pretty(&presets).expect("presets serialize"));
        self.file.save_if_dirty();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;
    const HOUR: i64 = 60 * MIN;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("glasspane-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Timers without a file: the stopwatch is id 0, "5 min" is id 2.
    fn timers(name: &str) -> (Timers, PathBuf) {
        let dir = temp_dir(name);
        (Timers::open(dir.join("timers.json")), dir)
    }

    /// What a row reads at boot time `now`, the way the page works it out.
    fn reads(timers: &Timers, id: u32, now: i64) -> i64 {
        let row = timers.rows().into_iter().find(|r| r.id == id).unwrap();
        match row.zero {
            Some(zero) if row.down => (zero - now).max(0),
            Some(zero) => now - zero,
            None => row.ms,
        }
    }

    fn state(timers: &Timers, id: u32) -> State {
        timers.rows().iter().find(|r| r.id == id).unwrap().state
    }

    #[test]
    fn uptime_is_read_in_milliseconds() {
        assert_eq!(parse_uptime_ms("8634.34 114872.00\n"), Some(8_634_340));
        assert_eq!(parse_uptime_ms("0.07 0.00"), Some(70));
        assert_eq!(parse_uptime_ms(""), None);
        assert_eq!(parse_uptime_ms("soon"), None);
        assert!(now_ms().is_some_and(|ms| ms > 0));
    }

    #[test]
    fn countdown_pauses_resumes_and_resets() {
        let (mut t, dir) = timers("timers-pause");
        assert_eq!(state(&t, 2), State::Idle);
        assert_eq!(reads(&t, 2, 1000), 5 * MIN);
        t.act(Action::Start { id: 2 }, 1000);
        assert_eq!(state(&t, 2), State::Running);
        assert_eq!(reads(&t, 2, 1000 + 2 * MIN), 3 * MIN);
        t.act(Action::Pause { id: 2 }, 1000 + 2 * MIN);
        assert_eq!(state(&t, 2), State::Paused);
        // Standing still: an hour later it reads the same.
        assert_eq!(reads(&t, 2, HOUR), 3 * MIN);
        assert_eq!(t.next_end(), None, "a paused countdown never ends");
        t.act(Action::Start { id: 2 }, HOUR);
        assert_eq!(reads(&t, 2, HOUR + MIN), 2 * MIN);
        assert_eq!(t.next_end(), Some(HOUR + 3 * MIN));
        t.act(Action::Reset { id: 2 }, HOUR + MIN);
        assert_eq!(state(&t, 2), State::Idle);
        assert_eq!(reads(&t, 2, 9 * HOUR), 5 * MIN);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stopwatch_counts_up_and_never_rings() {
        let (mut t, dir) = timers("timers-stopwatch");
        t.act(Action::Start { id: 0 }, 500);
        assert_eq!(reads(&t, 0, 500 + 90 * MIN), 90 * MIN);
        assert_eq!(t.next_end(), None);
        assert!(t.ring(i64::MAX / 2).is_empty());
        t.act(Action::Pause { id: 0 }, 500 + 2 * HOUR);
        t.act(Action::Start { id: 0 }, 9 * HOUR);
        assert_eq!(reads(&t, 0, 9 * HOUR + MIN), 2 * HOUR + MIN);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_start_while_running_and_a_pause_while_paused_change_nothing() {
        let (mut t, dir) = timers("timers-double");
        t.act(Action::Start { id: 2 }, 0);
        t.act(Action::Start { id: 2 }, MIN);
        assert_eq!(reads(&t, 2, 2 * MIN), 3 * MIN);
        t.act(Action::Pause { id: 2 }, 2 * MIN);
        t.act(Action::Pause { id: 2 }, 4 * MIN);
        assert_eq!(reads(&t, 2, 4 * MIN), 3 * MIN);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_countdown_rings_once_and_can_start_again() {
        let (mut t, dir) = timers("timers-ring");
        t.act(Action::Start { id: 1 }, 0);
        t.act(Action::Start { id: 2 }, 0);
        assert_eq!(t.next_end(), Some(MIN), "the nearest end comes first");
        assert!(t.ring(MIN - 1).is_empty());
        assert_eq!(t.ring(MIN), [("1 min".to_string(), 0)]);
        assert!(t.ring(MIN).is_empty(), "each end is reported once");
        assert_eq!(state(&t, 1), State::Ended);
        assert_eq!(reads(&t, 1, 2 * MIN), 0, "it stays at zero until seen");
        assert_eq!(t.next_end(), Some(5 * MIN));
        // Start on an ended countdown runs the full time again.
        t.act(Action::Start { id: 1 }, 2 * MIN);
        assert_eq!(reads(&t, 1, 2 * MIN), MIN);
        // Closing the panel clears what ended, and only that.
        assert_eq!(t.ring(3 * MIN).len(), 1);
        t.clear_ended();
        assert_eq!(state(&t, 1), State::Idle);
        assert_eq!(state(&t, 2), State::Running);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sleeping_past_the_end_rings_on_waking_and_says_how_late() {
        let (mut t, dir) = timers("timers-sleep");
        t.act(Action::Start { id: 0 }, 0);
        t.act(Action::Start { id: 1 }, 0);
        t.act(Action::Start { id: 2 }, 0);
        // The PC sleeps: the boot clock moves on by 2 h 14 m at once.
        let woke = 2 * HOUR + 14 * MIN;
        assert_eq!(
            t.ring(woke),
            [
                ("1 min".to_string(), 2 * HOUR + 13 * MIN),
                ("5 min".to_string(), 2 * HOUR + 9 * MIN)
            ]
        );
        assert_eq!(reads(&t, 0, woke), woke, "the stopwatch counts the sleep");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pause_that_comes_too_late_does_not_swallow_the_ring() {
        let (mut t, dir) = timers("timers-late-pause");
        t.act(Action::Start { id: 1 }, 0);
        t.act(Action::Pause { id: 1 }, MIN);
        assert_eq!(t.ring(MIN).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn page_messages_parse_and_nonsense_does_not() {
        let parse = |text: &str| serde_json::from_str::<Action>(text).ok();
        assert_eq!(
            parse(r#"{"op":"start","id":2}"#),
            Some(Action::Start { id: 2 })
        );
        assert_eq!(
            parse(r#"{"op":"add","name":"Roshan","secs":480}"#),
            Some(Action::Add {
                name: "Roshan".to_string(),
                secs: 480
            })
        );
        for bad in [
            "",
            "start",
            r#"{"op":"start"}"#,
            r#"{"op":"start","id":-1}"#,
            r#"{"op":"explode","id":1}"#,
            r#"{"op":"add","name":"x","secs":null}"#,
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn presets_are_saved_and_come_back() {
        let (mut t, dir) = timers("timers-save");
        let path = dir.join("timers.json");
        assert!(!path.exists(), "looking at the defaults writes nothing");
        t.act(
            Action::Add {
                name: "  Roshan \"rosh\" ".to_string(),
                secs: 480,
            },
            0,
        );
        t.act(Action::Remove { id: 1 }, 0);
        // The stopwatch is not a preset: it cannot be removed.
        t.act(Action::Remove { id: 0 }, 0);
        assert!(t.save_ok());
        let names = |t: &Timers| -> Vec<(String, i64)> {
            t.rows().into_iter().map(|r| (r.name, r.ms)).collect()
        };
        let expected = [
            ("Stopwatch".to_string(), 0),
            ("5 min".to_string(), 5 * MIN),
            ("15 min".to_string(), 15 * MIN),
            ("Roshan \"rosh\"".to_string(), 8 * MIN),
        ];
        assert_eq!(names(&t), expected);
        assert_eq!(names(&Timers::open(path.clone())), expected);
        // Removing every preset sticks: the defaults do not come back.
        for id in [2, 3, 4] {
            t.act(Action::Remove { id }, 0);
        }
        assert_eq!(names(&Timers::open(path)).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn removing_a_preset_keeps_the_others_running() {
        let (mut t, dir) = timers("timers-remove");
        t.act(Action::Start { id: 2 }, 0);
        t.act(Action::Remove { id: 1 }, 0);
        t.act(
            Action::Add {
                name: "New".to_string(),
                secs: 10,
            },
            0,
        );
        assert_eq!(reads(&t, 2, MIN), 4 * MIN);
        // A late click on the removed timer hits nothing: ids are not reused.
        t.act(Action::Start { id: 1 }, MIN);
        assert_eq!(t.next_end(), Some(5 * MIN));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unusable_presets_are_not_added() {
        let (mut t, dir) = timers("timers-bad-add");
        for (name, secs) in [(" \0\n", 60), ("zero", 0), ("huge", MAX_SECS + 1)] {
            t.act(
                Action::Add {
                    name: name.to_string(),
                    secs,
                },
                0,
            );
        }
        assert_eq!(t.rows().len(), 1 + DEFAULTS.len());
        assert!(!dir.join("timers.json").exists());
        // The page limits the name too, but this side decides.
        t.act(
            Action::Add {
                name: format!("a\0b{}", "x".repeat(100)),
                secs: 60,
            },
            0,
        );
        let rows = t.rows();
        let name = &rows.last().unwrap().name;
        assert!(name.starts_with("abx") && name.len() == MAX_NAME, "{name}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_in_the_file_cannot_break_the_cue() {
        let dir = temp_dir("timers-names");
        let path = dir.join("timers.json");
        let long = "x".repeat(100);
        let text = format!(r#"[{{"name":"a\u0000\nb","secs":1}},{{"name":"{long}","secs":2}}]"#);
        std::fs::write(&path, text).unwrap();
        let names: Vec<String> = Timers::open(path)
            .rows()
            .into_iter()
            .map(|r| r.name)
            .collect();
        // A long name typed into the file stays: a save must not shorten it.
        assert_eq!(names, ["Stopwatch", "ab", &long]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_garbled_file_is_never_overwritten() {
        let dir = temp_dir("timers-garbled");
        let path = dir.join("timers.json");
        let typo = "[{\"name\": \"Roshan\", \"secs\": 480},]";
        std::fs::write(&path, typo).unwrap();
        let mut t = Timers::open(path.clone());
        assert_eq!(t.rows().len(), 1 + DEFAULTS.len(), "still usable");
        assert!(!t.save_ok(), "the page must say it is not saving");
        t.act(
            Action::Add {
                name: "New".to_string(),
                secs: 10,
            },
            0,
        );
        t.save_if_dirty();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), typo);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_outside_edit_is_kept_as_bak_and_a_failed_save_is_retried() {
        let (mut t, dir) = timers("timers-outside");
        let path = dir.join("timers.json");
        std::fs::write(&path, "[]").unwrap();
        // The backup cannot be written: the outside version must survive.
        let bak = dir.join("timers.json.bak");
        std::fs::create_dir(&bak).unwrap();
        t.act(Action::Remove { id: 1 }, 0);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[]");
        assert!(!t.save_ok());
        std::fs::remove_dir(&bak).unwrap();
        t.save_if_dirty();
        assert!(t.save_ok());
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), "[]");
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("\"15 min\"")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
