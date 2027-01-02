//! The HTML panels: the data pushed to each page and the WebViews hosting them.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gtk4::{gdk, gio, glib, prelude::*};
use webkit6::prelude::*;

use crate::{game, guides, history, panels, timers};

/// One refresh of the info box, serialized to the panel page as JSON.
#[derive(serde::Serialize)]
pub struct PanelData {
    pub title: String,
    pub session: Option<String>,
    pub totals: Option<String>,
    pub icon: Option<String>,
    /// HUD opacity from config (`[hud] opacity`); the page scales its box
    /// background alpha by this, 1.0 = the default look.
    pub opacity: f64,
    pub pinned: bool,
}

/// JS snippet that pushes `data` into `window.glasspane.update` on the panel page.
pub fn update_script(data: &PanelData) -> String {
    format!(
        "window.glasspane && window.glasspane.update({});",
        serde_json::to_string(data).expect("PanelData serializes")
    )
}

/// One refresh of the gear panel, serialized to the gear page as JSON.
#[derive(serde::Serialize)]
pub struct GearData {
    /// false: no usable status file, the page shows "Rig Hub not running".
    pub running: bool,
    /// Compact headset battery ("75%", "" when unknown).
    pub panel: String,
    /// (label, value) rows from Rig Hub's status file.
    pub rows: Vec<(String, String)>,
    /// HUD opacity from config; the page scales its box background alpha.
    pub opacity: f64,
    pub pinned: bool,
}

/// JS snippet that pushes `data` into `window.gear.update` on the gear page.
pub fn gear_update_script(data: &GearData) -> String {
    format!(
        "window.gear && window.gear.update({});",
        serde_json::to_string(data).expect("GearData serializes")
    )
}

/// A small icon file as a `data:` URI for the page's <img> (256 KiB cap).
pub fn icon_data_uri(path: &Path) -> Option<String> {
    const MAX_BYTES: u64 = 256 * 1024;
    if std::fs::metadata(path).ok()?.len() > MAX_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let mime = match path.extension().and_then(|e| e.to_str()) {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        _ => return None,
    };
    Some(format!(
        "data:{mime};base64,{}",
        glib::base64_encode(&bytes)
    ))
}

/// The widest box of the HUD, the info box.
pub const HUD_WIDTH: i32 = 440;

/// The HTML info box (data/panel.html).
pub fn new_panel_view() -> webkit6::WebView {
    new_view(include_str!("../data/panel.html"), HUD_WIDTH, 110)
}

/// The gear panel (data/gear.html): Rig Hub's status rows under the info box.
/// Starts at the "not running" height; `refresh_gear` resizes it to the content.
pub fn new_gear_view() -> webkit6::WebView {
    new_view(
        include_str!("../data/gear.html"),
        300,
        gear_view_height(false, 0),
    )
}

/// Height of the gear view for a payload, matching data/gear.html's CSS:
/// 20 px padding + 18 px header + 4 px margin, then 18 px per row (16 px for the
/// "Rig Hub not running" line). Capped so a huge row list cannot cover the
/// screen; gear.html scrolls whatever does not fit under the cap.
pub fn gear_view_height(running: bool, rows: usize) -> i32 {
    const PAD_HEAD_MARGIN: i32 = 20 + 18 + 4;
    const ROW: i32 = 18;
    const OFF: i32 = 16;
    const MAX: i32 = 480;
    let body = if running { rows as i32 * ROW } else { OFF };
    (PAD_HEAD_MARGIN + body).min(MAX)
}

/// One game row of the stats panel, already formatted for display.
#[derive(serde::Serialize)]
pub struct StatsGame {
    pub name: String,
    pub today: String,
    pub week: String,
    pub total: String,
    /// The currently running game, highlighted in the page.
    pub current: bool,
}

/// One row of the stats panel's "Recent sessions" section, already formatted.
#[derive(serde::Serialize)]
pub struct StatsSession {
    pub name: String,
    /// Session length ("2h 13m"), clipped at now.
    pub duration: String,
    /// "Today 18:32" / "Yesterday 21:05" / "Mon 08 Dec 21:05" for the start.
    pub when: String,
    /// The currently running game, highlighted in the page.
    pub current: bool,
}

/// One refresh of the stats panel, serialized to the stats page as JSON.
#[derive(serde::Serialize)]
pub struct StatsData {
    /// Local wall clock ("15:04:05") shown in the header.
    pub clock: String,
    pub games: Vec<StatsGame>,
    /// Most recent sessions, newest first.
    pub recent: Vec<StatsSession>,
    /// (label, value) system rows (uptime, load, memory, temps).
    pub system: Vec<(String, String)>,
    /// HUD opacity from config; the page scales its box background alpha.
    pub opacity: f64,
    pub pinned: bool,
}

/// JS snippet that pushes `data` into `window.stats.update` on the stats page.
pub fn stats_update_script(data: &StatsData) -> String {
    format!(
        "window.stats && window.stats.update({});",
        serde_json::to_string(data).expect("StatsData serializes")
    )
}

/// Maps per-game totals to page rows, marking the currently running game.
pub fn stats_games(
    totals: &[history::GameTotal],
    current: Option<(&str, Option<u32>)>,
) -> Vec<StatsGame> {
    totals
        .iter()
        .map(|t| StatsGame {
            name: t.name.clone(),
            today: game::format_elapsed(t.today.max(0) as u64),
            week: game::format_elapsed(t.week.max(0) as u64),
            total: game::format_elapsed(t.total.max(0) as u64),
            current: current
                .is_some_and(|(name, app)| history::same_identity(&t.name, t.app_id, name, app)),
        })
        .collect()
}

/// Maps recent sessions to "Recent sessions" page rows, marking the
/// currently running game.
pub fn stats_sessions(
    recent: &[history::RecentSession],
    current: Option<(&str, Option<u32>)>,
    now_local: &glib::DateTime,
) -> Vec<StatsSession> {
    // `recent` is newest first, so only the first row matching the running
    // game is marked: older sessions of the same game are not current.
    let mut marked = false;
    recent
        .iter()
        .map(|s| {
            let is_current = !marked
                && current.is_some_and(|(name, app)| {
                    history::same_identity(&s.name, s.app_id, name, app)
                });
            marked |= is_current;
            StatsSession {
                name: s.name.clone(),
                duration: game::format_elapsed(s.end.saturating_sub(s.start).max(0) as u64),
                when: history::session_when(s.start, now_local),
                current: is_current,
            }
        })
        .collect()
}

/// The stats panel (data/stats.html): play totals, recent sessions plus
/// system info. Starts at the empty height; `refresh_stats` resizes it to
/// the content.
pub fn new_stats_view() -> webkit6::WebView {
    new_view(
        include_str!("../data/stats.html"),
        340,
        stats_view_height(0, 0, 0, true),
    )
}

/// One refresh of the notes panel, serialized to the notes page as JSON.
#[derive(serde::Serialize)]
pub struct NotesData {
    /// The full notes text; the page only writes it into the textarea while
    /// the user is not typing in it.
    pub text: String,
    /// HUD opacity from config; the page scales its box background alpha.
    pub opacity: f64,
    pub pinned: bool,
    /// false when the notes file could not be loaded this run, an edit was
    /// dropped or the last save failed: the page shows the "not saving"
    /// hint. A hint only —
    /// the textarea stays editable so a dropped over-cap edit can be fixed.
    pub save_ok: bool,
    /// true when the notes file could not be loaded this run: the page
    /// makes the textarea read-only (nothing may be saved over that file).
    pub read_only: bool,
}

/// JS snippet that pushes `data` into `window.notes.update` on the notes page.
pub fn notes_update_script(data: &NotesData) -> String {
    format!(
        "window.notes && window.notes.update({});",
        serde_json::to_string(data).expect("NotesData serializes")
    )
}

/// JS snippet that focuses the notes textarea. Run after a payload push, so
/// the pushed text is in place first (update() skips a focused textarea).
pub const NOTES_FOCUS_SCRIPT: &str = "window.notes && window.notes.focus && window.notes.focus();";

/// JS snippet that blurs the notes textarea. Run when the panel opens, before
/// the payload push: the textarea stays focused while the view is hidden, and
/// update() would then skip it and keep showing pre-reload text.
pub const NOTES_BLUR_SCRIPT: &str = "window.notes && window.notes.blur && window.notes.blur();";

/// Name of the script message handler the notes page posts edits to
/// (`window.webkit.messageHandlers.notes.postMessage(text)` from Rust's side:
/// `UserContentManager::connect_script_message_received`).
pub const NOTES_MESSAGE_HANDLER: &str = "notes";

