//! Glasspane: a click-through overlay on the Wayland `overlay` layer.
//! A global shortcut (XDG GlobalShortcuts portal) toggles an interactive panel.

mod game;

use std::rc::Rc;

use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use futures_util::StreamExt;
use gtk4::{self as gtk, cairo, gdk, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

const APP_ID: &str = "io.github.SusieeTheLinuxUser.Glasspane";
const SHORTCUT_ID: &str = "toggle";
const DEFAULT_TRIGGER: &str = "SHIFT+F2";

const CSS: &str = "
window { background: transparent; }
window.interactive { background: rgba(0, 0, 0, 0.35); }
.panel {
  background: rgba(20, 20, 28, 0.88);
  color: #f2f2f7;
  border-radius: 12px;
  padding: 14px 22px;
  font-size: 18px;
}
";

fn main() -> glib::ExitCode {
    let app = gtk::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build);
    app.run()
}

struct Overlay {
    window: gtk::ApplicationWindow,
    panel: gtk::Box,
    label: gtk::Label,
}

impl Overlay {
    fn interactive(&self) -> bool {
        self.panel.is_visible()
    }

    /// Interactive: panel shown, whole surface takes clicks and keys.
    /// Otherwise: panel hidden, empty input region, so everything goes to the game.
    fn set_interactive(&self, on: bool) {
        if on {
            self.refresh();
            self.window.add_css_class("interactive");
        } else {
            self.window.remove_css_class("interactive");
        }
        self.panel.set_visible(on);
        self.window.set_keyboard_mode(if on {
            KeyboardMode::Exclusive
        } else {
            KeyboardMode::None
        });
        set_input_region(&self.window, on);
    }

    fn refresh(&self) {
        let text = match game::detect() {
            Some(g) => format!("{} · {}", g.name, game::format_elapsed(g.elapsed_secs)),
            None => "No game detected".to_string(),
        };
        self.label.set_text(&text);
    }
}

/// `None` = the whole surface takes input; an empty region = fully click-through.
fn set_input_region(window: &gtk::ApplicationWindow, whole: bool) {
    if let Some(surface) = window.surface() {
        surface.set_input_region((!whole).then(cairo::Region::create).as_ref());
    }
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

    let css = gtk::CssProvider::new();
    css.load_from_string(CSS);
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

    let label = gtk::Label::new(None);
    let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
    panel.add_css_class("panel");
    panel.set_halign(gtk::Align::Center);
    panel.set_valign(gtk::Align::Start);
    panel.set_margin_top(48);
    panel.append(&label);
    panel.set_visible(false);
    window.set_child(Some(&panel));

    // The surface exists only after realize (and is recreated if outputs change):
    // apply the current mode, which starts as click-through.
    window.connect_realize(|w| set_input_region(w, w.child().is_some_and(|c| c.is_visible())));
    window.present();

    let overlay = Rc::new(Overlay {
        window,
        panel,
        label,
    });

    // Escape leaves interactive mode too, so the keyboard grab is never a trap.
    let keys = gtk::EventControllerKey::new();
    let o = overlay.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape && o.interactive() {
            o.set_interactive(false);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    overlay.window.add_controller(keys);

    let o = overlay.clone();
    glib::timeout_add_seconds_local(2, move || {
        if o.interactive() {
            o.refresh();
        }
        glib::ControlFlow::Continue
    });

    let o = overlay.clone();
    let app = app.clone();
    glib::spawn_future_local(async move {
        let toggle = || o.set_interactive(!o.interactive());
        if let Err(e) = listen_for_shortcut(toggle).await {
            eprintln!("glasspane: global shortcut portal failed: {e}");
            app.quit();
        }
    });
}

async fn listen_for_shortcut(toggle: impl Fn()) -> ashpd::Result<()> {
    // Host (non-Flatpak) apps must tell the portal who they are; KDE keys shortcuts by app ID.
    if let Err(e) = ashpd::register_host_app(APP_ID.parse()?).await {
        eprintln!("glasspane: could not register app ID with the portal (continuing): {e}");
    }
    let portal = GlobalShortcuts::new().await?;
    let session = portal.create_session(Default::default()).await?;
    let shortcut = NewShortcut::new(SHORTCUT_ID, "Toggle the Glasspane overlay")
        .preferred_trigger(DEFAULT_TRIGGER);
    portal
        .bind_shortcuts(&session, &[shortcut], None, Default::default())
        .await?
        .response()?;
    let mut activated = portal.receive_activated().await?;
    while let Some(event) = activated.next().await {
        if event.shortcut_id() == SHORTCUT_ID {
            toggle();
        }
    }
    Ok(())
}
