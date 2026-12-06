//! The HTML info box: the data pushed to the page and the WebView hosting it.

use std::path::Path;

use gtk4::{gdk, glib, prelude::*};
use webkit6::prelude::*;

/// One refresh of the info box, serialized to the panel page as JSON.
#[derive(serde::Serialize)]
pub struct PanelData {
    pub title: String,
    pub session: Option<String>,
    pub totals: Option<String>,
    pub icon: Option<String>,
    pub pinned: bool,
}

/// JS snippet that pushes `data` into `window.glasspane.update` on the panel page.
pub fn update_script(data: &PanelData) -> String {
    format!(
        "window.glasspane && window.glasspane.update({});",
        serde_json::to_string(data).expect("PanelData serializes")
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

/// The WebView hosting data/panel.html. Ephemeral network session, transparent
/// background, and the page may never navigate anywhere but its initial load.
pub fn new_panel_view() -> webkit6::WebView {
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

    view.load_html(include_str!("../data/panel.html"), None);
    // ponytail: fixed size; measure document height via JS if panels grow.
    view.set_size_request(440, 110);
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
}