/// The notes panel (data/notes.html): an editable text area under the stats
/// panel, fixed size. The page reports edits through the `notes` script
/// message handler, registered here before the page loads.
pub fn new_notes_view() -> webkit6::WebView {
    let view = new_view(include_str!("../data/notes.html"), 340, 220);
    if let Some(ucm) = view.user_content_manager()
        && !ucm.register_script_message_handler(NOTES_MESSAGE_HANDLER, None)
    {
        eprintln!("glasspane: could not register the notes script message handler");
    }
    view
}

/// One refresh of the timers panel, serialized to the timers page as JSON.
#[derive(serde::Serialize)]
pub struct TimersData {
    /// `timers::now_ms()`: the page works out the digits of a running timer
    /// from this and `Row::zero`.
    pub now: i64,
    pub rows: Vec<timers::Row>,
    /// The panel itself is closed: show only the timers in use, nothing to
    /// click.
    pub compact: bool,
    /// HUD opacity from config; the page scales its box background alpha.
    pub opacity: f64,
    pub pinned: bool,
    /// false: changed presets do not reach the file, and the page says so.
    pub save_ok: bool,
}

/// The timers panel (data/timers.html): stopwatch and countdowns, right under
/// the info box. It posts button presses as JSON (see `timers::Action`).
pub fn new_timers_page() -> Rc<Page> {
    Page::new("timers", include_str!("../data/timers.html"))
}

/// One refresh of the guides panel, serialized to the guides page as JSON.
#[derive(serde::Serialize)]
pub struct GuidesData {
    #[serde(flatten)]
    pub shown: guides::Shown,
    /// The overlay has the mouse, so there is a list to click in.
    pub clickable: bool,
    /// The key that gives it the mouse ("Shift+F2"), for the hint; empty for none.
    pub key: String,
    /// The panel stands at the left edge of the screen, not at the right one.
    pub left: bool,
    /// HUD opacity from config; the page scales its box background alpha.
    pub opacity: f64,
    pub pinned: bool,
}

/// The guides panel (data/guides.html). The window gives it the room beside
/// the HUD, and the page draws a smaller box for a short guide. It posts the
/// name of the guide that was picked from the list.
pub fn new_guides_page() -> Rc<Page> {
    Page::new("guides", include_str!("../data/guides.html"))
}

/// Height of the timers view with `rows` visible rows, matching
/// data/timers.html's CSS: 20 px padding, then either 22 px per row (compact)
/// or 22 px of header, 28 px per row and 34 px of form. Capped so a long list
/// cannot cover the screen; timers.html scrolls what does not fit.
pub fn timers_view_height(compact: bool, rows: usize) -> i32 {
    const MAX: i32 = 480;
    let rows = rows as i32;
    if compact {
        (20 + rows * 22).min(MAX)
    } else {
        (20 + 22 + rows * 28 + 34).min(MAX)
    }
}

/// Height of the stats view for a payload, matching data/stats.html's CSS
/// (sections render as Play time, then System, then Recent sessions):
/// 20 px padding + 18 px header + 4 px list margin, then 20 px per section
/// label, 36 px per game or session row (4 px margin + 18 px name line + 14 px
/// sub line) or 20 px for the "No play history yet" line, and 18 px per
/// system row. Capped so a long list cannot cover the screen; stats.html
/// scrolls whatever does not fit under the cap (the recent rows, being
/// last, are the ones that scroll out of view first).
pub fn stats_view_height(games: usize, system: usize, recent: usize, empty: bool) -> i32 {
    const PAD_HEAD_MARGIN: i32 = 20 + 18 + 4;
    const SECTION: i32 = 20;
    const GAME: i32 = 36;
    const EMPTY: i32 = 20;
    const SYS: i32 = 18;
    const MAX: i32 = 480;
    let mut body = SECTION;
    body += if empty { EMPTY } else { games as i32 * GAME };
    if recent > 0 {
        body += SECTION + recent as i32 * GAME;
    }
    if system > 0 {
        body += SECTION + system as i32 * SYS;
    }
    (PAD_HEAD_MARGIN + body).min(MAX)
}

/// A panel page that loads when its panel is opened for the first time: a
/// loaded page costs a web process (about 45 MB), so a panel nobody opens
/// costs nothing. If that process dies, the next opening loads the page again.
pub struct Page {
    pub view: webkit6::WebView,
    /// The page's object on `window`, and the message handler it posts to.
    name: &'static str,
    html: &'static str,
    state: Cell<PageState>,
    /// The last script pushed, to skip no-change pushes.
    last: RefCell<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum PageState {
    Unloaded,
    Loading,
    Ready,
}

impl Page {
    fn new(name: &'static str, html: &'static str) -> Rc<Page> {
        let view = blank_view();
        view.set_visible(false);
        Rc::new(Page {
            view,
            name,
            html,
            state: Cell::new(PageState::Unloaded),
            last: RefCell::default(),
        })
    }

    /// Starts loading the page, unless that has happened already.
    pub fn load(&self) {
        if self.state.get() == PageState::Unloaded {
            self.state.set(PageState::Loading);
            self.last.take();
            self.view.load_html(self.html, None);
        }
    }

    pub fn ready(&self) -> bool {
        self.state.get() == PageState::Ready
    }

    /// Calls `window.<name>.update(data)` on the page, if it is loaded and the
    /// data is not what it already shows.
    pub fn push(&self, data: &impl serde::Serialize) {
        let script = page_script(self.name, data);
        if self.ready() && *self.last.borrow() != script {
            self.view
                .evaluate_javascript(&script, None, None, None::<&gio::Cancellable>, |_| {});
            self.last.replace(script);
        }
    }

    /// `changed` runs when the page became ready and when it was lost,
    /// `message` for every text the page posts.
    pub fn connect(
        self: &Rc<Self>,
        changed: impl Fn() + 'static,
        message: impl Fn(&str) + 'static,
    ) {
        let changed = Rc::new(changed);
        let (page, notify) = (self.clone(), changed.clone());
        self.view.connect_load_changed(move |_, event| {
            // WebKit reports Finished after a failed load too, but by then the
            // page is Unloaded again.
            if event == webkit6::LoadEvent::Finished && page.state.get() == PageState::Loading {
                page.state.set(PageState::Ready);
                notify();
            }
        });
        let page = self.clone();
        let lost = Rc::new(move |why: String| {
            eprintln!(
                "glasspane: the {} panel closed, its page failed: {why}",
                page.name
            );
            page.state.set(PageState::Unloaded);
            changed();
        });
        let failed = lost.clone();
        self.view.connect_load_failed(move |_, _, uri, err| {
            failed(format!("{uri}: {err}"));
            true
        });
        self.view.connect_web_process_terminated(move |_, reason| {
            lost(format!("web process terminated ({reason:?})"));
        });
        if let Some(ucm) = self.view.user_content_manager() {
            if !ucm.register_script_message_handler(self.name, None) {
                eprintln!(
                    "glasspane: could not register the {} script message handler",
                    self.name
                );
            }
            ucm.connect_script_message_received(Some(self.name), move |_, value| {
                message(&value.to_str())
            });
        }
    }
}

/// JS snippet that pushes `data` into `window.<name>.update` on a `Page`.
fn page_script(name: &str, data: &impl serde::Serialize) -> String {
    let json = serde_json::to_string(data).expect("page data serializes");
    format!("window.{name}.update({json});")
}

/// What a page of the user's own gets: numbers instead of ready-made text.
/// docs/your-own-panels.md explains every key.
#[derive(serde::Serialize)]
pub struct UserData {
    pub game: Option<String>,
    /// In seconds, like the next two.
    pub session: Option<u64>,
    pub today: Option<i64>,
    pub week: Option<i64>,
    /// Rig Hub's rows, each a label and a value.
    pub gear: Option<Vec<(String, String)>>,
    /// How solid the page should paint its background.
    pub opacity: f64,
}

/// JS snippet that hands `data` to the page's own `update` function.
fn user_script(data: &UserData) -> String {
    let json = serde_json::to_string(data).expect("UserData serializes");
    format!("if (typeof update === 'function') update({json});")
}

/// Runs in the page before its own scripts. It shows errors at the bottom, and
/// loads `USER_DATA` every 2 s, by its full address because a page can have a
/// `<base>`.
const USER_START: &str = "(function () {
  // Ask for error details on separate scripts while WebKit parses the page.
  var scripts = new MutationObserver(function (changes) {
    for (var change of changes) for (var node of change.addedNodes) {
      var html = node.tagName === 'SCRIPT' && node.src;
      var svg = node.tagName === 'script' && node.hasAttribute('href');
      if ((html || svg) && node.getAttribute('crossorigin') !== 'anonymous')
        node.setAttribute('crossorigin', 'anonymous');
    }
  });
  scripts.observe(document, { childList: true, subtree: true });
  addEventListener('DOMContentLoaded', function () { scripts.disconnect(); });
  addEventListener('load', function ask() {
    setTimeout(ask, 2000);
    var script = document.createElement('script');
    script.crossOrigin = 'anonymous';
    script.src = 'glasspane://panel/.data?' + Date.now();
    script.onload = script.onerror = function () { script.remove(); };
    document.documentElement.append(script);
  });
  var box = document.createElement('pre');
  box.style.cssText = 'position: fixed; left: 0; right: 0; bottom: 0; z-index: 2147483647;' +
    'margin: 0; padding: 6px 10px; background: #a11; color: #fff; font: 12px monospace;' +
    'white-space: pre-wrap; overflow-wrap: anywhere;';
  function show(text) {
    box.textContent = text;
    document.documentElement.append(box);
  }
  addEventListener('error', function (e) {
    show(e.message + ' (' + String(e.filename).split('/').pop() + ', line ' + e.lineno + ')');
  });
  addEventListener('unhandledrejection', function (e) { show(String(e.reason)); });
})();";

