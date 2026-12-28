//! The user's own panels: every folder in `$XDG_DATA_HOME/glasspane/panels` is
//! one, with an `index.html` and maybe a `panel.json`. Like a guide, a panel can
//! come from anywhere, so none is trusted: it gets the plain files of its own
//! folder, never anything through a link. What its page may do is in `web.rs`.

use std::ffi::OsStr;
use std::fs::{self, FileType};
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use gtk4::glib;
use serde::Deserialize;

use crate::config::HudPosition;
use crate::{guides, timers};

/// Enough for any `panel.json`, and little enough to read at once.
const MAX_BYTES: u64 = 64 * 1024;

#[derive(Debug, PartialEq)]
pub struct Panel {
    /// The real path, which is what `file` needs.
    pub folder: PathBuf,
    pub manifest: Manifest,
    /// Why `panel.json` could not be used; `manifest` is the default one then.
    pub problem: Option<String>,
}

/// The `panel.json`. Every key may be missing, and so may the file.
#[derive(Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Manifest {
    /// What the user sees; the name of the folder when it is missing.
    pub name: String,
    pub width: i32,
    pub height: i32,
    pub position: HudPosition,
}

impl Default for Manifest {
    fn default() -> Manifest {
        Manifest {
            name: String::new(),
            width: 300,
            height: 150,
            // Free in the default layout: the HUD is in the middle and the
            // guides are at the right.
            position: HudPosition::TopLeft,
        }
    }
}

pub fn root() -> PathBuf {
    glib::user_data_dir().join("glasspane").join("panels")
}

/// The panels in `root`, sorted by folder. Only `root` itself may be a link.
pub fn list(root: &Path) -> Vec<Panel> {
    let Ok(root) = root.canonicalize() else {
        return Vec::new();
    };
    guides::entries(&root, FileType::is_dir)
        .into_iter()
        .filter(|folder| !folder_name(folder).starts_with('.'))
        .map(read)
        .collect()
}

/// The panel in a folder from `list`, as its files are now.
pub fn read(folder: PathBuf) -> Panel {
    let (mut manifest, problem) = match manifest(&folder) {
        Ok(manifest) => (manifest, None),
        Err(problem) => (Manifest::default(), Some(problem)),
    };
    manifest.name = timers::clean(manifest.name.trim());
    if manifest.name.is_empty() {
        manifest.name = timers::clean(&folder_name(&folder));
    }
    // A size far off the screen would only trouble GTK.
    manifest.width = manifest.width.clamp(20, 4000);
    manifest.height = manifest.height.clamp(20, 4000);
    Panel {
        folder,
        manifest,
        problem,
    }
}

fn folder_name(folder: &Path) -> String {
    let name = folder.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

fn manifest(folder: &Path) -> Result<Manifest, String> {
    let Some(path) = file(folder, "/panel.json") else {
        return match fs::symlink_metadata(folder.join("panel.json")) {
            Ok(_) => Err("this is a link or not a file at all".to_string()),
            Err(_) => Ok(Manifest::default()),
        };
    };
    let mut text = String::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX_BYTES).read_to_string(&mut text))
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

