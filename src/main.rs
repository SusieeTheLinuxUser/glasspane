//! Glasspane: a click-through overlay on the Wayland `overlay` layer.
//! Global shortcuts (XDG GlobalShortcuts portal): Shift+F2 toggles an interactive
//! panel, Shift+F3 pins/unpins a click-through HUD, and Shift+F4 to Shift+F7 show
//! or hide the stats, notes, timers and guides panels.

/// std's `eprintln!` panics when it cannot print, say because the terminal that
/// started us is closed. That would end the overlay before everything is saved,
/// so in this crate the message is dropped instead. The modules only get this
/// one while it stands above the `mod` lines.
macro_rules! eprintln {
    ($($arg:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}

mod config;
mod game;
mod gear;
mod guides;
mod history;
mod notes;
mod panels;
mod sysinfo;
mod timers;
mod web;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::pin::pin;
use std::rc::Rc;
use std::time::Duration;

use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut, Shortcut};
use config::HudPosition;
use futures_util::StreamExt;
use gdk::prelude::DisplayExt;
use gtk4::{self as gtk, cairo, gdk, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use webkit6::prelude::*;

const APP_ID: &str = "io.github.SusieeTheLinuxUser.Glasspane";
const SHORTCUT_ID: &str = "toggle";
const DEFAULT_TRIGGER: &str = "SHIFT+F2";
const PIN_SHORTCUT_ID: &str = "pin";
const PIN_TRIGGER: &str = "SHIFT+F3";
const STATS_SHORTCUT_ID: &str = "stats";
const STATS_TRIGGER: &str = "SHIFT+F4";
const NOTES_SHORTCUT_ID: &str = "notes";
const NOTES_TRIGGER: &str = "SHIFT+F5";
const TIMERS_SHORTCUT_ID: &str = "timers";
const TIMERS_TRIGGER: &str = "SHIFT+F6";
const GUIDES_SHORTCUT_ID: &str = "guides";
const GUIDES_TRIGGER: &str = "SHIFT+F7";
/// Between the panels and the edges of the screen.
const MARGIN: i32 = 48;

/// The native panel CSS with the HUD opacity from config folded into the
/// background alphas (the HTML pages scale their box alpha the same way).
fn css_for(opacity: f64) -> String {
    format!(
        "
window {{ background: transparent; }}
window.interactive {{ background: rgba(0, 0, 0, {}); }}
.panel {{
  background: rgba(20, 20, 28, {});
  color: #f2f2f7;
  border-radius: 12px;
  padding: 14px 22px;
  font-size: 16px;
}}
.pinned .panel {{ background: rgba(20, 20, 28, {}); }}
.panel .title {{ font-weight: bold; font-size: 20px; }}
.panel .dim {{ opacity: 0.75; font-size: 15px; }}
.cue {{
  background: #ffb84d;
  color: #14141c;
  border-radius: 12px;
  margin-bottom: 10px;
  padding: 12px 22px;
  font-weight: bold;
  font-size: 22px;
  animation: cue 600ms ease-in-out 9 alternate;
}}
@keyframes cue {{ from {{ opacity: 0.3; }} }}
.below:not(:first-child) {{ margin-top: 10px; }}
.above:not(:last-child) {{ margin-bottom: 10px; }}
",
        0.35 * opacity,
        0.88 * opacity,
        0.6 * opacity,
    )
}

/// Places a column of panels inside the full-size window: the one with the HUD per
/// the configured `[hud] position` (the window keeps all four edges anchored).
fn apply_position(column: &gtk::Box, position: HudPosition) {
    use HudPosition::*;
    let (halign, valign, top, bottom, start, end) = match position {
        TopCenter => (gtk::Align::Center, gtk::Align::Start, MARGIN, 0, 0, 0),
        TopLeft => (gtk::Align::Start, gtk::Align::Start, MARGIN, 0, MARGIN, 0),
        TopRight => (gtk::Align::End, gtk::Align::Start, MARGIN, 0, 0, MARGIN),
        BottomCenter => (gtk::Align::Center, gtk::Align::End, 0, MARGIN, 0, 0),
        BottomLeft => (gtk::Align::Start, gtk::Align::End, 0, MARGIN, MARGIN, 0),
        BottomRight => (gtk::Align::End, gtk::Align::End, 0, MARGIN, 0, MARGIN),
    };
    column.set_halign(halign);
    column.set_valign(valign);
    column.set_margin_top(top);
    column.set_margin_bottom(bottom);
    column.set_margin_start(start);
    column.set_margin_end(end);
}

/// Where the HUD's column stands when it is too tall for the screen. GTK would
/// cut off the top of a column at the bottom, and with it the info box and the
/// list of the user's panels. So the top of `stack`, which holds the HUD, stays.
fn hud_area(
    column: &gtk::Box,
    stack: &gtk::Box,
    width: i32,
    height: i32,
) -> Option<gdk::Rectangle> {
    let (min, natural) = column.preferred_size();
    if column.valign() != gtk::Align::End || min.height() <= height {
        return None;
    }
    let bottom = height.max(stack.preferred_size().0.height() + MARGIN);
    let wide = natural.width().min(width).max(min.width());
    let x = match column.halign() {
        gtk::Align::Start => 0,
        gtk::Align::End => width - wide,
        _ => (width - wide) / 2,
    };
    Some(gdk::Rectangle::new(
        x,
        bottom - min.height(),
        wide,
        min.height(),
    ))
}

/// Where the guides stand on a screen of this size: at the side, in the room
/// the HUD leaves there. They must not reach over it, because a WebView takes
/// the clicks on its transparent parts too.
fn guides_area(width: i32, height: i32, hud: HudPosition) -> gdk::Rectangle {
    use HudPosition::*;
    const GAP: i32 = 10;
    let free = width - web::HUD_WIDTH - 2 * MARGIN;
    let room = match hud {
        TopCenter | BottomCenter => free / 2,
        TopLeft | TopRight | BottomLeft | BottomRight => free,
    };
    // 620: the 80 characters of an old FAQ.
    let wide = (room - GAP).clamp(200, 620);
    let x = match hud {
        TopRight | BottomRight => MARGIN,
        _ => width - MARGIN - wide,
    };
    gdk::Rectangle::new(x, MARGIN, wide, height - 2 * MARGIN)
}

fn main() -> glib::ExitCode {
    // `glasspane --status`: report detection, play totals and gear state and
    // exit before GTK starts, so scripts and panels can use it headless.
    if std::env::args().nth(1).as_deref() == Some("--status") {
        let now = unix_now();
        let text = status_text(
            game::detect(),
            &history::History::open_default(),
            now,
            &local_date_time(now),
            gear::read_default().is_some(),
        );
        print!("{text}");
        return glib::ExitCode::SUCCESS;
    }
    let app = gtk::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build);
    app.run()
}

/// The `--status` output: one `key: value` per line. Reads only — the history
/// is loaded, never saved, so --status never mutates sessions.jsonl.
fn status_text(
    detected: Option<game::Game>,
    history: &history::History,
    now: i64,
    now_local: &glib::DateTime,
    rig_hub: bool,
) -> String {
    let mut out = String::new();
    match detected {
        None => out.push_str("game: none\n"),
        Some(g) => {
            out.push_str("game: ");
            out.push_str(&g.name);
            if let Some(app) = g.app_id {
                out.push_str(&format!(" (app {app})"));
            }
            out.push('\n');
            let today =
                history.total_between(&g.name, g.app_id, history::today_start(now_local), now);
            let week =
                history.total_between(&g.name, g.app_id, history::week_start(now_local), now);
            let total = history.total_between(&g.name, g.app_id, i64::MIN, now);
            out.push_str(&format!(
                "session: {}\n",
                game::format_elapsed(g.elapsed_secs)
            ));
            out.push_str(&format!(
                "today: {}\n",
                game::format_elapsed(today.max(0) as u64)
            ));
            out.push_str(&format!(
                "this week: {}\n",
                game::format_elapsed(week.max(0) as u64)
            ));
            out.push_str(&format!(
                "total: {}\n",
                game::format_elapsed(total.max(0) as u64)
            ));
        }
    }
    out.push_str(&format!(
        "rig-hub: {}\n",
        if rig_hub { "running" } else { "not running" }
    ));
    out
}

struct Overlay {
    window: gtk::ApplicationWindow,
    /// "Time's up", one label per countdown that ended, above the panel. It
    /// stays until the user clears it: behind a lock screen nobody sees it.
    /// Native and not inside `panel`, so it needs no page and no open panel.
    cue: gtk::Box,
    panel: gtk::Box,
    /// Native fallback box (the "panel" css class lives here now).
    native: gtk::Box,
    /// HTML info box; hidden until its page finished loading.
    web_view: webkit6::WebView,
    icon: gtk::Image,
    title: gtk::Label,
    session: gtk::Label,
    totals: gtk::Label,
    /// App id whose icon is currently loaded in `icon` (None = not loaded).
    icon_app: Cell<Option<u32>>,
    /// Icon of `icon_app` as a data: URI for the HTML panel.
    icon_uri: RefCell<Option<String>>,
    /// The HTML panel finished loading and is usable.
    web_ready: Cell<bool>,
    /// The HTML panel failed for good (load error or web process died).
    web_failed: Cell<bool>,
    /// Gear panel (Rig Hub status) webview; hidden until its page finished loading.
    gear_view: webkit6::WebView,
    /// The gear page finished loading and is usable.
    gear_ready: Cell<bool>,
    /// The gear page failed for good; the panel is hidden for the rest of the run.
    gear_failed: Cell<bool>,
    /// Last gear payload pushed to the page, to skip no-change pushes.
    gear_last: RefCell<Option<String>>,
    /// Current gear view height, so the view is only resized when rows change.
    gear_height: Cell<i32>,
    /// Stats panel (per-game totals + system info) webview; hidden until its
    /// page finished loading.
    stats_view: webkit6::WebView,
    /// The stats page finished loading and is usable.
    stats_ready: Cell<bool>,
    /// The stats page failed for good; the panel is hidden for the rest of the run.
    stats_failed: Cell<bool>,
    /// Last stats payload pushed to the page, to skip no-change pushes.
    stats_last: RefCell<Option<String>>,
    /// Current stats view height, so the view is only resized when rows change.
    stats_height: Cell<i32>,
    /// Notes panel (editable text) webview; hidden until its page finished loading.
    notes_view: webkit6::WebView,
    /// The notes page finished loading and is usable.
    notes_ready: Cell<bool>,
    /// The notes page failed for good; the panel is hidden for the rest of the run.
    notes_failed: Cell<bool>,
    /// Last notes payload pushed to the page, to skip no-change pushes (a
    /// push would reset the textarea's cursor while the user types).
    notes_last: RefCell<Option<String>>,
    /// Timers panel (stopwatch and countdowns), loaded on first use.
    timers_page: Rc<web::Page>,
    /// Guides panel beside the HUD, not inside `panel`; loaded on first use.
    guides_page: Rc<web::Page>,
    /// Interactive: panel shown, dimmed, whole surface takes clicks and keys.
    interactive: Cell<bool>,
    /// Pinned: panel shown but still click-through (never takes clicks or keys).
    pinned: Cell<bool>,
    /// Stats panel shown (own toggle, not persisted, never takes input).
    stats: Cell<bool>,
    /// Notes panel shown (own toggle, not persisted). Unlike stats it takes
    /// clicks and keys, so the textarea can be edited; Escape closes it.
    notes: Cell<bool>,
    /// The notes text, edited from the panel and saved every 30 s and on exit.
    notes_store: RefCell<notes::Notes>,
    /// Timers panel open (own toggle, not persisted). Takes clicks and keys
    /// like notes; Escape closes it. While it is closed the timers in use
    /// still show, without controls, wherever the panel shows.
    timers: Cell<bool>,
    timers_store: RefCell<timers::Timers>,
    /// The timers shortcut as the user knows it, for the cue ("Shift+F6");
    /// empty while it has no key.
    timers_key: RefCell<String>,
    /// Guides panel shown (own toggle, not persisted). Never takes input: in
    /// interactive mode the mouse reaches it like everything else.
    guides: Cell<bool>,
    /// The guide picked in the panel, as the page names it.
    guide: RefCell<String>,
    /// The game whose guides show. It stays when the game is gone, so that a
    /// missed scan does not close the guide somebody is reading.
    guides_game: RefCell<String>,
    /// The guides panel stands at the left edge, away from a HUD at the right.
    guides_left: bool,
    /// The interactive mode shortcut, for the hint in the guides panel; empty
    /// while it has no key.
    interactive_key: RefCell<String>,
    /// "Your panels": the user's own ones, for the mouse in interactive mode.
    user_list: gtk::ScrolledWindow,
    /// In `user_list`: a title and a switch for each of them.
    user_switches: gtk::Box,
    /// Where they show: a column for every position.
    user_columns: [(HudPosition, gtk::Box); 6],
    /// Those that are switched on, by folder. Not persisted, and like the
    /// guides they never ask for input.
    user_panels: RefCell<HashMap<PathBuf, Rc<web::UserPanel>>>,
    /// HUD opacity from `[hud] opacity` (constant for the run).
    opacity: f64,
    /// Play history, updated on every detection and saved every 30 s.
    history: RefCell<history::History>,
}

impl Overlay {
    /// Derives everything from the flags: panel visible = interactive || pinned
    /// || stats || notes || timers; dimming + keyboard grab + full input region
    /// = interactive || notes || timers (the notes textarea and the form for a
    /// new countdown must be typeable). The guides and the user's own panels
    /// show beside the panel.
    fn apply(&self) {
        let takes_input = self.takes_input();
        let pinned = self.pinned.get();
        let stats = self.stats.get();
        let notes = self.notes.get();
        if takes_input || pinned || stats || self.guides.get() || self.user_panels_open() {
            self.refresh();
        }
        if takes_input {
            self.window.add_css_class("interactive");
        } else {
            self.window.remove_css_class("interactive");
        }
        if self.pinned_hud() {
            self.window.add_css_class("pinned");
        } else {
            self.window.remove_css_class("pinned");
        }
        // Off the screen first when input is given back: that is what makes
        // KWin return the keyboard to the game.
        if !takes_input && self.window.keyboard_mode() != KeyboardMode::None {
            self.window.set_visible(false);
        }
        self.panel.set_visible(takes_input || pinned || stats);
        self.user_list
            .set_visible(self.interactive.get() && self.user_switches.first_child().is_some());
        // The stats and notes views follow their own toggles even while the
        // parent panel stays visible through pinned/interactive; they only
        // show once their page loaded and did not fail for good.
        self.stats_view
            .set_visible(stats && self.stats_ready.get() && !self.stats_failed.get());
        self.notes_view
            .set_visible(notes && self.notes_ready.get() && !self.notes_failed.get());
        self.timers_page.view.set_visible(self.timers_shown());
        self.guides_page
            .view
            .set_visible(self.guides.get() && self.guides_page.ready());
        self.window.set_keyboard_mode(if takes_input {
            KeyboardMode::Exclusive
        } else {
            KeyboardMode::None
        });
        set_input_region(&self.window, takes_input);
        self.update_window();
    }

    /// `apply()` only queues hiding the window. Flush so KWin gets that
    /// before a notes save can stall the main loop and keep the keyboard.
    fn give_input_back(&self) {
        self.apply();
        gtk4::prelude::WidgetExt::display(&self.window).flush();
    }

    /// Keeps the window on screen only while there is something to see. Left
    /// up, it would lie over the game for nothing, and GTK skips a frame with
    /// nothing to draw: the closed panel would stay visible and keep the input.
    fn update_window(&self) {
        self.window.set_visible(
            self.panel.get_visible()
                || self.guides_page.view.get_visible()
                || self.user_panels_open()
                || self.cue.first_child().is_some(),
        );
    }

    fn user_panels_open(&self) -> bool {
        !self.user_panels.borrow().is_empty()
    }

    /// Fills the list of the user's own panels. The folder is read anew every
    /// time the overlay opens, so a new panel needs no restart.
    fn list_user_panels(self: &Rc<Self>) {
        let found = panels::list(&panels::root());
        // One whose folder is gone gets no switch, so nothing else could close it.
        self.user_panels
            .borrow_mut()
            .retain(|folder, _| found.iter().any(|panel| panel.folder == *folder));
        while let Some(switch) = self.user_switches.first_child() {
            self.user_switches.remove(&switch);
        }
        if !found.is_empty() {
            let title = gtk::Label::new(Some("Your panels"));
            title.set_xalign(0.0);
            self.user_switches.append(&title);
        }
        for panel in found {
            let name = gtk::Label::new(Some(&panel.manifest.name));
            name.set_ellipsize(gtk::pango::EllipsizeMode::End);
            let switch = gtk::CheckButton::new();
            switch.set_child(Some(&name));
            // For the mouse only: Space still belongs to a jump in the game.
            switch.set_focusable(false);
            switch.set_active(self.user_panels.borrow().contains_key(&panel.folder));
            let o = self.clone();
            switch.connect_toggled(move |switch| {
                if switch.is_active() {
                    // Read anew: the user may just have repaired its `panel.json`.
                    o.open_user_panel(&panels::read(panel.folder.clone()));
                } else {
                    o.user_panels.borrow_mut().remove(&panel.folder);
                }
                o.apply();
            });
            self.user_switches.append(&switch);
        }
    }

    fn open_user_panel(&self, panel: &panels::Panel) {
        let open = web::UserPanel::new(panel);
        for (position, column) in &self.user_columns {
            if *position == panel.manifest.position {
                // At its own width, also under a wider one.
                open.frame.set_halign(column.halign());
                // Away from the edge of the screen, so the HUD keeps its place there.
                if column.valign() == gtk::Align::End {
                    open.frame.add_css_class("above");
                    column.prepend(&open.frame);
                } else {
                    open.frame.add_css_class("below");
                    column.append(&open.frame);
                }
            }
        }
        self.user_panels
            .borrow_mut()
            .insert(panel.folder.clone(), open);
    }

    fn refresh(&self) {
        let detected = detect_and_record(&self.history);
        let data = match &detected {
            None => {
                self.icon_app.set(None);
                self.icon_uri.replace(None);
                self.icon.set_visible(false);
                self.title.set_text("No game detected");
                self.session.set_text("");
                self.session.set_visible(false);
                self.totals.set_text("");
                self.totals.set_visible(false);
                web::PanelData {
                    title: "No game detected".to_string(),
                    session: None,
                    totals: None,
                    icon: None,
                    opacity: self.opacity,
                    pinned: self.pinned_hud(),
                }
            }
            Some(g) => {
                let now = unix_now();
                let now_local = local_date_time(now);
                let (today, week) = {
                    let h = self.history.borrow();
                    (
                        h.total_between(&g.name, g.app_id, history::today_start(&now_local), now),
                        h.total_between(&g.name, g.app_id, history::week_start(&now_local), now),
                    )
                };
                // Reload the icon only when the game changes.
                if self.icon_app.get() != g.app_id {
                    self.icon_app.set(g.app_id);
                    let path = g.app_id.and_then(game::steam_icon);
                    self.icon_uri
                        .replace(path.as_deref().and_then(web::icon_data_uri));
                    match path {
                        Some(path) => {
                            self.icon.set_from_file(Some(path));
                            self.icon.set_visible(true);
                        }
                        None => self.icon.set_visible(false),
                    }
                }
                let session_text = format!("Session {}", game::format_elapsed(g.elapsed_secs));
                let totals_text = format!(
                    "Today {} · This week {}",
                    game::format_elapsed(today as u64),
                    game::format_elapsed(week as u64),
                );
                self.title.set_text(&g.name);
                self.session.set_text(&session_text);
                self.session.set_visible(true);
                self.totals.set_text(&totals_text);
                self.totals.set_visible(true);
                web::PanelData {
                    title: g.name.clone(),
                    session: Some(session_text),
                    totals: Some(totals_text),
                    icon: self.icon_uri.borrow().clone(),
                    opacity: self.opacity,
                    pinned: self.pinned_hud(),
                }
            }
        };
        if self.web_ready.get() {
            let script = web::update_script(&data);
            self.web_view.evaluate_javascript(
                &script,
                None,
                None,
                None::<&gtk::gio::Cancellable>,
                |_| {},
            );
        }
        self.refresh_gear();
        self.refresh_stats(detected.as_ref());
        self.refresh_notes();
        self.refresh_timers();
        self.refresh_guides(detected.as_ref());
        self.refresh_user_panels(detected.as_ref());
    }

    /// The mouse and keyboard belong to the overlay instead of the game.
    fn takes_input(&self) -> bool {
        self.interactive.get() || self.notes_open() || self.timers_open()
    }

    /// Only once the page is there: input is never taken for an empty screen.
    fn notes_open(&self) -> bool {
        self.notes.get() && self.notes_ready.get() && !self.notes_failed.get()
    }

    /// Only once the page is there: input is never taken for an empty screen.
    fn timers_open(&self) -> bool {
        self.timers.get() && self.timers_page.ready()
    }

    /// The timers page has something to show: the open panel, or timers in use.
    fn timers_shown(&self) -> bool {
        self.timers_page.ready() && (self.timers.get() || self.timers_store.borrow().in_use() > 0)
    }

    /// Pushes the timers to their page. The clock in the push is what puts the
    /// digits right after the PC slept; the page changes its rows in place.
    fn refresh_timers(&self) {
        if !self.timers_shown() {
            return;
        }
        let Some(now) = timers::now_ms() else { return };
        let store = self.timers_store.borrow();
        let rows = store.rows();
        let compact = !self.timers.get();
        let height =
            web::timers_view_height(compact, if compact { store.in_use() } else { rows.len() });
        self.timers_page.view.set_size_request(340, height);
        self.timers_page.push(&web::TimersData {
            now,
            rows,
            compact,
            opacity: self.opacity,
            pinned: self.pinned_hud(),
            save_ok: store.save_ok(),
        });
    }

    /// Pushes the open guide and the names of the others to the guides page.
    /// They are read anew every 2 s while the panel shows (a few ms for the
    /// longest guide), so an edit shows by itself.
    fn refresh_guides(&self, detected: Option<&game::Game>) {
        if !self.guides.get() || !self.guides_page.ready() {
            return;
        }
        if let Some(game) = detected {
            self.guides_game.replace(game.name.clone());
        }
        self.guides_page.push(&web::GuidesData {
            shown: guides::show(
                &guides::root(),
                &self.guides_game.borrow(),
                &self.guide.borrow(),
            ),
            clickable: self.takes_input(),
            key: self.interactive_key.borrow().clone(),
            left: self.guides_left,
            opacity: self.opacity,
            pinned: self.pinned_hud(),
        });
    }

    /// Hands the user's own panels what the info box and the gear show.
    fn refresh_user_panels(&self, detected: Option<&game::Game>) {
        if !self.user_panels_open() {
            return;
        }
        let now = unix_now();
        let now_local = local_date_time(now);
        let history = self.history.borrow();
        let since = |g: &game::Game, start| history.total_between(&g.name, g.app_id, start, now);
        let data = web::UserData {
            game: detected.map(|g| g.name.clone()),
            session: detected.map(|g| g.elapsed_secs),
            today: detected.map(|g| since(g, history::today_start(&now_local))),
            week: detected.map(|g| since(g, history::week_start(&now_local))),
            gear: gear::read_default().map(|status| status.rows),
            opacity: self.opacity * if self.pinned_hud() { 0.6 } else { 0.88 },
        };
        for panel in self.user_panels.borrow().values() {
            panel.push(&data);
        }
    }

    /// Keyboard use of the open panel needs no click first.
    fn focus_timers(&self) {
        if self.timers_open() {
            self.timers_page.view.grab_focus();
        }
    }

    /// Same for the notes: typing works without clicking first. Called when
    /// the shortcut opens a page that is already there, and again if the
    /// page finishes loading after the shortcut.
    fn focus_notes(&self) {
        if self.notes_open() {
            self.notes_view.grab_focus();
            self.notes_view.evaluate_javascript(
                web::NOTES_FOCUS_SCRIPT,
                None,
                None,
                None::<&gtk::gio::Cancellable>,
                |_| {},
            );
        }
    }

    /// Closes the timers panel. The user saw what ended, so the cue goes too
    /// and those countdowns are back at their full time.
    fn close_timers(&self) {
        self.timers.set(false);
        while let Some(label) = self.cue.first_child() {
            self.cue.remove(&label);
        }
        self.timers_store.borrow_mut().clear_ended();
    }

    /// Shows the cue for countdowns that are over. Called every 2 s, which
    /// costs nothing while no countdown runs. Only the last seconds of a
    /// countdown get a timeout of their own, so the cue is on time; that
    /// timeout stands still while the PC sleeps, and the first call after
    /// waking finds the end instead.
    fn check_timers(self: &Rc<Self>) {
        if self.timers_store.borrow().next_end().is_none() {
            return;
        }
        let Some(now) = timers::now_ms() else { return };
        let ended = self.timers_store.borrow_mut().ring(now);
        if !ended.is_empty() {
            for (name, late_ms) in ended {
                let at = local_date_time(unix_now() - late_ms / 1000);
                let label = gtk::Label::new(None);
                label.set_markup(&cue_markup(&name, &at, &self.timers_key.borrow()));
                label.set_justify(gtk::Justification::Center);
                label.set_wrap(true);
                label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
                // Narrow enough for web::HUD_WIDTH, to stay clear of the guides.
                label.set_max_width_chars(26);
                label.add_css_class("cue");
                self.cue.append(&label);
            }
            self.update_window();
            self.refresh_timers();
        }
        let next_end = self.timers_store.borrow().next_end();
        if let Some(left) = next_end.map(|end| end - now)
            && left < 3000
        {
            let o = self.clone();
            glib::timeout_add_local_once(Duration::from_millis(left as u64), move || {
                o.check_timers()
            });
        }
    }

    /// Pushes the notes text to the notes page. Skipped while the payload is
    /// unchanged, so a 2 s refresh never resets the textarea's cursor while
    /// the user is typing (their edits come back through the message handler
    /// and become the next payload).
    fn refresh_notes(&self) {
        if !self.notes.get() || !self.notes_ready.get() || self.notes_failed.get() {
            return;
        }
        let data = web::NotesData {
            text: self.notes_store.borrow().text().to_string(),
            opacity: self.opacity,
            pinned: self.pinned_hud(),
            save_ok: self.notes_store.borrow().save_ok(),
            read_only: self.notes_store.borrow().read_only(),
        };
        let script = web::notes_update_script(&data);
        if self.notes_last.borrow().as_deref() == Some(script.as_str()) {
            return;
        }
        self.notes_last.replace(Some(script.clone()));
        self.notes_view.evaluate_javascript(
            &script,
            None,
            None,
            None::<&gtk::gio::Cancellable>,
            |_| {},
        );
    }

    /// Pushes per-game play totals, the most recent sessions and system info
    /// to the stats page. The totals and sessions come from the history
    /// file, the system rows from /sys and /proc (read-only, size-capped),
    /// the clock from the local timezone.
    fn refresh_stats(&self, detected: Option<&game::Game>) {
        // No 2-second work while the panel is hidden (a pinned HUD alone
        // must not scan the history and read every hwmon sensor).
        if !self.stats.get() || !self.stats_ready.get() || self.stats_failed.get() {
            return;
        }
        /// How many rows the stats panel's "Recent sessions" section shows.
        const RECENT_SESSIONS: usize = 5;
        let now = unix_now();
        let now_local = local_date_time(now);
        let current = detected.map(|g| (g.name.as_str(), g.app_id));
        let totals = self.history.borrow().per_game_totals(&now_local, now);
        let games = web::stats_games(&totals, current);
        let recent = {
            let h = self.history.borrow();
            web::stats_sessions(
                &h.recent_sessions(now, RECENT_SESSIONS),
                current,
                &now_local,
            )
        };
        let system = sysinfo::collect();
        let data = web::StatsData {
            clock: now_local
                .format("%H:%M:%S")
                .map(|s| s.to_string())
                .unwrap_or_default(),
            games,
            recent,
            system,
            opacity: self.opacity,
            pinned: self.pinned_hud(),
        };
        // The view is fixed-width and grows/shrinks with the content, so added
        // rows are never clipped; past the 480 px cap the stats page scrolls.
        let height = web::stats_view_height(
            data.games.len(),
            data.system.len(),
            data.recent.len(),
            data.games.is_empty(),
        );
        if self.stats_height.get() != height {
            self.stats_height.set(height);
            self.stats_view.set_size_request(340, height);
        }
        let script = web::stats_update_script(&data);
        if self.stats_last.borrow().as_deref() == Some(script.as_str()) {
            return;
        }
        self.stats_last.replace(Some(script.clone()));
        self.stats_view.evaluate_javascript(
            &script,
            None,
            None,
            None::<&gtk::gio::Cancellable>,
            |_| {},
        );
    }

    /// Pushes Rig Hub's status to the gear page. One small local file read per
    /// refresh (size-capped), so this never blocks the overlay; a missing,
    /// stale or garbled file just shows "Rig Hub not running".
    fn refresh_gear(&self) {
        if !self.gear_ready.get() || self.gear_failed.get() {
            return;
        }
        let status = gear::read_default();
        let data = web::GearData {
            running: status.is_some(),
            panel: status.as_ref().map_or(String::new(), |s| s.panel.clone()),
            rows: status.map_or_else(Vec::new, |s| s.rows),
            opacity: self.opacity,
            pinned: self.pinned_hud(),
        };
        // The view is fixed-width and grows/shrinks with the rows, so added
        // rows (another battery, say) are never clipped; past the 480 px cap
        // the gear page scrolls them.
        let height = web::gear_view_height(data.running, data.rows.len());
        if self.gear_height.get() != height {
            self.gear_height.set(height);
            self.gear_view.set_size_request(300, height);
        }
        let script = web::gear_update_script(&data);
        if self.gear_last.borrow().as_deref() == Some(script.as_str()) {
            return;
        }
        self.gear_last.replace(Some(script.clone()));
        self.gear_view.evaluate_javascript(
            &script,
            None,
            None,
            None::<&gtk::gio::Cancellable>,
            |_| {},
        );
    }

    /// Pinned look (lighter box): pinned and not taking input, same as the native css class.
    fn pinned_hud(&self) -> bool {
        self.pinned.get() && !self.takes_input()
    }

    /// The HTML panel is unusable for the rest of the run: show the native box again.
    fn web_fallback(&self) {
        self.web_ready.set(false);
        self.web_failed.set(true);
        self.web_view.set_visible(false);
        self.native.set_visible(true);
    }
}

/// Current unix time in seconds.
fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// `now` as a DateTime in the local timezone (UTC fallback).
fn local_date_time(now: i64) -> glib::DateTime {
    glib::DateTime::from_unix_local(now)
        .unwrap_or_else(|_| glib::DateTime::from_unix_utc(now).expect("unix time in range"))
}

/// The cue for a countdown: what is over, and in small type since when and
/// which key clears it, or which shortcut when that has no key.
fn cue_markup(name: &str, at: &glib::DateTime, key: &str) -> String {
    let key = if key.is_empty() {
        "the timers shortcut"
    } else {
        key
    };
    format!(
        "{}: time's up\n<span size='60%' weight='normal'>{} · {} clears this</span>",
        glib::markup_escape_text(name),
        at.format("%H:%M").unwrap_or_default(),
        glib::markup_escape_text(key),
    )
}

/// Detects the running game and records it in the history (start comes from
/// /proc, so a session survives an overlay restart).
fn detect_and_record(history: &RefCell<history::History>) -> Option<game::Game> {
    let game = game::detect();
    let now = unix_now();
    let observation = game
        .as_ref()
        .map(|g| (g.name.as_str(), g.app_id, now - g.elapsed_secs as i64));
    history
        .borrow_mut()
        .poll(now, glib::monotonic_time() / 1_000_000, observation);
    game
}

/// `None` = the whole surface takes input; an empty region = fully click-through.
fn set_input_region(window: &gtk::ApplicationWindow, whole: bool) {
    if let Some(surface) = window.surface() {
        surface.set_input_region((!whole).then(cairo::Region::create).as_ref());
    }
}

/// Finds the connected monitor whose connector name matches `name` (e.g. "DP-1").
/// `Err` holds the connected connector names, for the "not found" warning.
fn find_monitor(name: &str) -> Result<gdk::Monitor, Vec<String>> {
    let display = gdk::Display::default().expect("no display");
    let monitors = display.monitors();
    let mut connected = Vec::new();
    for i in 0..monitors.n_items() {
        let Some(monitor) = monitors
            .item(i)
            .and_then(|item| item.downcast::<gdk::Monitor>().ok())
        else {
            continue;
        };
        let connector = monitor.connector().unwrap_or_default();
        if connector.as_str() == name {
            return Ok(monitor);
        }
        connected.push(connector.to_string());
    }
    Err(connected)
}

fn build(app: &gtk::Application) {
    // A second launch re-activates this instance; keep the one overlay we have.
    if !app.windows().is_empty() {
        return;
    }
    if !gtk4_layer_shell::is_supported() {
        eprintln!("glasspane: this compositor has no wlr-layer-shell support (Wayland needed)");
        app.quit();
        return;
    }

    let opacity = config::load_opacity();
    let css = gtk::CssProvider::new();
    css.load_from_string(&css_for(opacity));
    gtk::style_context_add_provider_for_display(
        &gdk::Display::default().expect("no display"),
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    let window = gtk::ApplicationWindow::new(app);
    window.init_layer_shell();
    window.set_layer(Layer::Overlay);
    window.set_namespace(Some("glasspane"));
    // -1: cover the whole output, ignoring panels' reserved space.
    window.set_exclusive_zone(-1);
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        window.set_anchor(edge, true);
    }
    window.set_keyboard_mode(KeyboardMode::None);

    // Info box: game icon on the left, title/session/totals stacked on the right.
    let icon = gtk::Image::new();
    icon.set_pixel_size(48);
    icon.set_valign(gtk::Align::Center);
    icon.set_visible(false);

    let title = gtk::Label::new(None);
    title.add_css_class("title");
    let session = gtk::Label::new(None);
    let totals = gtk::Label::new(None);
    totals.add_css_class("dim");
    for label in [&title, &session, &totals] {
        label.set_halign(gtk::Align::Start);
        label.set_xalign(0.0);
    }

    let text_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text_box.append(&title);
    text_box.append(&session);
    text_box.append(&totals);

    let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    row.append(&icon);
    row.append(&text_box);

    // Outer box only positions and shows/hides; the "panel" look is either the
    // native fallback box or the HTML page (webview) beside it.
    let panel = gtk::Box::new(gtk::Orientation::Vertical, 10);

    let native = gtk::Box::new(gtk::Orientation::Vertical, 0);
    native.add_css_class("panel");
    native.append(&row);

    web::limit_shared_memory();
    let web_view = web::new_panel_view();
    web_view.set_visible(false);

    let gear_view = web::new_gear_view();
    gear_view.set_visible(false);

    let stats_view = web::new_stats_view();
    stats_view.set_visible(false);

    let notes_view = web::new_notes_view();
    notes_view.set_visible(false);

    let timers_page = web::new_timers_page();
    let guides_page = web::new_guides_page();

    // The list of the user's own panels stands right under the info box, where
    // the other panels cannot push it off the screen.
    let user_switches = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let user_list = gtk::ScrolledWindow::builder()
        .child(&user_switches)
        .css_classes(["panel"])
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(200)
        .build();

    panel.append(&native);
    panel.append(&web::framed(&web_view));
    panel.append(&user_list);
    for view in [&timers_page.view, &gear_view, &stats_view, &notes_view] {
        panel.append(&web::framed(view));
    }
    panel.set_visible(false);
    let cue = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let stack = gtk::Box::new(gtk::Orientation::Vertical, 0);
    stack.append(&cue);
    stack.append(&panel);
    let position = config::load_position();

    // A column for every place on the screen. The HUD's own one comes last, so
    // it lies over the others: no panel of the user's can cover the HUD, "time's
    // up" or the list that switches it off.
    let mut places = HudPosition::ALL;
    places.sort_by_key(|place| *place == position);
    let screen = gtk::Overlay::new();
    let user_columns = places.map(|place| {
        let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        apply_position(&column, place);
        if place == position {
            // At its own width, also beside a wider panel.
            stack.set_halign(column.halign());
            column.append(&stack);
        }
        screen.add_overlay(&column);
        (place, column)
    });

    let guides_left = matches!(position, HudPosition::TopRight | HudPosition::BottomRight);
    screen.add_overlay(&guides_page.view);
    let guides_view = guides_page.view.clone();
    // Sorted to the end above.
    let hud = user_columns[5].1.clone();
    screen.connect_get_child_position(move |screen, child| {
        let (width, height) = (screen.width(), screen.height());
        if child == hud.upcast_ref::<gtk::Widget>() {
            return hud_area(&hud, &stack, width, height);
        }
        (child == guides_view.upcast_ref::<gtk::Widget>())
            .then(|| guides_area(width, height, position))
    });
    window.set_child(Some(&screen));

    let overlay = Rc::new(Overlay {
        window,
        cue,
        panel,
        native,
        web_view,
        icon,
        title,
        session,
        totals,
        icon_app: Cell::new(None),
        icon_uri: RefCell::new(None),
        web_ready: Cell::new(false),
        web_failed: Cell::new(false),
        gear_view,
        gear_ready: Cell::new(false),
        gear_failed: Cell::new(false),
        gear_last: RefCell::new(None),
        gear_height: Cell::new(web::gear_view_height(false, 0)),
        stats_view,
        stats_ready: Cell::new(false),
        stats_failed: Cell::new(false),
        stats_last: RefCell::new(None),
        stats_height: Cell::new(web::stats_view_height(0, 0, 0, true)),
        notes_view,
        notes_ready: Cell::new(false),
        notes_failed: Cell::new(false),
        notes_last: RefCell::new(None),
        timers_page,
        guides_page,
        interactive: Cell::new(false),
        // A pinned HUD comes back after a restart.
        pinned: Cell::new(config::load_pinned()),
        // The other panels are in-memory toggles, not persisted.
        stats: Cell::new(false),
        notes: Cell::new(false),
        timers: Cell::new(false),
        guides: Cell::new(false),
        guide: RefCell::default(),
        guides_game: RefCell::default(),
        guides_left,
        opacity,
        history: RefCell::new(history::History::open_default()),
        notes_store: RefCell::new(notes::Notes::open_default()),
        timers_store: RefCell::new(timers::Timers::open_default()),
        timers_key: RefCell::default(),
        interactive_key: RefCell::default(),
        user_list,
        user_switches,
        user_columns,
        user_panels: RefCell::default(),
    });

    // The native box stays until the HTML page finished loading; if the web
    // process dies or the load fails, the native box takes over for the run.
    let o = overlay.clone();
    overlay.web_view.connect_load_changed(move |view, event| {
        // WebKit also emits Finished right after load-failed; stay on the native box then.
        if event == webkit6::LoadEvent::Finished && !o.web_ready.get() && !o.web_failed.get() {
            o.web_ready.set(true);
            o.native.set_visible(false);
            view.set_visible(true);
            // Push the current data once the page can receive it.
            o.refresh();
        }
    });
    let o = overlay.clone();
    overlay.web_view.connect_load_failed(move |_, _, uri, err| {
        eprintln!("glasspane: HTML panel failed, using the native panel: {uri}: {err}");
        o.web_fallback();
        true
    });
    let o = overlay.clone();
    overlay.web_view.connect_web_process_terminated(move |_, reason| {
        eprintln!(
            "glasspane: HTML panel failed, using the native panel: web process terminated ({reason:?})"
        );
        o.web_fallback();
    });

    // The gear panel has no native fallback: if its page fails, hide it for the
    // rest of the run and keep the info box.
    let o = overlay.clone();
    overlay.gear_view.connect_load_changed(move |view, event| {
        if event == webkit6::LoadEvent::Finished && !o.gear_ready.get() && !o.gear_failed.get() {
            o.gear_ready.set(true);
            view.set_visible(true);
            // Push the current gear data once the page can receive it.
            o.refresh();
        }
    });
    let o = overlay.clone();
    overlay
        .gear_view
        .connect_load_failed(move |_, _, uri, err| {
            eprintln!("glasspane: gear panel failed, hiding it: {uri}: {err}");
            o.gear_failed.set(true);
            o.gear_view.set_visible(false);
            true
        });
    let o = overlay.clone();
    overlay
        .gear_view
        .connect_web_process_terminated(move |_, reason| {
            eprintln!(
                "glasspane: gear panel failed, hiding it: web process terminated ({reason:?})"
            );
            o.gear_failed.set(true);
            o.gear_view.set_visible(false);
        });

    // The stats panel has no native fallback either: if its page fails, hide
    // it for the rest of the run and keep the info and gear panels.
    let o = overlay.clone();
    overlay.stats_view.connect_load_changed(move |_, event| {
        if event == webkit6::LoadEvent::Finished && !o.stats_ready.get() && !o.stats_failed.get() {
            o.stats_ready.set(true);
            // apply() shows the view only when the stats toggle is on and
            // pushes the current stats once the page can receive them.
            o.apply();
        }
    });
    let o = overlay.clone();
    overlay
        .stats_view
        .connect_load_failed(move |_, _, uri, err| {
            eprintln!("glasspane: stats panel failed, hiding it: {uri}: {err}");
            o.stats_failed.set(true);
            o.stats_view.set_visible(false);
            true
        });
    let o = overlay.clone();
    overlay
        .stats_view
        .connect_web_process_terminated(move |_, reason| {
            eprintln!(
                "glasspane: stats panel failed, hiding it: web process terminated ({reason:?})"
            );
            o.stats_failed.set(true);
            o.stats_view.set_visible(false);
        });

    // The notes panel has no native fallback either: if its page fails, hide
    // it for the rest of the run and keep the info, gear and stats panels.
    let o = overlay.clone();
    overlay.notes_view.connect_load_changed(move |_, event| {
        if event == webkit6::LoadEvent::Finished && !o.notes_ready.get() && !o.notes_failed.get() {
            o.notes_ready.set(true);
            // apply() shows the view only when the notes toggle is on and
            // pushes the current notes once the page can receive them.
            o.apply();
            o.focus_notes();
        }
    });
    let o = overlay.clone();
    overlay
        .notes_view
        .connect_load_failed(move |_, _, uri, err| {
            eprintln!("glasspane: notes panel failed, hiding it: {uri}: {err}");
            o.notes_failed.set(true);
            // Release the keyboard/mouse the notes toggle had grabbed FIRST,
            // so a slow or stalled notes filesystem cannot keep input grabbed
            // (apply() drops the keyboard grab and the input region), then
            // save what the user typed so far (the page can no longer post).
            o.notes.set(false);
            o.notes_view.set_visible(false);
            o.give_input_back();
            o.notes_store.borrow_mut().save_if_dirty();
            true
        });
    let o = overlay.clone();
    overlay
        .notes_view
        .connect_web_process_terminated(move |_, reason| {
            eprintln!(
                "glasspane: notes panel failed, hiding it: web process terminated ({reason:?})"
            );
            o.notes_failed.set(true);
            o.notes.set(false);
            o.notes_view.set_visible(false);
            o.give_input_back();
            o.notes_store.borrow_mut().save_if_dirty();
        });
    // The notes page posts its edits through the script message handler (see
    // web::new_notes_view); store them, and they are saved every 30 s, when the
    // panel is closed and on exit.
    if let Some(ucm) = overlay.notes_view.user_content_manager() {
        let o = overlay.clone();
        ucm.connect_script_message_received(
            Some(web::NOTES_MESSAGE_HANDLER),
            move |_, value: &webkit6::javascriptcore::Value| {
                if value.is_string() {
                    o.notes_store
                        .borrow_mut()
                        .set_text(value.to_str().to_string());
                }
            },
        );
    }

    // Without its page the timers panel closes, so the game gets its input
    // back, and the next Shift+F6 loads the page again. Countdowns run on.
    let o = overlay.clone();
    let changed = move || {
        if !o.timers_page.ready() {
            o.timers.set(false);
        }
        o.apply();
        o.focus_timers();
    };
    let o = overlay.clone();
    let button_pressed = move |text: &str| {
        if let (Ok(action), Some(now)) = (serde_json::from_str(text), timers::now_ms()) {
            o.timers_store.borrow_mut().act(action, now);
            o.refresh_timers();
            o.check_timers();
        }
    };
    overlay.timers_page.connect(changed, button_pressed);

    let o = overlay.clone();
    let changed = move || {
        if !o.guides_page.ready() {
            o.guides.set(false);
        }
        o.apply();
    };
    let o = overlay.clone();
    let picked = move |name: &str| {
        o.guide.replace(name.to_string());
        o.refresh();
    };
    overlay.guides_page.connect(changed, picked);

    // Persist the play history on shutdown, recording the running game first so
    // the time since the last 30 s poll is not lost.
    let o = overlay.clone();
    app.connect_shutdown(move |_| {
        detect_and_record(&o.history);
        o.history.borrow_mut().save_if_dirty();
        o.notes_store.borrow_mut().save_if_dirty();
        o.timers_store.borrow_mut().save_if_dirty();
    });

    // GApplication does not handle SIGHUP/SIGTERM/SIGINT, so closing the terminal that
    // started us, a logout or Ctrl+C would kill us without the shutdown save
    // above. Quit cleanly instead (1 = SIGHUP, 2 = SIGINT, 15 = SIGTERM).
    // The handlers stay installed: removing the last one restores the default
    // action, so a second Ctrl+C would kill us mid-save.
    for signum in [1, 2, 15] {
        let app = app.clone();
        glib_unix::unix_signal_add_local(signum, move || {
            app.quit();
            glib::ControlFlow::Continue
        });
    }

    // The surface exists only after realize (and is recreated if outputs change):
    // re-apply the mode, which starts as click-through (pinned HUDs stay click-through).
    let o = overlay.clone();
    overlay.window.connect_realize(move |_| o.apply());

    // Place the overlay on the monitor named in the config, if any.
    if let Some(name) = config::load_monitor() {
        match find_monitor(&name) {
            Ok(monitor) => overlay.window.set_monitor(Some(&monitor)),
            Err(connected) => eprintln!(
                "glasspane: monitor \"{name}\" not found, using the default; connected: {}",
                connected.join(", ")
            ),
        }
    }
    overlay.apply();

    // Escape leaves interactive mode too, so the keyboard grab is never a trap.
    let keys = gtk::EventControllerKey::new();
    // Capture phase: the window sees Escape before a focused WebView can eat it.
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let o = overlay.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        // Escape also leaves the notes and timers panels, so the keyboard grab
        // is never a trap.
        if key == gdk::Key::Escape && (o.takes_input() || o.notes.get()) {
            o.interactive.set(false);
            o.notes.set(false);
            // Leaving another panel must not clear a cue nobody has read yet.
            if o.timers.get() {
                o.close_timers();
            }
            // Give the game its input back before a slow notes save can stall
            // the main loop, the same order as the notes failure handlers.
            o.give_input_back();
            o.notes_store.borrow_mut().save_if_dirty();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    overlay.window.add_controller(keys);

    let o = overlay.clone();
    glib::timeout_add_seconds_local(2, move || {
        let flags = [
            &o.interactive,
            &o.pinned,
            &o.stats,
            &o.notes,
            &o.timers,
            &o.guides,
        ];
        if flags.iter().any(|flag| flag.get()) || o.user_panels_open() {
            o.refresh();
        }
        o.check_timers();
        glib::ControlFlow::Continue
    });

    // Track play time even while the panel is hidden; save history, notes and
    // timer presets every 30 s.
    let o = overlay.clone();
    glib::timeout_add_seconds_local(30, move || {
        detect_and_record(&o.history);
        o.history.borrow_mut().save_if_dirty();
        o.notes_store.borrow_mut().save_if_dirty();
        o.timers_store.borrow_mut().save_if_dirty();
        glib::ControlFlow::Continue
    });

    // A failed bind (e.g. KDE's first dialog was cancelled) is retried when the
    // app is launched again, since a relaunch only re-activates this instance.
    // KDE does not ask again then: it gives the keys set in System Settings.
    let bind_failed = Rc::new(Cell::new(false));
    let (o, failed) = (overlay.clone(), bind_failed.clone());
    app.connect_activate(move |app| {
        if failed.replace(false) {
            bind_shortcuts(app, o.clone(), failed.clone());
        }
    });
    bind_shortcuts(app, overlay, bind_failed);
}

/// Binds the global shortcuts and dispatches them; sets `failed` if the bind
/// fails so the next launch retries it.
fn bind_shortcuts(app: &gtk::Application, o: Rc<Overlay>, failed: Rc<Cell<bool>>) {
    let app = app.clone();
    glib::spawn_future_local(async move {
        let dispatch = |id: &str| match id {
            SHORTCUT_ID => {
                o.interactive.set(!o.interactive.get());
                if o.interactive.get() {
                    o.list_user_panels();
                }
                o.apply();
            }
            PIN_SHORTCUT_ID => {
                o.pinned.set(!o.pinned.get());
                config::save_pinned(o.pinned.get());
                o.apply();
            }
            STATS_SHORTCUT_ID => {
                o.stats.set(!o.stats.get());
                o.apply();
            }
            NOTES_SHORTCUT_ID => {
                // A notes page that failed for good stays off: showing it
                // would dim the screen and grab the keyboard with nothing there.
                if o.notes_failed.get() {
                    eprintln!("glasspane: the notes panel is unavailable this run");
                    return;
                }
                let turning_on = !o.notes.get();
                o.notes.set(turning_on);
                if turning_on {
                    // Pick up edits made to notes.txt outside the overlay,
                    // as long as we have no unsaved edits of our own.
                    o.notes_store.borrow_mut().reload_if_clean();
                    // The textarea is still focused from the last time the
                    // panel was open, so update() would skip the reloaded
                    // text and the next keystroke would post the old text
                    // back over the outside edit. Blur it and force one
                    // push, so the panel always opens on the stored text.
                    if o.notes_ready.get() && !o.notes_failed.get() {
                        o.notes_view.evaluate_javascript(
                            web::NOTES_BLUR_SCRIPT,
                            None,
                            None,
                            None::<&gtk::gio::Cancellable>,
                            |_| {},
                        );
                        o.notes_last.replace(None);
                    }
                }
                if turning_on {
                    o.apply();
                    // Focus the textarea so typing works without clicking first.
                    // Runs after the payload push above (evaluate_javascript
                    // calls run in order), so the pushed text is in place.
                    o.focus_notes();
                } else {
                    // Give the game its input back before a slow notes save
                    // can stall the main loop.
                    o.give_input_back();
                    o.notes_store.borrow_mut().save_if_dirty();
                }
            }
            TIMERS_SHORTCUT_ID => {
                // While the cue shows, the key only clears it: in a fight the
                // panel must not take the mouse and keyboard.
                if o.timers.get() || o.cue.first_child().is_some() {
                    o.close_timers();
                } else {
                    o.timers.set(true);
                    o.timers_page.load();
                }
                o.apply();
                o.focus_timers();
            }
            GUIDES_SHORTCUT_ID => {
                o.guides.set(!o.guides.get());
                if o.guides.get() {
                    // The folder is there for the user to find and fill.
                    if let Err(e) = std::fs::create_dir_all(guides::root()) {
                        eprintln!("glasspane: could not create the guides folder: {e}");
                    }
                    o.guides_page.load();
                }
                o.apply();
            }
            _ => {}
        };
        let keys = |id: &str, key: &str| match id {
            SHORTCUT_ID => drop(o.interactive_key.replace(key.to_string())),
            TIMERS_SHORTCUT_ID => drop(o.timers_key.replace(key.to_string())),
            _ => {}
        };
        match listen_for_shortcut(dispatch, keys).await {
            // e.g. the user cancelled KDE's first shortcut dialog: keep running,
            // the pinned HUD still works, and keys set later in System Settings
            // work after a relaunch.
            Err(e) => {
                eprintln!(
                    "glasspane: global shortcuts not bound ({e}); the overlay keeps running, launch Glasspane again to retry"
                );
                failed.set(true);
            }
            Ok(reason) => {
                eprintln!("glasspane: global shortcut portal {reason}");
                app.quit();
            }
        }
    });
}

/// Binds the shortcuts and calls `on_shortcut` with the id of each one that is
/// pressed. `on_key` gets the key the user has set for each of them, now and
/// whenever it changes; empty for none.
async fn listen_for_shortcut(
    on_shortcut: impl Fn(&str),
    on_key: impl Fn(&str, &str),
) -> ashpd::Result<&'static str> {
    // Host (non-Flatpak) apps must tell the portal who they are; KDE keys shortcuts by app ID.
    if let Err(e) = ashpd::register_host_app(APP_ID.parse()?).await {
        eprintln!("glasspane: could not register app ID with the portal (continuing): {e}");
    }
    let portal = GlobalShortcuts::new().await?;
    let session = portal.create_session(Default::default()).await?;
    let shortcuts = [
        NewShortcut::new(SHORTCUT_ID, "Toggle the Glasspane overlay")
            .preferred_trigger(DEFAULT_TRIGGER),
        NewShortcut::new(PIN_SHORTCUT_ID, "Pin or unpin the Glasspane HUD")
            .preferred_trigger(PIN_TRIGGER),
        NewShortcut::new(STATS_SHORTCUT_ID, "Show or hide the stats panel")
            .preferred_trigger(STATS_TRIGGER),
        NewShortcut::new(NOTES_SHORTCUT_ID, "Show or hide the notes panel")
            .preferred_trigger(NOTES_TRIGGER),
        NewShortcut::new(TIMERS_SHORTCUT_ID, "Show or hide the timers panel")
            .preferred_trigger(TIMERS_TRIGGER),
        NewShortcut::new(GUIDES_SHORTCUT_ID, "Show or hide your guides")
            .preferred_trigger(GUIDES_TRIGGER),
    ];
    // Subscribe before binding so a signal sent right after the bind is not missed.
    let mut activated = pin!(portal.receive_activated().await?.fuse());
    let mut changed = pin!(portal.receive_shortcuts_changed().await?.fuse());
    let mut closed = pin!(session.receive_closed().await?.fuse());
    let bound = portal
        .bind_shortcuts(&session, &shortcuts, None, Default::default())
        .await
        .and_then(|request| request.response());
    if bound.is_err() {
        // KDE reports a key press to every open session. Next to the one of a
        // retry, this one would make a panel open and close at once.
        let _ = session.close().await;
    }
    let bound = bound?;
    for id in [
        SHORTCUT_ID,
        PIN_SHORTCUT_ID,
        STATS_SHORTCUT_ID,
        NOTES_SHORTCUT_ID,
        TIMERS_SHORTCUT_ID,
        GUIDES_SHORTCUT_ID,
    ] {
        // After "Cancel" in its dialog KDE still lists the shortcut, but
        // without a key, and it never asks again.
        if key_of(bound.shortcuts(), id).is_none() {
            eprintln!(
                "glasspane: the portal did not bind shortcut \"{id}\"; set it in System Settings -> Shortcuts"
            );
        }
    }
    learn_keys(bound.shortcuts(), &on_key);
    // Returns why listening stopped: the portal closed the session, or the
    // activation stream ended (e.g. the D-Bus connection went away).
    loop {
        futures_util::select! {
            event = activated.next() => match event {
                Some(event) => on_shortcut(event.shortcut_id()),
                None => return Ok("activation stream ended"),
            },
            // The user set another key in System Settings.
            event = changed.select_next_some() => learn_keys(event.shortcuts(), &on_key),
            event = closed.next() => return Ok(match event {
                Some(_) => "closed the session",
                None => "session signal stream ended",
            }),
        }
    }
}

/// Passes on the key of each shortcut in the list: an empty one when it has
/// none, so that it is not shown with the key it had before.
fn learn_keys(shortcuts: &[Shortcut], on_key: impl Fn(&str, &str)) {
    for shortcut in shortcuts {
        on_key(shortcut.id(), shortcut.trigger_description());
    }
}

/// The key a shortcut has; `None` when the portal lists it without one.
fn key_of<'a>(shortcuts: &'a [Shortcut], id: &str) -> Option<&'a str> {
    let shortcut = shortcuts.iter().find(|s| s.id() == id)?;
    Some(shortcut.trigger_description()).filter(|key| !key.is_empty())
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
    fn css_for_keeps_the_default_look_at_full_opacity() {
        let css = css_for(1.0);
        assert!(css.contains("rgba(20, 20, 28, 0.88)"));
        assert!(css.contains("rgba(20, 20, 28, 0.6)"));
        assert!(css.contains("rgba(0, 0, 0, 0.35)"));
    }

    #[test]
    fn css_for_scales_background_alphas_with_opacity() {
        let css = css_for(0.5);
        assert!(css.contains("rgba(20, 20, 28, 0.44)"));
        assert!(css.contains("rgba(20, 20, 28, 0.3)"));
        assert!(css.contains("rgba(0, 0, 0, 0.175)"));
        // The text color is untouched: only backgrounds fade.
        assert!(css.contains("color: #f2f2f7"));
    }

    #[test]
    fn guides_stand_beside_the_hud() {
        use HudPosition::*;
        // 1080p at 150% and 125% scaling, 1440p at 150%, 1080p, 1440p.
        for (width, height) in [
            (1280, 720),
            (1536, 864),
            (1707, 960),
            (1920, 1080),
            (2560, 1440),
        ] {
            for position in [
                TopLeft,
                TopCenter,
                TopRight,
                BottomLeft,
                BottomCenter,
                BottomRight,
            ] {
                let hud = match position {
                    TopLeft | BottomLeft => MARGIN,
                    TopCenter | BottomCenter => (width - web::HUD_WIDTH) / 2,
                    TopRight | BottomRight => width - MARGIN - web::HUD_WIDTH,
                };
                let hud = gdk::Rectangle::new(hud, 0, web::HUD_WIDTH, height);
                let screen = gdk::Rectangle::new(0, 0, width, height);
                let guides = guides_area(width, height, position);
                assert!(guides.intersect(&hud).is_none(), "{width} {position:?}");
                assert_eq!(guides.intersect(&screen), Some(guides));
                assert!(guides.width() >= 340, "{width} {position:?}: too narrow");
            }
        }
        assert_eq!(guides_area(1920, 1080, TopCenter).width(), 620);
    }

    #[test]
    fn cue_text_shows_any_name_as_it_is() {
        let at = glib::DateTime::new(&glib::TimeZone::utc(), 2026, 12, 2, 21, 14, 0.0).unwrap();
        let markup = cue_markup("<b>R&D</b>", &at, "Meta+<");
        let (_, text, _) = gtk::pango::parse_markup(&markup, '\0').expect("valid markup");
        assert_eq!(text, "<b>R&D</b>: time's up\n21:14 · Meta+< clears this");
    }

    #[test]
    fn a_shortcut_without_a_key_does_not_show_an_old_one() {
        let value = |text: &str| serde_json::json!({ "signature": "s", "value": text });
        let timers_key = RefCell::new(String::new());
        // The user sets a key in System Settings and takes it away again. In
        // between comes a list without the shortcut, as KDE sends them while
        // its dialog asks about a new one: that says nothing about the key.
        for (id, key, shown) in [
            (TIMERS_SHORTCUT_ID, "Meta+T", "Meta+T"),
            (SHORTCUT_ID, "Meta+G", "Meta+T"),
            (TIMERS_SHORTCUT_ID, "", ""),
        ] {
            let info =
                serde_json::json!({ "description": value(""), "trigger_description": value(key) });
            let list = serde_json::json!([[id, info]]).to_string();
            let list: Vec<Shortcut> = serde_json::from_str(&list).unwrap();
            learn_keys(&list, |id, key| {
                if id == TIMERS_SHORTCUT_ID {
                    timers_key.replace(key.to_string());
                }
            });
            assert_eq!(*timers_key.borrow(), shown);
        }
        let at = glib::DateTime::new(&glib::TimeZone::utc(), 2026, 12, 2, 21, 14, 0.0).unwrap();
        let markup = cue_markup("Roshan", &at, &timers_key.borrow());
        assert!(
            markup.contains("21:14 · the timers shortcut clears this"),
            "{markup}"
        );
    }

    /// Once the terminal that started us is closed, no message can be printed.
    /// std's `eprintln!` panics then, but not in a test, where the output is
    /// caught. So this test runs itself again as a program of its own, with a
    /// stderr that takes nothing.
    #[test]
    fn everything_is_saved_without_a_terminal() {
        const DIR: &str = "GLASSPANE_TEST_WITHOUT_TERMINAL";
        if let Some(dir) = std::env::var_os(DIR) {
            return save_with_complaints(std::path::Path::new(&dir));
        }
        let dir = temp_dir("no-terminal");
        let full = std::fs::File::options().write(true).open("/dev/full");
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::everything_is_saved_without_a_terminal"])
            .arg("--nocapture")
            .env(DIR, &dir)
            .stdout(std::process::Stdio::null())
            .stderr(full.unwrap())
            .status();
        assert!(run.unwrap().success(), "a message stopped the saving");
        let saved = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
        assert!(saved("config.ini").contains("pinned=true"));
        assert!(saved("timers.json").contains("\"15 min\""));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Saves everything, and each save has something to complain about.
    fn save_with_complaints(dir: &std::path::Path) {
        let config = dir.join("config.ini");
        std::fs::write(&config, "[hud").unwrap();
        config::save_pinned_to(&config, true).unwrap();

        // Another program wrote timers.json, and at first a folder is in the
        // way of the copy that is kept of it: a removed preset has to wait.
        let (presets, copy) = (dir.join("timers.json"), dir.join("timers.json.bak"));
        let mut timers = timers::Timers::open(presets.clone());
        std::fs::write(&presets, "[]").unwrap();
        std::fs::create_dir(&copy).unwrap();
        timers.act(timers::Action::Remove { id: 1 }, 0);
        std::fs::remove_dir(&copy).unwrap();

        // The history and the notes cannot be saved: a file has the name of
        // their folder. The rest is what happens on quitting.
        let folder = dir.join("folder");
        let mut history = history::History::open(folder.join("sessions.jsonl"));
        let mut notes = notes::Notes::open(folder.join("notes.txt"));
        std::fs::write(&folder, "").unwrap();
        history.observe(60, Some(("Deadlock", None, 0)));
        notes.set_text("x".to_string());
        history.save_if_dirty();
        notes.save_if_dirty();
        timers.save_if_dirty();
    }

    #[test]
    fn status_text_with_a_running_game() {
        let dir = temp_dir("status-game");
        let mut h = history::History::open(dir.join("sessions.jsonl"));
        let tz = glib::TimeZone::utc();
        // Wednesday 2026-12-02 15:30 UTC; a session this morning 00:01:40-00:06:40.
        let now_local = glib::DateTime::new(&tz, 2026, 12, 2, 15, 30, 0.0).unwrap();
        let now = now_local.to_unix();
        let today = history::today_start(&now_local);
        h.observe(today + 400, Some(("Deadlock", Some(1422450), today + 100)));
        let g = game::Game {
            name: "Deadlock".to_string(),
            app_id: Some(1422450),
            elapsed_secs: 7980,
        };
        let text = status_text(Some(g), &h, now, &now_local, true);
        assert_eq!(
            text,
            "game: Deadlock (app 1422450)\nsession: 2h 13m\ntoday: 5m\nthis week: 5m\ntotal: 5m\nrig-hub: running\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_text_without_a_game() {
        let dir = temp_dir("status-none");
        let h = history::History::open(dir.join("sessions.jsonl"));
        let tz = glib::TimeZone::utc();
        let now_local = glib::DateTime::new(&tz, 2026, 12, 2, 15, 30, 0.0).unwrap();
        let text = status_text(None, &h, now_local.to_unix(), &now_local, false);
        assert_eq!(text, "game: none\nrig-hub: not running\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_text_game_without_app_id_has_no_app_suffix() {
        let dir = temp_dir("status-noapp");
        let h = history::History::open(dir.join("sessions.jsonl"));
        let tz = glib::TimeZone::utc();
        let now_local = glib::DateTime::new(&tz, 2026, 12, 2, 15, 30, 0.0).unwrap();
        let g = game::Game {
            name: "Some Wine Game".to_string(),
            app_id: None,
            elapsed_secs: 60,
        };
        let text = status_text(Some(g), &h, now_local.to_unix(), &now_local, false);
        assert!(text.starts_with("game: Some Wine Game\n"));
        assert!(!text.contains("(app"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sleep_is_not_play_time() {
        let dir = temp_dir("clock-gap-sleep");
        let path = dir.join("sessions.jsonl");
        let mut h = history::History::open(path.clone());
        // The game's process started at wall-clock second 970; each poll
        // gives (wall clock, monotonic clock).
        for (wall, mono) in [
            (1000, 0),
            (1030, 30),
            // The machine sleeps 8 hours: the wall clock runs on, the
            // monotonic one stands still.
            (1030 + 28_800 + 1, 31),
            (1030 + 28_800 + 31, 61),
        ] {
            h.poll(wall, mono, Some(("Deadlock", None, 970)));
        }
        // 60 s before the sleep and 31 s after it, as two sessions: the
        // sleep itself is in neither.
        assert_eq!(h.total_between("Deadlock", None, i64::MIN, i64::MAX), 91);
        h.save_if_dirty();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 2, "{text}");
        // A restart while the process is still alive must not refill the gap.
        let mut reopened = history::History::open(path);
        reopened.poll(29_862, 62, Some(("Deadlock", None, 970)));
        assert_eq!(
            reopened.total_between("Deadlock", None, i64::MIN, i64::MAX),
            92
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forward_clock_step_skips_only_the_jump() {
        let dir = temp_dir("clock-step");
        let mut h = history::History::open(dir.join("sessions.jsonl"));
        h.poll(1000, 0, Some(("A", None, 970)));
        // A slow poll alone does not split a session.
        h.poll(5000, 4000, Some(("A", None, 970)));
        // The wall clock jumps forward by an hour. Process age is still 4040 s.
        h.poll(8610, 4010, Some(("A", None, 4570)));
        assert_eq!(h.total_between("A", None, i64::MIN, i64::MAX), 4040);
        h.poll(8620, 4020, Some(("B", None, 8615)));
        assert_eq!(h.total_between("B", None, i64::MIN, i64::MAX), 5);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