/// The address of the page of every panel of the user's own. They do not meet:
/// each has its own process and its own session.
const USER_PAGE: &str = "glasspane://panel/index.html";

/// The path of the latest `user_script` there. The page has to load it: while
/// Rust runs a script in a page, WebKit takes that for a click of the user, and
/// lets the page write to the clipboard.
const USER_DATA: &str = "/.data";

/// What such a page may load: files from its folder, and nothing from the
/// network. It cannot loosen this itself. No workers, because one would start
/// without any rules.
const USER_RULES: &str = "default-src 'none'; script-src 'self' 'unsafe-inline'; \
    worker-src 'none'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
    font-src 'self' data:; sandbox allow-scripts";

/// Parts of WebKit that open a window of their own.
const POPUPS: [&str; 4] = [
    "InputTypeDate",
    "InputTypeDateTimeLocal",
    "DataListElement",
    // The bubble that says what is wrong in a form.
    "InteractiveFormValidation",
];

/// A panel of the user's own while it is open. Its page can come from anywhere,
/// so it gets data from Rust but has no way to send any. Dropping this takes it
/// out of the window and ends its process.
pub struct UserPanel {
    /// Goes into the window: the page, or what is wrong with it.
    pub frame: gtk4::Box,
    name: String,
    /// Hidden for good once the page has failed.
    view: webkit6::WebView,
    /// What `USER_DATA` holds, the last `user_script`.
    script: Rc<RefCell<String>>,
    /// How often `tick` ran since the page last answered.
    silent: Rc<Cell<u32>>,
}

/// Past this many MB, looked at twice a second, WebKit ends the process, before
/// the game runs out of memory.
fn memory_limit() -> webkit6::MemoryPressureSettings {
    let mut memory = webkit6::MemoryPressureSettings::new();
    memory.set_memory_limit(500);
    memory.set_kill_threshold(1.0);
    memory.set_poll_interval(0.5);
    memory
}

/// Limits the one process of WebKit that all pages share: what a page of the
/// user's own puts into a `Blob` or a database is in there. WebKit starts it
/// again by itself. Works only before the first view is made.
pub fn limit_shared_memory() {
    webkit6::NetworkSession::set_memory_pressure_settings(&mut memory_limit());
}

/// The processes that `pid` started and that still run.
fn children(pid: u32) -> Vec<u32> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"));
    text.unwrap_or_default()
        .split_whitespace()
        .filter_map(|child| child.parse().ok())
        .collect()
}

/// The memory of the biggest process among `pid` and all that it started, in MB.
fn biggest(pid: u32) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    let own = status.lines().find_map(|line| {
        let size = line.strip_prefix("VmRSS:")?;
        size.split_whitespace().next()?.parse().ok()
    });
    children(pid)
        .into_iter()
        .map(biggest)
        .fold(own.unwrap_or(0) / 1024, u64::max)
}

/// What `pid` and all that it started hold on the graphics card, in MB. Zero if
/// the driver does not tell.
fn on_card(pid: u32) -> u64 {
    let files = std::fs::read_dir(format!("/proc/{pid}/fdinfo"));
    // The same client of the driver can be open several times.
    let clients: std::collections::BTreeMap<u64, u64> = files
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|file| card_client(&std::fs::read_to_string(file.path()).ok()?))
        .collect();
    let started: u64 = children(pid).into_iter().map(on_card).sum();
    clients.values().sum::<u64>() / (1 << 20) + started
}

/// The number of a client of the graphics driver and the bytes it holds, from a
/// file in `/proc/PID/fdinfo`.
fn card_client(fdinfo: &str) -> Option<(u64, u64)> {
    let mut client = None;
    let mut total = None;
    let mut older = 0;
    for (key, value) in fdinfo.lines().filter_map(|line| line.split_once(':')) {
        let mut words = value.split_whitespace();
        if key == "drm-client-id" {
            client = words.next()?.parse().ok();
        } else if key.starts_with("drm-total-cycles-") {
            continue; // Intel xe reports engine clocks here.
        } else if key.starts_with("drm-total-") || key.starts_with("drm-memory-") {
            let size: u64 = words.next()?.parse().ok()?;
            let size = match words.next() {
                Some("KiB") => size << 10,
                Some("MiB") => size << 20,
                _ => size,
            };
            if key.starts_with("drm-total-") {
                *total.get_or_insert(0) += size;
            } else {
                older += size;
            }
        }
    }
    // AMD before Linux 6.13 reports only drm-memory-*. Newer kernels write both.
    Some((client?, total.unwrap_or(older)))
}

/// The sandbox gives the page an opaque origin. Allow anonymous script loads
/// with error details only in this panel's private glasspane:// handler.
fn panel_response(
    request: &webkit6::URISchemeRequest,
    stream: &impl IsA<gio::InputStream>,
    mime: &str,
) {
    use webkit6::soup::{MessageHeaders, MessageHeadersType};

    let headers = MessageHeaders::new(MessageHeadersType::Response);
    headers.append("Access-Control-Allow-Origin", "*");
    let response = webkit6::URISchemeResponse::new(stream, -1);
    response.set_http_headers(headers);
    response.set_content_type(mime);
    response.set_status(200, None);
    request.finish_with_response(&response);
}

