//! The HTML panels: the data pushed to each page and the WebViews hosting them.

use std::path::Path;

use gtk4::{gdk, glib, prelude::*};
use webkit6::prelude::*;

use crate::{game, history};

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

/// The HTML info box (data/panel.html).
pub fn new_panel_view() -> webkit6::WebView {
    new_view(include_str!("../data/panel.html"), 440, 110)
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

/// One refresh of the stats panel, serialized to the stats page as JSON.
#[derive(serde::Serialize)]
pub struct StatsData {
    /// Local wall clock ("15:04:05") shown in the header.
    pub clock: String,
    pub games: Vec<StatsGame>,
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

/// The stats panel (data/stats.html): play totals plus system info.
/// Starts at the empty height; `refresh_stats` resizes it to the content.
pub fn new_stats_view() -> webkit6::WebView {
    new_view(
        include_str!("../data/stats.html"),
        340,
        stats_view_height(0, 0, true),
    )
}

/// Height of the stats view for a payload, matching data/stats.html's CSS:
/// 20 px padding + 18 px header + 4 px list margin, then 20 px per section
/// label, 36 px per game row (4 px margin + 18 px name line + 14 px sub line)
/// or 20 px for the "No play history yet" line, and 18 px per system row.
/// Capped so a long game list cannot cover the screen; stats.html scrolls
/// whatever does not fit under the cap.
pub fn stats_view_height(games: usize, system: usize, empty: bool) -> i32 {
    const PAD_HEAD_MARGIN: i32 = 20 + 18 + 4;
    const SECTION: i32 = 20;
    const GAME: i32 = 36;
    const EMPTY: i32 = 20;
    const SYS: i32 = 18;
    const MAX: i32 = 480;
    let mut body = SECTION;
    body += if empty { EMPTY } else { games as i32 * GAME };
    if system > 0 {
        body += SECTION + system as i32 * SYS;
    }
    (PAD_HEAD_MARGIN + body).min(MAX)
}

/// The WebView hosting a panel page. Ephemeral network session, transparent
/// background, and the page may never navigate anywhere but its initial load.
fn new_view(html: &str, width: i32, height: i32) -> webkit6::WebView {
    let settings = webkit6::Settings::new();
    settings.set_enable_javascript(true);
    settings.set_enable_developer_extras(false);
    settings.set_allow_file_access_from_file_urls(false);
    settings.set_allow_universal_access_from_file_urls(false);
    settings.set_enable_page_cache(false);

    let session = webkit6::NetworkSession::new_ephemeral();
    let view = webkit6::WebView::builder()
        .network_session(&session)
        .settings(&settings)
        .build();
    view.set_background_color(&gdk::RGBA::TRANSPARENT);

    // Only our own page (about:blank) may load: no other navigation, no new
    // windows. Responses only follow an allowed navigation, so they pass.
    view.connect_decide_policy(|_, decision, kind| {
        let uri = decision
            .clone()
            .downcast::<webkit6::NavigationPolicyDecision>()
            .ok()
            .and_then(|nav| nav.navigation_action())
            .and_then(|action| action.request())
            .and_then(|request| request.uri());
        let allowed = match kind {
            webkit6::PolicyDecisionType::NavigationAction => uri.as_deref() == Some("about:blank"),
            webkit6::PolicyDecisionType::Response => true,
            _ => false,
        };
        if allowed {
            decision.use_();
        } else {
            decision.ignore();
        }
        true
    });

    view.load_html(html, None);
    // ponytail: fixed size; measure document height via JS if panels grow.
    view.set_size_request(width, height);
    view
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn stats_update_script_pushes_games_and_escapes() {
        let data = StatsData {
            clock: "15:04:05".to_string(),
            games: vec![StatsGame {
                name: "Game </script> \"q\"".to_string(),
                today: "30m".to_string(),
                week: "5h 2m".to_string(),
                total: "61h 9m".to_string(),
                current: true,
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
        assert_eq!(back["system"][0], serde_json::json!(["CPU temp", "61 °C"]));
        assert_eq!(back["opacity"], 0.8);
        assert_eq!(back["pinned"], false);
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
        // empty history, no system rows: pad+head+margin + section + empty line
        assert_eq!(stats_view_height(0, 0, true), 42 + 20 + 20);
        // 2 games + 5 system rows: 42 + 20 + 2*36 + 20 + 5*18 = 244
        assert_eq!(stats_view_height(2, 5, false), 244);
        // 1 game, no system rows: 42 + 20 + 36
        assert_eq!(stats_view_height(1, 0, false), 98);
        // capped, not unbounded
        assert_eq!(stats_view_height(1000, 1000, false), 480);
    }

    #[test]
    fn stats_html_is_self_contained() {
        let html = include_str!("../data/stats.html");
        assert!(html.contains(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'\">"
        ));
        assert!(html.contains("No play history yet"));
        assert!(!html.contains("http://"));
        assert!(!html.contains("https://"));
        assert!(!html.contains("innerHTML"));
        // The box background alpha scales with the pushed opacity, and rows
        // past the 480 px view cap scroll inside #list.
        assert!(html.contains("data.opacity"));
        assert!(html.contains("overflow-y: auto"));
    }
}