/// The file a page asks for, by the path in its address ("/pictures/a%20b.png"):
/// a plain file inside `folder`, else nothing.
pub fn file(folder: &Path, path: &str) -> Option<PathBuf> {
    // As bytes: "%FF" is no text, and glib panics on that in a debug build.
    let path = glib::Uri::unescape_bytes(path, None).ok()?;
    // An absolute path would replace the folder here, so look at what came out.
    // A path with a link or ".." in it is not the real path of anything.
    let file = folder.join(OsStr::from_bytes(path.strip_prefix(b"/")?));
    let own = file.starts_with(folder) && file.canonicalize().is_ok_and(|real| real == file);
    (own && file.is_file()).then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{fs::symlink, net::UnixListener};

    /// A panels folder inside a folder of its own, so a test can put files
    /// next to it.
    fn temp_root(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("glasspane-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let root = dir.join("panels");
        fs::create_dir_all(&root).unwrap();
        root.canonicalize().unwrap()
    }

    fn put(root: &Path, name: &str, text: &str) {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn remove(root: &Path) {
        let _ = fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn every_folder_is_a_panel() {
        let root = temp_root("panels-list");
        assert_eq!(list(&root), []);
        assert_eq!(list(&root.join("nowhere")), []);
        put(&root, "boss clock/index.html", "");
        put(
            &root,
            "Aim/panel.json",
            r#"{ "name": "Aim trainer", "width": 90000, "height": 0, "position": "bottom-right" }"#,
        );
        for not_a_panel in ["index.html", ".git/index.html"] {
            put(&root, not_a_panel, "");
        }
        let shown: Vec<_> = list(&root)
            .into_iter()
            .map(|p| {
                let m = p.manifest;
                (p.folder, m.name, m.width, m.height, m.position, p.problem)
            })
            .collect();
        assert_eq!(
            shown,
            [
                (
                    root.join("Aim"),
                    "Aim trainer".to_string(),
                    4000,
                    20,
                    HudPosition::BottomRight,
                    None
                ),
                (
                    root.join("boss clock"),
                    "boss clock".to_string(),
                    300,
                    150,
                    HudPosition::TopLeft,
                    None
                ),
            ]
        );
        remove(&root);
    }

    #[test]
    fn a_broken_manifest_says_what_is_wrong() {
        let root = temp_root("panels-manifest");
        for (text, message) in [
            ("", "EOF while parsing a value at line 1 column 0"),
            ("{ \"width\": 300,\n }", "trailing comma at line 2 column 2"),
            (
                "{ \"postion\": \"top-left\" }",
                "unknown field `postion`, expected one of `name`, `width`, `height`, `position`",
            ),
            (
                "{ \"position\": \"middle\" }",
                "unknown variant `middle`, expected one of `top-center`, `top-left`, `top-right`, `bottom-center`, `bottom-left`, `bottom-right`",
            ),
            ("{ \"width\": \"300\" }", "invalid type: string \"300\""),
        ] {
            put(&root, "clock/panel.json", text);
            let panel = list(&root).remove(0);
            let problem = panel.problem.unwrap();
            assert!(problem.starts_with(message), "{text}: {problem}");
            // It is still there, to be opened and to say so.
            assert_eq!(panel.manifest.name, "clock");
        }
        // Repaired while the list shows: the next opening sees it.
        let folder = list(&root).remove(0).folder;
        put(&root, "clock/panel.json", "{ \"width\": 200 }");
        let panel = read(folder);
        assert_eq!((panel.manifest.width, panel.problem), (200, None));
        // Glib panics on a NUL in a debug build, and it is legal in JSON.
        put(&root, "clock/panel.json", r#"{ "name": " a\u0000\nb " }"#);
        assert_eq!(list(&root).remove(0).manifest.name, "ab");
        // One that never ends must not fill the memory.
        put(&root, "clock/panel.json", &" ".repeat(1 << 20));
        assert!(list(&root).remove(0).problem.is_some());
        remove(&root);
    }

    #[test]
    fn a_page_gets_only_plain_files_of_its_own_folder() {
        let root = temp_root("panels-files");
        put(&root, "../secret.txt", "secret");
        put(&root, "other/index.html", "");
        put(&root, "clock/index.html", "");
        put(&root, "clock/pictures/a b.png", "");
        let folder = root.join("clock");
        for (path, own) in [
            ("/index.html", "index.html"),
            ("/pictures/a%20b.png", "pictures/a b.png"),
        ] {
            assert_eq!(file(&folder, path), Some(folder.join(own)), "{path}");
        }

        symlink("index.html", folder.join("link.html")).unwrap();
        symlink("../../secret.txt", folder.join("secret.txt")).unwrap();
        symlink("/etc", folder.join("etc")).unwrap();
        // Stands for a pipe too, which would block whoever opens it.
        let _socket = UnixListener::bind(folder.join("socket")).unwrap();
        let outside = root.parent().unwrap().join("secret.txt");
        assert!(outside.is_file());
        let outside = outside.to_str().unwrap();
        for path in [
            "",
            "/",
            "/nothing.html",
            "/pictures",
            "index.html",
            "/../other/index.html",
            "/../../secret.txt",
            "/%2e%2e/%2E%2E/secret.txt",
            "/..%2f..%2fsecret.txt",
            "/pictures/../../../secret.txt",
            // Even a way that ends inside.
            "/pictures/../index.html",
            "/link.html",
            "/secret.txt",
            "/etc/passwd",
            "/index.html%00.png",
            "/%FF.png",
            &format!("/{outside}"),
            &outside.replace('/', "%2f"),
            &format!("/{}", outside.replace('/', "%2F")),
        ] {
            assert_eq!(file(&folder, path), None, "{path}");
        }
        remove(&root);
    }

    #[test]
    fn links_are_not_panels() {
        let root = temp_root("panels-links");
        put(&root, "../private/index.html", "");
        put(&root, "../private/panel.json", "{ \"name\": \"secret\" }");
        put(&root, "clock/index.html", "");
        symlink("../private", root.join("aim")).unwrap();
        symlink("clock", root.join("again")).unwrap();
        // The manifest is not read through a link either, and says so.
        symlink(
            "../../private/panel.json",
            root.join("clock").join("panel.json"),
        )
        .unwrap();
        let found = list(&root);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].manifest.name, "clock");
        assert!(found[0].problem.as_ref().unwrap().contains("link"));

        // The panels folder itself may be one: the user made that. The files
        // in there are still found.
        let link = root.parent().unwrap().join("link");
        symlink(&root, &link).unwrap();
        let folder = &list(&link)[0].folder;
        assert!(file(folder, "/index.html").is_some());
        remove(&root);
    }
}