impl UserPanel {
    pub fn new(panel: &panels::Panel) -> Rc<UserPanel> {
        let context = webkit6::WebContext::builder()
            .memory_pressure_settings(&memory_limit())
            .build();
        let folder = panel.folder.clone();
        let script: Rc<RefCell<String>> = Rc::default();
        let latest = script.clone();
        context.register_uri_scheme("glasspane", move |request| {
            let path = request.path().unwrap_or_default();
            if path == USER_DATA {
                let script = glib::Bytes::from_owned(latest.borrow().clone());
                let stream = gio::MemoryInputStream::from_bytes(&script);
                panel_response(request, &stream, "text/javascript; charset=utf-8");
                return;
            }
            let opened = panels::file(&folder, &path).and_then(|file| {
                let mime = gio::content_type_guess(Some(&file), None::<&[u8]>).0;
                let stream = gio::File::for_path(file).read(gio::Cancellable::NONE);
                Some((stream.ok()?, mime))
            });
            match opened {
                Some((stream, mime)) => panel_response(request, &stream, &mime),
                None => request.finish_error(&mut glib::Error::new(
                    gio::IOErrorEnum::NotFound,
                    &format!(
                        "could not find {} in its folder",
                        path.trim_start_matches('/')
                    ),
                )),
            }
        });

        let view = locked_view(Some(&context));
        view.set_size_request(panel.manifest.width, panel.manifest.height);
        // Clicks and the wheel work, keys stay with the panels of Glasspane.
        view.set_can_focus(false);
        if let Some(settings) = WebViewExt::settings(&view) {
            settings.set_enable_webrtc(false);
            settings.set_enable_media_stream(false);
            settings.set_enable_fullscreen(false);
            // The game needs the graphics card, and not every driver tells `on_card`
            // what a page holds there. Not `HardwareAccelerationPolicy::Never`: it
            // breaks see-through pages (docs/panels.md).
            settings.set_enable_webgl(false);
            settings.set_enable_2d_canvas_acceleration(false);
            // For the same reason as the drop-downs below.
            let features = webkit6::Settings::all_features();
            for feature in features
                .iter()
                .flat_map(|all| (0..all.length()).filter_map(|i| all.get(i)))
            {
                if feature
                    .identifier()
                    .is_some_and(|name| POPUPS.contains(&name.as_str()))
                {
                    settings.set_feature_enabled(&feature, false);
                }
            }
        }
        if let Some(session) = view.network_session() {
            // The rules let some requests through, `<link rel="preconnect">` for
            // one. Those end at a proxy that is not there.
            let nowhere = webkit6::NetworkProxySettings::new(Some("http://127.0.0.1:1"), &[]);
            session.set_proxy_settings(webkit6::NetworkProxyMode::Custom, Some(&nowhere));
            session.connect_download_started(|_, download| download.cancel());
        }
        // Nothing that asks the user for something, and no windows of WebKit.
        view.connect_permission_request(|_, request| {
            request.deny();
            true
        });
        view.connect_script_dialog(|_, _| true);
        view.connect_print(|_, _| true);
        view.connect_run_file_chooser(|_, _| true);
        view.connect_run_color_chooser(|_, _| true);
        // A drop-down is a window of its own, and it kept the mouse and the keys
        // when the overlay was closed over it.
        view.connect_show_option_menu(|_, menu, _| {
            menu.close();
            true
        });
        view.connect_context_menu(|_, _, _| true);
        if let Some(ucm) = view.user_content_manager() {
            // WebKit skips the initial document of some frames. The sandbox
            // keeps the page from borrowing either function there between ticks.
            ucm.add_script(&webkit6::UserScript::new(
                "delete Document.prototype.startViewTransition; \
                 delete Element.prototype.startViewTransition; \
                 delete window.createImageBitmap;",
                webkit6::UserContentInjectedFrames::AllFrames,
                webkit6::UserScriptInjectionTime::Start,
                &[],
                &[],
            ));
            ucm.add_script(&webkit6::UserScript::new(
                USER_START,
                webkit6::UserContentInjectedFrames::TopFrame,
                webkit6::UserScriptInjectionTime::Start,
                &[],
                &[],
            ));
        }

        let frame = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        frame.append(&framed(&view));
        let open = Rc::new(UserPanel {
            frame,
            name: panel.manifest.name.clone(),
            view,
            script,
            silent: Rc::default(),
        });

        // Weak, or the view would keep itself alive after the panel is closed.
        let weak = Rc::downgrade(&open);
        let started = Cell::new(false);
        open.view.connect_load_changed(move |_, event| {
            // With `#here` in its address even a `reload()` looks like a move to that
            // place, so `may_open` lets it through.
            if event == webkit6::LoadEvent::Started
                && started.replace(true)
                && let Some(open) = weak.upgrade()
            {
                open.fail("it loaded itself again and was stopped");
            }
        });
        let weak = Rc::downgrade(&open);
        open.view.connect_load_failed(move |_, _, _, err| {
            if let Some(open) = weak.upgrade() {
                open.fail(err.message());
            }
            true
        });
        let weak = Rc::downgrade(&open);
        open.view.connect_web_process_terminated(move |_, reason| {
            use webkit6::WebProcessTerminationReason::*;
            if let Some(open) = weak.upgrade() {
                open.fail(match reason {
                    ExceededMemoryLimit => "it used too much memory and was stopped",
                    TerminatedByApi => "it was stuck and was stopped",
                    _ => "it crashed",
                });
            }
        });

        let before = children(std::process::id());
        match &panel.problem {
            Some(problem) => open.fail(&format!("panel.json: {problem}")),
            None => open.view.load_uri(USER_PAGE),
        }
        // `load_uri` has started the process of the page.
        let mut own = children(std::process::id());
        own.retain(|pid| !before.contains(pid));
        let weak = Rc::downgrade(&open);
        glib::timeout_add_local(Duration::from_millis(500), move || {
            weak.upgrade().is_some_and(|open| open.tick(&own)).into()
        });
        open
    }

    /// The page gets this the next time it asks.
    pub fn push(&self, data: &UserData) {
        self.script.replace(user_script(data));
    }

    /// Runs twice a second until the page fails. A page that is stuck in its own
    /// script keeps a CPU core busy, and WebKit neither notices that nor looks at
    /// its memory meanwhile. So it is ended here: after 10 s without an answer,
    /// and at the first one that is missing when a process gets too big. On a
    /// fast PC a loop can fill 3 GB in a second.
    ///
    /// WebKit does not count the graphics card either. So the processes of this
    /// page, `own`, may hold as much there as in the normal memory, and no more.
    fn tick(&self, own: &[u32]) -> bool {
        let late = self.silent.replace(self.silent.get() + 1);
        if late >= 20 || (late > 0 && biggest(std::process::id()) > 1000) {
            self.fail("it was stuck and was stopped");
        }
        if own.iter().map(|pid| on_card(*pid)).sum::<u64>() > 500 {
            self.fail("it used too much memory and was stopped");
        }
        // Any question will do, as long as the page has to answer it itself.
        let silent = self.silent.clone();
        self.view
            .can_execute_editing_command("Undo", gio::Cancellable::NONE, move |_| {
                silent.set(0);
            });
        self.view.get_visible()
    }

    /// Shows what went wrong in place of the page.
    fn fail(&self, why: &str) {
        if !self.view.get_visible() {
            return;
        }
        let text = timers::clean(&format!("{}: {why}", self.name));
        eprintln!("glasspane: a panel failed: {text}");
        self.view.set_visible(false);
        // Out of sight its script would run on.
        self.view.terminate_web_process();
        let label = gtk4::Label::new(Some(&text));
        label.add_css_class("panel");
        label.set_xalign(0.0);
        label.set_wrap(true);
        label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        label.set_max_width_chars(36);
        self.frame.append(&label);
    }
}

impl Drop for UserPanel {
    fn drop(&mut self) {
        // A page stuck in its own script would run on: the call it never answered
        // keeps the view alive.
        self.view.terminate_web_process();
        if let Some(column) = self.frame.parent().and_downcast::<gtk4::Box>() {
            column.remove(&self.frame);
        }
    }
}

/// A WebView for a panel page that is loaded right away.
fn new_view(html: &str, width: i32, height: i32) -> webkit6::WebView {
    let view = blank_view();
    view.load_html(html, None);
    // ponytail: fixed size; measure document height via JS if panels grow.
    view.set_size_request(width, height);
    view
}

/// The WebView hosting a page of Glasspane, or with a `context` one of the
/// user's own. Ephemeral network session, transparent background, and it may
/// never navigate anywhere but to that page.
fn locked_view(context: Option<&webkit6::WebContext>) -> webkit6::WebView {
    let settings = webkit6::Settings::new();
    settings.set_enable_javascript(true);
    settings.set_enable_developer_extras(false);
    settings.set_allow_file_access_from_file_urls(false);
    settings.set_allow_universal_access_from_file_urls(false);
    settings.set_enable_page_cache(false);

    let session = webkit6::NetworkSession::new_ephemeral();
    let mut builder = webkit6::WebView::builder()
        .network_session(&session)
        .settings(&settings);
    let mut page = "about:blank";
    if let Some(context) = context {
        builder = builder
            .web_context(context)
            .default_content_security_policy(USER_RULES);
        page = USER_PAGE;
    }
    let view = builder.build();
    view.set_background_color(&gdk::RGBA::TRANSPARENT);

    let once = context.is_some();
    let loaded = Cell::new(false);
    let asked = Cell::new(0);
    view.connect_decide_policy(move |view, decision, kind| {
        let uri = decision
            .clone()
            .downcast::<webkit6::NavigationPolicyDecision>()
            .ok()
            .and_then(|nav| nav.navigation_action())
            .and_then(|action| action.request())
            .and_then(|request| request.uri());
        // WebKit keeps a few KB in Glasspane for every load that comes to nothing,
        // so a page may not ask without end. A move to `#here` counts a little,
        // because it can be such a load in disguise.
        let price = if may_open(page, loaded.get(), kind, uri.as_deref()) {
            loaded.set(once);
            decision.use_();
            1
        } else {
            decision.ignore();
            100
        };
        // An address can be megabytes long.
        let length = uri.map_or(0, |uri| uri.len());
        asked.set(asked.get() + price + length / 1000);
        if asked.get() >= 100_000 {
            view.terminate_web_process();
        }
        true
    });
    view
}

/// Only the view's own page may load, or a place in it (`#here`): no other
/// navigation, no new windows. Responses only follow an allowed navigation, so
/// they pass. A page of the user's loads once: when it is `loaded`, only the
/// places in it are left.
fn may_open(
    page: &str,
    loaded: bool,
    kind: webkit6::PolicyDecisionType,
    uri: Option<&str>,
) -> bool {
    match kind {
        webkit6::PolicyDecisionType::NavigationAction => {
            uri.is_some_and(|uri| match uri.split_once('#') {
                Some((start, _)) => start == page,
                None => uri == page && !loaded,
            })
        }
        webkit6::PolicyDecisionType::Response => true,
        _ => false,
    }
}

/// The WebView for a page of Glasspane itself.
fn blank_view() -> webkit6::WebView {
    let view = locked_view(None);
    // The default right-click menu offers Reload, which `may_open` lets
    // through (it is about:blank again): the page restarts empty, and since
    // Rust skips no-change pushes it stays empty. On the notes page the next
    // keystroke would then post that empty text and save it over notes.txt.
    // Drop the navigation items; editing items (copy, paste) stay.
    view.connect_context_menu(|_, menu, _| {
        for item in menu.items() {
            if is_navigation_action(item.stock_action()) {
                menu.remove(&item);
            }
        }
        // Nothing useful left (only separators, or nothing): show no menu.
        menu.items().iter().all(|item| item.is_separator())
    });
    view
}

/// What to put into the window for a panel page: the view, held at the size
/// it was given with `set_size_request`. On its own a WebView also asks for
/// the size of its page, which is never smaller than the view already is: it
/// came up as big as the window and never shrank again. An `Overlay` does not
/// count what its overlay child asks for.
pub fn framed(view: &webkit6::WebView) -> gtk4::Overlay {
    let frame = gtk4::Overlay::new();
    frame.add_overlay(view);
    for property in ["visible", "width-request", "height-request"] {
        view.bind_property(property, &frame, property)
            .sync_create()
            .build();
    }
    frame
}

/// Context-menu actions that navigate or reload the page; a panel page must
/// never restart, or it loses the state Rust pushed into it.
fn is_navigation_action(action: webkit6::ContextMenuAction) -> bool {
    use webkit6::ContextMenuAction::*;
    matches!(action, GoBack | GoForward | Stop | Reload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_menu_drops_reload_but_keeps_editing() {
        use webkit6::ContextMenuAction::*;
        for action in [GoBack, GoForward, Stop, Reload] {
            assert!(is_navigation_action(action), "{action:?} must be removed");
        }
        for action in [Copy, Cut, Paste, SelectAll] {
            assert!(!is_navigation_action(action), "{action:?} must stay");
        }
    }

    #[test]
    fn update_script_escapes_json_safely() {
        let data = PanelData {
            title: "Game </script> \"quoted\" \\ back".to_string(),
            session: Some("Session 1h 2m".to_string()),
            totals: None,
            icon: None,
            opacity: 0.5,
            pinned: true,
        };
        let script = update_script(&data);
        let json = script
            .strip_prefix("window.glasspane && window.glasspane.update(")
            .and_then(|s| s.strip_suffix(");"))
            .expect("script wrapper");
        let back: serde_json::Value = serde_json::from_str(json).expect("valid JSON");
        assert_eq!(back["title"], "Game </script> \"quoted\" \\ back");
        assert_eq!(back["session"], "Session 1h 2m");
        assert!(back["totals"].is_null());
        assert_eq!(back["opacity"], 0.5);
        assert_eq!(back["pinned"], true);
    }

    #[test]
    fn icon_data_uri_reads_jpg_and_skips_missing() {
        let dir =
            std::env::temp_dir().join(format!("glasspane-test-{}-icon-uri", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let jpg = dir.join("icon.jpg");
        std::fs::write(&jpg, b"\xff\xd8\xff fake jpg").unwrap();
        let uri = icon_data_uri(&jpg).expect("jpg icon");
        assert!(uri.starts_with("data:image/jpeg;base64,"));
        assert!(icon_data_uri(&dir.join("missing.jpg")).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn panel_html_is_self_contained() {
        let html = include_str!("../data/panel.html");
        assert!(html.contains(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src data:; style-src 'unsafe-inline'; script-src 'unsafe-inline'\">"
        ));
        assert!(!html.contains("http://"));
        assert!(!html.contains("https://"));
        assert!(!html.contains("innerHTML"));
        assert!(html.contains("<html lang=\"en\">"));
        // The box background alpha scales with the pushed opacity.
        assert!(html.contains("data.opacity"));
    }

    #[test]
    fn icon_data_uri_mime_and_size_cap() {
        let dir =
            std::env::temp_dir().join(format!("glasspane-test-{}-icon-cap", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let png = dir.join("icon.png");
        std::fs::write(&png, b"fake png").unwrap();
        let uri = icon_data_uri(&png).expect("png icon");
        assert!(uri.starts_with("data:image/png;base64,"));

        // Unknown extension: no data URI.
        let gif = dir.join("icon.gif");
        std::fs::write(&gif, b"fake gif").unwrap();
        assert!(icon_data_uri(&gif).is_none());

        // Exactly 256 KiB is allowed; one byte more is rejected.
        let exact = dir.join("exact.png");
        std::fs::write(&exact, vec![0u8; 256 * 1024]).unwrap();
        assert!(icon_data_uri(&exact).is_some());
        let over = dir.join("over.png");
        std::fs::write(&over, vec![0u8; 256 * 1024 + 1]).unwrap();
        assert!(icon_data_uri(&over).is_none());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn update_script_serializes_none_fields_as_null() {
        let data = PanelData {
            title: "Game".to_string(),
            session: None,
            totals: None,
            icon: None,
            opacity: 1.0,
            pinned: false,
        };
        let script = update_script(&data);
        let json = script
            .strip_prefix("window.glasspane && window.glasspane.update(")
            .and_then(|s| s.strip_suffix(");"))
            .expect("script wrapper");
        let back: serde_json::Value = serde_json::from_str(json).expect("valid JSON");
        // Present as null, not left out.
        for key in ["session", "totals", "icon"] {
            assert_eq!(back.get(key), Some(&serde_json::Value::Null), "{key}");
        }
        assert_eq!(back["title"], "Game");
        assert_eq!(back["pinned"], false);
    }

    #[test]
    fn gear_update_script_pushes_rows_and_escapes() {
        let data = GearData {
            running: true,
            panel: "75%".to_string(),
            rows: vec![
                (
                    "Headset </script>".to_string(),
                    "75% \"quoted\"".to_string(),
                ),
                ("Liquid".to_string(), "42.5 °C".to_string()),
            ],
            opacity: 1.0,
            pinned: true,
        };
        let script = gear_update_script(&data);
        let json = script
            .strip_prefix("window.gear && window.gear.update(")
            .and_then(|s| s.strip_suffix(");"))
            .expect("script wrapper");
        let back: serde_json::Value = serde_json::from_str(json).expect("valid JSON");
        assert_eq!(back["running"], true);
        assert_eq!(back["panel"], "75%");
        assert_eq!(back["pinned"], true);
        assert_eq!(back["rows"][0][0], "Headset </script>");
        assert_eq!(back["rows"][0][1], "75% \"quoted\"");
        assert_eq!(back["rows"][1], serde_json::json!(["Liquid", "42.5 °C"]));
    }

    #[test]
    fn gear_update_script_not_running() {
        let data = GearData {
            running: false,
            panel: String::new(),
            rows: Vec::new(),
            opacity: 1.0,
            pinned: false,
        };
        let script = gear_update_script(&data);
        let json = script
            .strip_prefix("window.gear && window.gear.update(")
            .and_then(|s| s.strip_suffix(");"))
            .expect("script wrapper");
        let back: serde_json::Value = serde_json::from_str(json).expect("valid JSON");
        assert_eq!(back["running"], false);
        assert_eq!(back["rows"], serde_json::json!([]));
    }

    #[test]
    fn gear_view_height_matches_css() {
        assert_eq!(gear_view_height(false, 0), 58);
        assert_eq!(gear_view_height(true, 7), 168);
        assert_eq!(gear_view_height(true, 8), 186);
        // capped, not unbounded
        assert_eq!(gear_view_height(true, 1000), 480);
    }

    #[test]
    fn gear_html_is_self_contained() {
        let html = include_str!("../data/gear.html");
        assert!(html.contains(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'\">"
        ));
        assert!(html.contains("Rig Hub not running"));
        assert!(!html.contains("http://"));
        assert!(!html.contains("https://"));
        assert!(!html.contains("innerHTML"));
        assert!(html.contains("<html lang=\"en\">"));
        // The box background alpha scales with the pushed opacity.
        assert!(html.contains("data.opacity"));
    }

    #[test]
    fn gear_html_scrolls_past_the_cap_and_centers_the_box() {
        let html = include_str!("../data/gear.html");
        // Rows past the 480 px view cap scroll inside #rows instead of being
        // silently clipped (the view height is capped in gear_view_height).
        assert!(html.contains("overflow-y: auto"));
        // The 300 px box centers in the view's full width, under the 440 px
        // info box the gear view sits in.
        assert!(html.contains("margin: 0 auto"));
    }

    #[test]
    fn stats_update_script_pushes_games_recent_and_escapes() {
        let data = StatsData {
            clock: "15:04:05".to_string(),
            games: vec![StatsGame {
                name: "Game </script> \"q\"".to_string(),
                today: "30m".to_string(),
                week: "5h 2m".to_string(),
                total: "61h 9m".to_string(),
                current: true,
            }],
            recent: vec![StatsSession {
                name: "Other </script>".to_string(),
                duration: "2h 13m".to_string(),
                when: "Yesterday 21:05".to_string(),
                current: false,
            }],
            system: vec![("CPU temp".to_string(), "61 °C".to_string())],
            opacity: 0.8,
            pinned: false,
        };
        let script = stats_update_script(&data);
        let json = script
            .strip_prefix("window.stats && window.stats.update(")
            .and_then(|s| s.strip_suffix(");"))
            .expect("script wrapper");
        let back: serde_json::Value = serde_json::from_str(json).expect("valid JSON");
        assert_eq!(back["clock"], "15:04:05");
        assert_eq!(back["games"][0]["name"], "Game </script> \"q\"");
        assert_eq!(back["games"][0]["total"], "61h 9m");
        assert_eq!(back["games"][0]["current"], true);
        assert_eq!(back["recent"][0]["name"], "Other </script>");
        assert_eq!(back["recent"][0]["duration"], "2h 13m");
        assert_eq!(back["recent"][0]["when"], "Yesterday 21:05");
        assert_eq!(back["recent"][0]["current"], false);
        assert_eq!(back["system"][0], serde_json::json!(["CPU temp", "61 °C"]));
        assert_eq!(back["opacity"], 0.8);
        assert_eq!(back["pinned"], false);
    }

    #[test]
    fn stats_sessions_formats_and_marks_the_running_game() {
        // Local-anchored "now" (like the app), so the labels hold in any
        // runner timezone; mid-December has no DST transitions.
        let now = glib::DateTime::new(&glib::TimeZone::utc(), 2026, 12, 16, 18, 0, 0.0)
            .unwrap()
            .to_unix();
        let now_local = glib::DateTime::from_unix_local(now).unwrap();
        let today = history::today_start(&now_local);
        let yesterday = history::today_start(&now_local.add_days(-1).unwrap());
        let recent = vec![
            history::RecentSession {
                name: "Deadlock".to_string(),
                app_id: Some(1422450),
                start: today + 3600,
                end: today + 3600 + 7980,
            },
            history::RecentSession {
                name: "Other".to_string(),
                app_id: None,
                start: yesterday + 21 * 3600,
                end: yesterday + 21 * 3600 + 60,
            },
        ];
        let rows = stats_sessions(&recent, Some(("Deadlock", Some(1422450))), &now_local);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "Deadlock");
        assert_eq!(rows[0].duration, "2h 13m");
        assert_eq!(rows[0].when, "Today 01:00");
        assert!(rows[0].current, "app id match marks current");
        assert_eq!(rows[1].duration, "1m");
        assert_eq!(rows[1].when, "Yesterday 21:00");
        assert!(!rows[1].current);
        // No game running: nothing marked.
        let rows = stats_sessions(&recent, None, &now_local);
        assert!(rows.iter().all(|r| !r.current));
    }

    #[test]
    fn stats_sessions_marks_only_the_newest_session_of_the_running_game() {
        let now = glib::DateTime::new(&glib::TimeZone::utc(), 2026, 12, 16, 18, 0, 0.0)
            .unwrap()
            .to_unix();
        let now_local = glib::DateTime::from_unix_local(now).unwrap();
        let today = history::today_start(&now_local);
        let yesterday = history::today_start(&now_local.add_days(-1).unwrap());
        // Same game played yesterday and again now: only the running (newest)
        // session may be highlighted.
        let recent = vec![
            history::RecentSession {
                name: "Deadlock".to_string(),
                app_id: Some(1422450),
                start: today + 3600,
                end: today + 7200,
            },
            history::RecentSession {
                name: "Deadlock".to_string(),
                app_id: Some(1422450),
                start: yesterday + 3600,
                end: yesterday + 7200,
            },
        ];
        let rows = stats_sessions(&recent, Some(("Deadlock", Some(1422450))), &now_local);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].current, "the newest matching session is current");
        assert!(!rows[1].current, "older sessions of the same game are not");
    }

    #[test]
    fn stats_games_marks_only_the_running_game() {
        let totals = vec![
            history::GameTotal {
                name: "Deadlock".to_string(),
                app_id: Some(1422450),
                today: 1800,
                week: 7200,
                total: 219600,
            },
            history::GameTotal {
                name: "Other".to_string(),
                app_id: None,
                today: 60,
                week: 60,
                total: 60,
            },
        ];
        let games = stats_games(&totals, Some(("Deadlock", Some(1422450))));
        assert_eq!(games.len(), 2);
        assert!(games[0].current, "app id match marks current");
        assert!(!games[1].current);
        assert_eq!(games[0].today, "30m");
        assert_eq!(games[0].week, "2h 0m");
        assert_eq!(games[0].total, "61h 0m");
        // A name-only game matches by name when both have no app id.
        let games = stats_games(&totals, Some(("Other", None)));
        assert!(!games[0].current);
        assert!(games[1].current);
        // No game running: nothing marked.
        let games = stats_games(&totals, None);
        assert!(games.iter().all(|g| !g.current));
        // An app id never matches a name-only game.
        let games = stats_games(&totals, Some(("Other", Some(999))));
        assert!(games.iter().all(|g| !g.current));
    }

    #[test]
    fn stats_view_height_matches_css() {
        // empty history, no recent, no system rows: pad+head+margin + section + empty line
        assert_eq!(stats_view_height(0, 0, 0, true), 42 + 20 + 20);
        // 2 games + 5 system rows, no recent: 42 + 20 + 2*36 + 20 + 5*18 = 244
        assert_eq!(stats_view_height(2, 5, 0, false), 244);
        // 1 game, no system rows, no recent: 42 + 20 + 36
        assert_eq!(stats_view_height(1, 0, 0, false), 98);
        // empty history + 2 recent rows: 42 + 20 + 20 + 20 + 2*36 = 174
        assert_eq!(stats_view_height(0, 0, 2, true), 174);
        // 1 game + 3 recent + 2 system rows: 42 + 20 + 36 + 20 + 3*36 + 20 + 2*18 = 282
        assert_eq!(stats_view_height(1, 2, 3, false), 282);
        // capped, not unbounded
        assert_eq!(stats_view_height(1000, 1000, 1000, false), 480);
    }

    #[test]
    fn stats_html_is_self_contained() {
        let html = include_str!("../data/stats.html");
        assert!(html.contains(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'\">"
        ));
        assert!(html.contains("No play history yet"));
        assert!(html.contains("Recent sessions"));
        assert!(!html.contains("http://"));
        assert!(!html.contains("https://"));
        assert!(!html.contains("innerHTML"));
        assert!(html.contains("<html lang=\"en\">"));
        // The box background alpha scales with the pushed opacity, and rows
        // past the 480 px view cap scroll inside #list.
        assert!(html.contains("data.opacity"));
        assert!(html.contains("overflow-y: auto"));
    }

    #[test]
    fn stats_html_renders_system_before_recent_sessions() {
        let html = include_str!("../data/stats.html");
        // Recent sessions render last, so past the 480 px view cap their
        // rows are the ones that scroll out of view, not the system rows.
        let system = html.find("section('System')").expect("system section");
        let recent = html
            .find("section('Recent sessions')")
            .expect("recent section");
        assert!(system < recent, "system section renders first");
    }

    #[test]
    fn notes_update_script_pushes_text_and_escapes() {
        let data = NotesData {
            text: "rush B </script> \"quoted\" \\ back\nline2".to_string(),
            opacity: 0.8,
            pinned: true,
            save_ok: true,
            read_only: false,
        };
        let script = notes_update_script(&data);
        let json = script
            .strip_prefix("window.notes && window.notes.update(")
            .and_then(|s| s.strip_suffix(");"))
            .expect("script wrapper");
        let back: serde_json::Value = serde_json::from_str(json).expect("valid JSON");
        assert_eq!(back["text"], "rush B </script> \"quoted\" \\ back\nline2");
        assert_eq!(back["opacity"], 0.8);
        assert_eq!(back["pinned"], true);
        assert_eq!(back["save_ok"], true);
        assert_eq!(back["read_only"], false);
    }

    #[test]
    fn notes_html_is_self_contained() {
        let html = include_str!("../data/notes.html");
        assert!(html.contains(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'\">"
        ));
        assert!(html.contains("<textarea"));
        assert!(html.contains("aria-labelledby=\"notes-label\""));
        assert!(!html.contains("http://"));
        assert!(!html.contains("https://"));
        assert!(!html.contains("innerHTML"));
        // Edits go back to Rust through the script message handler, and the
        // box background alpha scales with the pushed opacity.
        assert!(html.contains("messageHandlers.notes"));
        assert!(html.contains("data.opacity"));
        // The page must not overwrite the textarea while the user types in it.
        assert!(html.contains("activeElement"));
        // The save state drives the hint, and only an unloadable file
        // (read_only) makes the textarea read-only — a dropped over-cap
        // edit must not, or the panel could never be edited again.
        assert!(html.contains("data.save_ok"));
        assert!(html.contains("data.read_only"));
        assert!(html.contains("readOnly"));
    }

    #[test]
    fn notes_page_defines_the_blur_rust_calls_on_open() {
        // Reopening the panel blurs the textarea before the push; a page
        // without blur() would keep the stale focused text (the script's
        // `&&` guard would turn the call into a silent no-op).
        let html = include_str!("../data/notes.html");
        assert!(NOTES_BLUR_SCRIPT.contains("window.notes.blur()"));
        assert!(html.contains("blur: function () {\n    ta.blur();"));
    }

    #[test]
    fn timers_html_is_self_contained() {
        let html = include_str!("../data/timers.html");
        assert!(html.contains(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'\">"
        ));
        assert!(!html.contains("http://"));
        assert!(!html.contains("https://"));
        assert!(!html.contains("innerHTML"));
        assert!(html.contains("messageHandlers.timers"));
        assert!(html.contains("data.save_ok"));
        assert!(html.contains("data.opacity"));
        // Rows past the view's height cap scroll inside #list.
        assert!(html.contains("overflow-y: auto"));
    }

    #[test]
    fn timers_view_height_matches_css() {
        // The HUD: 20 px padding + 22 px per timer in use.
        assert_eq!(timers_view_height(true, 2), 64);
        // The panel: padding + 22 px header + 4 rows of 28 px + 34 px form.
        assert_eq!(timers_view_height(false, 4), 188);
        // capped, not unbounded
        assert_eq!(timers_view_height(true, 1000), 480);
        assert_eq!(timers_view_height(false, 1000), 480);
    }

    /// Runs the real script of a page on a stand-in for the page: elements that
    /// only remember what they get, and a clock the test sets.
    fn run_page(html: &str) -> webkit6::javascriptcore::Context {
        let (_, script) = html.split_once("<script>").unwrap();
        let (script, _) = script.split_once("</script>").unwrap();
        let page = webkit6::javascriptcore::Context::new();
        page.evaluate(
            "var window = globalThis, now = 0, nodes = {}, posted = [];
            var performance = { now: function () { return now; } };
            function setTimeout() { return 1; }
            function clearTimeout() {}
            var webkit = { messageHandlers: { guides: {
              postMessage: function (text) { posted.push(text); } } } };
            function node(tag) {
              var text = '', n = { tag: tag, style: {}, children: [], remove: function () {} };
              n.append = n.appendChild = function (child) { n.children.push(child); };
              n.addEventListener = n.setAttribute = function (name, value) { n[name] = value; };
              Object.defineProperty(n, 'textContent', {
                get: function () { return text; },
                set: function (t) { text = t; n.children = []; n.scrollTop = 0; } });
              return n;
            }
            var document = { body: node(), createElement: node, createDocumentFragment: node,
              getElementById: function (id) { return nodes[id] = nodes[id] || node(); } };",
        );
        page.evaluate(script);
        assert!(page.exception().is_none(), "{:?}", page.exception());
        page
    }

    #[test]
    fn timers_page_works_out_the_digits() {
        let page = run_page(include_str!("../data/timers.html"));
        // One push at boot time `boot`, run by the page at its own time `at`.
        let push = |boot: i64, at: i64, rows: Vec<timers::Row>| {
            page.evaluate(&format!("now = {at};"));
            page.evaluate(&page_script(
                "timers",
                &TimersData {
                    now: boot,
                    rows,
                    compact: false,
                    opacity: 1.0,
                    pinned: false,
                    save_ok: true,
                },
            ));
            assert!(page.exception().is_none(), "{:?}", page.exception());
        };
        let digits = |id: u32, at: i64| {
            let js = format!("now = {at}; draw(); rows[{id}].time.textContent");
            page.evaluate(&js).unwrap().to_str().to_string()
        };
        let row = |id: u32, state: timers::State, ms: i64, zero: Option<i64>| timers::Row {
            id,
            name: "</script> \"Boss\" \\".to_string(),
            down: id != 0,
            state,
            ms,
            zero,
        };
        use timers::State::*;
        // The PC is up for 900 s, the page for 1 s: a countdown with 5 minutes
        // left, one that is over, a paused one, and the stopwatch at 1:01:05.
        let rows = || {
            vec![
                row(0, Running, 0, Some(900_000 - 3_665_000)),
                row(1, Running, 0, Some(900_000 + 300_000)),
                row(2, Ended, 0, None),
                row(3, Paused, 61_000, None),
            ]
        };
        push(900_000, 1000, rows());
        for (id, text) in [(0, "1:01:05"), (1, "5:00"), (2, "0:00"), (3, "1:01")] {
            assert_eq!(digits(id, 1000), text, "timer {id}");
        }
        // The page counts on by itself: a countdown rounds up, so that 0:00
        // means it is over, and the stopwatch rounds down.
        assert_eq!(digits(1, 1999), "5:00");
        assert_eq!(digits(1, 2000), "4:59");
        assert_eq!(digits(0, 1999), "1:01:05");
        assert_eq!(digits(0, 2000), "1:01:06");
        assert_eq!(digits(1, 301_000 - 1), "0:01");
        assert_eq!(digits(1, 400_000), "0:00");
        // The page got this push half a second late: nothing jumps back.
        push(901_000, 2500, rows());
        assert_eq!(digits(1, 2500), "4:59");
        // The PC sleeps for two minutes. The page's clock stood still.
        push(1_022_500, 3500, rows());
        assert_eq!(digits(1, 3500), "2:58");
        assert_eq!(
            page.evaluate("rows[1].name.textContent").unwrap().to_str(),
            "</script> \"Boss\" \\"
        );
    }

    #[test]
    fn guides_html_is_self_contained() {
        let html = include_str!("../data/guides.html");
        assert!(html.contains(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'\">"
        ));
        assert!(!html.contains("http://"));
        assert!(!html.contains("https://"));
        // A guide must never become part of the page.
        for way_in in [
            "innerHTML",
            "outerHTML",
            "insertAdjacentHTML",
            "document.write",
        ] {
            assert!(!html.contains(way_in), "{way_in}");
        }
        assert!(html.contains("data.opacity"));
    }

    #[test]
    fn guides_page_shows_plain_text_and_keeps_its_place() {
        let page = run_page(include_str!("../data/guides.html"));
        let js = |script: &str| {
            let value = page.evaluate(script).unwrap().to_str().to_string();
            assert!(page.exception().is_none(), "{:?}", page.exception());
            value
        };
        let push = |current: &str, text: &str, clickable: bool| {
            let owned =
                |list: &[&str]| -> Vec<String> { list.iter().map(|s| s.to_string()).collect() };
            js(&page_script(
                "guides",
                &GuidesData {
                    shown: guides::Shown {
                        names: owned(&["Deadlock/Haze v1.2.md", "tips.md"]),
                        current: current.to_string(),
                        blocks: vec![("h1", owned(&["Haze"])), ("", owned(&["Buy ", text, "."]))],
                    },
                    clickable,
                    key: "Shift+F2".to_string(),
                    left: false,
                    opacity: 1.0,
                    pinned: false,
                },
            ));
        };
        let on_page = "JSON.stringify(nodes.text.children[0].children.map(function (div) {
            return [div.tag, div.className, div.children.map(function (piece) {
              return [piece.tag, piece.textContent]; })]; }))";
        let hostile = "</script><img src=x onerror=alert(1)> \\u003c \"'";
        push("Deadlock/Haze v1.2.md", hostile, false);
        let expected = serde_json::json!([
            ["div", "h1", [["span", "Haze"]]],
            ["div", "", [["span", "Buy "], ["b", hostile], ["span", "."]]],
        ]);
        assert_eq!(js(on_page), expected.to_string());
        assert_eq!(js("nodes.name.textContent"), "Haze v1.2");
        assert_eq!(js("nodes.hint.textContent"), "Shift+F2 to scroll or switch");
        assert_eq!(js("nodes.nav.hidden"), "true");

        // With the mouse there is a list, and a click asks Rust for the guide.
        push("Deadlock/Haze v1.2.md", hostile, true);
        assert_eq!(js("nodes.nav.hidden + nodes.hint.textContent"), "false");
        js("nodes.nav.children[1].click()");
        assert_eq!(js("posted.join()"), "tips.md");

        // Each guide keeps its place, also when its file changes.
        js("nodes.text.scrollTop = 500");
        push("Deadlock/Haze v1.2.md", "Toxic Bullets", true);
        assert_eq!(js("nodes.text.scrollTop"), "500");
        push("tips.md", "", true);
        assert_eq!(js("nodes.text.scrollTop"), "0");
        push("Deadlock/Haze v1.2.md", "Toxic Bullets", true);
        assert_eq!(js("nodes.text.scrollTop"), "500");

        // No key for the mouse: no hint about one.
        js("window.guides.update({ names: ['a.md'], current: 'a.md', blocks: [], key: '' })");
        assert_eq!(js("nodes.hint.textContent"), "");
    }

    #[test]
    fn a_page_opens_nothing_but_itself() {
        use webkit6::PolicyDecisionType::*;
        for page in ["about:blank", USER_PAGE] {
            let place = format!("{page}#top");
            assert!(may_open(page, false, NavigationAction, Some(page)));
            assert!(!may_open(page, true, NavigationAction, Some(page)));
            for loaded in [false, true] {
                assert!(may_open(page, loaded, NavigationAction, Some(&place)));
                assert!(!may_open(page, loaded, NewWindowAction, Some(&place)));
            }
            assert!(!may_open(page, false, NewWindowAction, Some(page)));
            for uri in [
                "",
                "http://127.0.0.1/",
                "https://example.org/#about:blank",
                "file:///etc/passwd",
                "steam://run/1",
                "data:text/html,x",
                "blob:glasspane://panel/1",
                "about:srcdoc",
                "glasspane://panel/other.html",
                "glasspane://panel/index.html.exe",
                "glasspane://panel/index.html?q=1",
                "glasspane://elsewhere/index.html",
            ] {
                assert!(!may_open(page, false, NavigationAction, Some(uri)), "{uri}");
            }
            assert!(!may_open(page, false, NavigationAction, None));
        }
    }

    #[test]
    fn the_users_pages_load_from_their_folder_only() {
        for rule in USER_RULES.split("; ") {
            let mut words = rule.split_whitespace();
            let kind = words.next().unwrap();
            for source in words {
                // `data:` holds the whole picture or font itself.
                let own = ["'none'", "'self'", "'unsafe-inline'"].contains(&source);
                let picture = source == "data:" && ["img-src", "font-src"].contains(&kind);
                let sandbox = kind == "sandbox" && source == "allow-scripts";
                assert!(own || picture || sandbox, "{rule}");
            }
        }
        // Everything that is not named, and workers, which start without rules.
        assert!(USER_RULES.starts_with("default-src 'none';"));
        assert!(USER_RULES.contains("; worker-src 'none';"));
    }

    #[test]
    fn user_panels_cannot_reach_into_frames() {
        let sandbox: Vec<_> = USER_RULES
            .split("; ")
            .filter(|rule| rule.starts_with("sandbox"))
            .collect();
        assert_eq!(sandbox, ["sandbox allow-scripts"]);
    }

    fn user_data() -> UserData {
        UserData {
            game: Some("</script> \"Boss\" \\".to_string()),
            session: Some(3 * 60 * 60 + 5 * 60 + 59),
            today: Some(0),
            week: None,
            gear: Some(vec![("Headset".to_string(), "75%".to_string())]),
            opacity: 0.6,
        }
    }

    #[test]
    fn the_users_pages_get_what_the_how_to_says() {
        let how_to = include_str!("../docs/your-own-panels.md");
        let data = serde_json::to_value(user_data()).unwrap();
        let keys: Vec<&String> = data.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            ["game", "gear", "opacity", "session", "today", "week"]
        );
        for key in keys {
            assert!(how_to.contains(&format!("| `data.{key}` |")), "{key}");
        }
    }

    #[test]
    fn the_example_panel_works() {
        let page = run_page(include_str!("../examples/panels/break-clock/index.html"));
        let js = |script: &str| {
            let value = page.evaluate(script).unwrap().to_str().to_string();
            assert!(page.exception().is_none(), "{:?}", page.exception());
            value
        };
        let text = "nodes.game.textContent + '|' + nodes.time.textContent";
        js(&user_script(&user_data()));
        assert_eq!(js(text), "</script> \"Boss\" \\|3h 5m");
        assert_eq!(js("document.body.className"), "late");
        assert_eq!(js("nodes.box.style.background"), "rgba(20, 20, 28, 0.6)");
        // Without a game.
        js(&user_script(&UserData {
            game: None,
            session: None,
            ..user_data()
        }));
        assert_eq!(js(text), "No game|–");
        assert_eq!(js("document.body.className"), "");
        // A page needs no `update`.
        js("update = undefined");
        js(&user_script(&user_data()));

        // What runs in every page: it asks for the data again and again.
        js(
            "var handlers = {}, wait, shown = document.documentElement = node();
            function MutationObserver(callback) { this.observe = () => handlers.scripts = callback; }
            function addEventListener(name, handler) { handlers[name] = handler; }
            setTimeout = function (run, ms) { wait = [run, ms]; };",
        );
        js(USER_START);
        // A credentialed request would reject the panel's wildcard CORS header.
        js("function external(tagName, mode) {
                var script = node(tagName);
                script.tagName = tagName;
                if (tagName === 'SCRIPT') script.src = 'a.js';
                script.crossorigin = mode;
                script.getAttribute = function (name) { return this[name]; };
                script.hasAttribute = function (name) { return name === 'href'; };
                handlers.scripts([{ addedNodes: [script] }]);
                return script.crossorigin;
            }");
        assert_eq!(js("external('SCRIPT')"), "anonymous");
        assert_eq!(js("external('SCRIPT', 'use-credentials')"), "anonymous");
        assert_eq!(js("external('script')"), "anonymous");
        js("handlers.load()");
        let data = format!("glasspane://panel{USER_DATA}?");
        assert_eq!(js("shown.children[0].crossOrigin"), "anonymous");
        assert!(js("shown.children[0].src").starts_with(&data));
        js("shown.children = []; wait[0]()");
        assert_eq!(js("shown.children[0].tag + wait[1]"), "script2000");
        // And it shows a mistake in the page there.
        js("handlers.error({ message: 'Oh', filename: 'glasspane://panel/a.js', lineno: 7 })");
        assert_eq!(js("shown.children[1].textContent"), "Oh (a.js, line 7)");
    }

    #[test]
    fn the_biggest_process_can_be_a_grandchild() {
        // `tail` keeps the 64 MB, because nobody takes them.
        let mut parent = std::process::Command::new("sh")
            .args([
                "-c",
                "(head -c 64M /dev/zero | tail -c 64M | sleep 9) & wait",
            ])
            .spawn()
            .unwrap();
        let found = (0..80).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            biggest(parent.id()) >= 64
        });
        parent.kill().unwrap();
        parent.wait().unwrap();
        assert!(found);
        assert_eq!(biggest(parent.id()), 0);
    }

    #[test]
    fn the_graphics_driver_tells_what_a_process_holds() {
        let amd = "pos:\t0\nflags:\t02100002\ndrm-driver:\tamdgpu\ndrm-client-id:\t97483\n\
            drm-pdev:\t0000:03:00.0\ndrm-total-cpu:\t0\ndrm-shared-cpu:\t0\n\
            drm-total-gtt:\t24592 KiB\ndrm-resident-gtt:\t24592 KiB\ndrm-total-vram:\t57 MiB\n\
            drm-shared-vram:\t2080 KiB\ndrm-memory-vram:\t57 MiB\ndrm-total-gds:\t12\n";
        let bytes = 24592 * 1024 + 57 * 1024 * 1024 + 12;
        assert_eq!(card_client(amd), Some((97483, bytes)));

        // Linux's xe_drm_client.c example, including a clock for each engine.
        let xe = "drm-driver:\txe\ndrm-client-id:\t3\ndrm-total-gtt:\t192 KiB\n\
            drm-total-vram0:\t23992 KiB\ndrm-total-cycles-rcs:\t7655183225\n\
            drm-total-cycles-bcs:\t7655183225\ndrm-total-cycles-vcs:\t7655183225\n\
            drm-total-cycles-vecs:\t7655183225\ndrm-total-cycles-ccs:\t7655183225\n";
        assert_eq!(card_client(xe), Some((3, (192 + 23992) * 1024)));

        let amd_612 = "drm-driver:\tamdgpu\ndrm-client-id:\t4\ndrm-memory-vram:\t1300 MiB\n\
            drm-memory-gtt:\t2048 KiB\n";
        assert_eq!(card_client(amd_612), Some((4, 1302 << 20)));
        // A reported zero is still a total.
        let zero = "drm-client-id:\t5\ndrm-memory-vram:\t1 MiB\ndrm-total-vram:\t0\n";
        assert_eq!(card_client(zero), Some((5, 0)));

        // Any other file that is open.
        assert_eq!(card_client("pos:\t0\nflags:\t02\nno colon\n"), None);
        // This process draws nothing.
        assert_eq!(on_card(std::process::id()), 0);
    }
}
