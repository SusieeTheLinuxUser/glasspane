//! The guides panel's data: the user's own .md and .txt files in
//! `$XDG_DATA_HOME/glasspane/guides`, and in the folder in there that is named
//! after the running game. A guide can come from anywhere, so none is trusted:
//! only plain files in those two folders are opened, never a link, and the
//! page gets nothing but text to show.

use std::fs::{self, FileType};
use std::io::Read;
use std::path::{Path, PathBuf};

use gtk4::glib;
use serde::Serialize;

/// How much of a guide is shown. Even the long classic FAQs are shorter.
const MAX_BYTES: usize = 1024 * 1024;
/// Folder entries looked at, and guides in the list, so that a huge folder
/// cannot stall the overlay.
const MAX_ENTRIES: usize = 5000;
/// Headings, bold words and the like in one guide. Past this many its text
/// goes on without them: 100,000 would keep the page busy for seconds.
const MAX_PIECES: usize = 5000;

/// A part of a guide: its look on the page ("h1", "h2", "mono" or "" for normal
/// text) and its text, cut so that every second piece is bold.
pub type Block = (&'static str, Vec<String>);

/// What the panel shows.
#[derive(Debug, PartialEq, Serialize)]
pub struct Shown {
    /// The guides there are, as paths below the guides folder.
    pub names: Vec<String>,
    /// The one of them that is open; empty when there are none.
    pub current: String,
    pub blocks: Vec<Block>,
}

pub fn root() -> PathBuf {
    glib::user_data_dir().join("glasspane").join("guides")
}

/// Finds the guides for `game` and opens the one called `wanted`, else the
/// first one. Both names are only compared with what is in the folder and
/// never become part of a path: a game can be called "..", and `wanted` comes
/// from the page.
pub fn show(root: &Path, game: &str, wanted: &str) -> Shown {
    let guides = list(root, game);
    let names: Vec<String> = guides
        .iter()
        .map(|path| path.strip_prefix(root).unwrap_or(path).to_string_lossy())
        .map(String::from)
        .collect();
    let open = names.iter().position(|name| name == wanted).unwrap_or(0);
    match guides.get(open) {
        Some(path) => Shown {
            current: names[open].clone(),
            names,
            blocks: read(path),
        },
        None => Shown {
            names,
            current: String::new(),
            blocks: vec![("", vec![how_to_add(root, game)])],
        },
    }
}

/// The guides for `game`, then those for every game.
fn list(root: &Path, game: &str) -> Vec<PathBuf> {
    let game = key(game);
    let mut found = Vec::new();
    for dir in entries(root, FileType::is_dir) {
        let name = dir.file_name().unwrap_or_default().to_string_lossy();
        if !game.is_empty() && key(&name) == game {
            found.extend(entries(&dir, FileType::is_file));
        }
    }
    found.extend(entries(root, FileType::is_file));
    found.retain(|path| {
        let hidden = path
            .file_name()
            .is_none_or(|name| name.as_encoded_bytes().starts_with(b"."));
        !hidden && (has_extension(path, "md") || has_extension(path, "txt"))
    });
    found.truncate(MAX_ENTRIES);
    found
}

/// The entries of `dir` that are themselves of the wanted type, by name. A link
/// is neither a file nor a folder here, so it drops out before anything is
/// opened, and so do pipes (opening one would wait forever) and devices.
pub fn entries(dir: &Path, wanted: fn(&FileType) -> bool) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .take(MAX_ENTRIES)
        .filter(|entry| entry.file_type().is_ok_and(|t| wanted(&t)))
        .map(|entry| entry.path())
        .collect();
    found.sort_by_cached_key(|path| path.to_string_lossy().to_lowercase());
    found
}

/// The letters and digits of a name in lower case, so that the game
/// "NieR:Automata™" finds the folder "nier automata".
fn key(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn has_extension(path: &Path, wanted: &str) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(wanted))
}

fn read(path: &Path) -> Vec<Block> {
    let mut bytes = Vec::new();
    let read = fs::File::open(path)
        .and_then(|file| file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes));
    if let Err(e) = read {
        return vec![("", vec![format!("Could not read this guide: {e}")])];
    }
    let too_long = bytes.len() > MAX_BYTES;
    bytes.truncate(MAX_BYTES);
    let text = String::from_utf8_lossy(&bytes);
    // Windows Notepad starts a file with this mark.
    let text = text.trim_start_matches('\u{feff}');
    let mut blocks = if has_extension(path, "md") {
        markdown(text)
    } else {
        // Plain text guides draw their tables and maps with characters.
        vec![("mono", vec![text.to_string()])]
    };
    if too_long {
        let note = "This guide goes on, but only its first 1 MB is shown.";
        blocks.push(("h2", vec![note.to_string()]));
    }
    blocks
}

/// The part of Markdown that helps in a game: headings, **bold**, ``` blocks
/// and tables. The rest stays as typed. The result is flat, so no guide can
/// nest too deep.
fn markdown(text: &str) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    let mut pieces = 0;
    let mut code = false;
    for line in text.lines() {
        // "```like this```" on one line is text, not the start of a block.
        let fence = line.trim_start();
        if fence.starts_with("```") && !fence.trim_start_matches('`').contains('`') {
            code = !code;
            continue;
        }
        let title = line.trim_start_matches('#');
        let (mut look, mut parts) = if code || line.trim_start().starts_with('|') {
            ("mono", vec![line])
        } else {
            match line.len() - title.len() {
                1 if title.starts_with(' ') => ("h1", bold(title.trim())),
                2..=6 if title.starts_with(' ') => ("h2", bold(title.trim())),
                _ => ("", bold(line)),
            }
        };
        if pieces + parts.len() > MAX_PIECES {
            (look, parts) = ("", vec![line]);
        }
        let mut parts = parts.into_iter().map(str::to_string);
        match blocks.last_mut() {
            // The line goes on in the block before it.
            Some((last, text)) if *last == look && !look.starts_with('h') => {
                if let (Some(end), Some(first)) = (text.last_mut(), parts.next()) {
                    end.push('\n');
                    end.push_str(&first);
                }
                pieces += parts.len();
                text.extend(parts);
            }
            _ => {
                pieces += parts.len();
                blocks.push((look, parts.collect()));
            }
        }
    }
    blocks
}

/// Cuts a line at its **bold** parts: every second piece is bold. The line
/// stays whole when the marks do not pair up around words: "*****", "2 ** 3".
fn bold(line: &str) -> Vec<&str> {
    let pieces: Vec<&str> = line.split("**").collect();
    let is_text = |piece: &&str| {
        let edge = |c: char| c == '*' || c.is_whitespace();
        !piece.is_empty() && !piece.starts_with(edge) && !piece.ends_with(edge)
    };
    if pieces.len() % 2 == 1 && pieces.iter().skip(1).step_by(2).all(is_text) {
        pieces
    } else {
        vec![line]
    }
}

/// What the panel says while there are no guides.
fn how_to_add(root: &Path, game: &str) -> String {
    // No user name on a stream. Only XDG_DATA_HOME moves the folder out of the
    // home folder.
    let root = match root.strip_prefix(glib::home_dir()) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => "$XDG_DATA_HOME/glasspane/guides".to_string(),
    };
    let mut text = format!("No guides yet. Put your .md or .txt files into\n{root}");
    if !key(game).is_empty() {
        // `key` finds this folder too. One that starts with a dot is hidden.
        let folder = game.replace(|c: char| c == '/' || c.is_control(), "-");
        let folder = folder.trim_start_matches('.');
        text.push_str(&format!(
            "\n\nor, to see them only in {game}, into\n{root}/{folder}"
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A guides folder inside a folder of its own, so a test can put files
    /// next to it.
    fn temp_root(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("glasspane-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let root = dir.join("guides");
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn put(root: &Path, name: &str, text: impl AsRef<[u8]>) {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn remove(root: &Path) {
        let _ = fs::remove_dir_all(root.parent().unwrap());
    }

    /// The text of the open guide, without its looks.
    fn text(shown: &Shown) -> String {
        shown.blocks.iter().map(|(_, text)| text.concat()).collect()
    }

    #[test]
    fn a_game_gets_its_own_guides_first() {
        let root = temp_root("guides-list");
        put(&root, "tips.md", "all games");
        put(&root, "nier automata/B.TXT", "chips");
        put(&root, "nier automata/a.md", "bosses");
        put(&root, "Deadlock/haze.md", "other game");
        for not_a_guide in ["nier automata/map.png", ".tips.md", "README"] {
            put(&root, not_a_guide, "");
        }
        let shown = show(&root, "NieR:Automata™", "");
        let names = ["nier automata/a.md", "nier automata/B.TXT", "tips.md"];
        assert_eq!(shown.names, names);
        assert_eq!(
            (shown.current.as_str(), text(&shown)),
            (names[0], "bosses".into())
        );
        // The page picks one by its name.
        assert_eq!(text(&show(&root, "NieR:Automata™", names[1])), "chips");
        assert_eq!(show(&root, "Tetris", "").names, ["tips.md"]);
        remove(&root);
    }

    #[test]
    fn names_never_lead_out_of_the_folder() {
        let root = temp_root("guides-names");
        put(&root, "tips.md", "fine");
        put(&root, "Deadlock/haze.md", "fine");
        put(&root, "../secret.md", "secret");
        put(&root, "../Deadlock/secret.md", "secret");
        let outside = root.parent().unwrap().join("secret.md");
        for game in ["..", "../", ".", "/", "", "™", "../Deadlock", "Deadlock/.."] {
            for wanted in [
                "../secret.md",
                "Deadlock/../../secret.md",
                "./tips.md",
                "/etc/passwd",
                outside.to_str().unwrap(),
            ] {
                let shown = show(&root, game, wanted);
                assert_eq!(text(&shown), "fine", "{game:?} {wanted:?}");
                assert_eq!(shown.current, shown.names[0]);
                assert!(!shown.names.iter().any(|name| name.contains("secret")));
            }
        }
        remove(&root);
    }

    #[test]
    fn links_pipes_and_folders_are_not_guides() {
        use std::os::unix::{fs::symlink, net::UnixListener};
        let root = temp_root("guides-links");
        put(&root, "../private/secret.md", "secret");
        put(&root, "real.md", "fine");
        put(&root, "folder.md/x.md", "");
        put(&root, "Deadlock/deeper/x.md", "");
        symlink(root.join("../private/secret.md"), root.join("a.md")).unwrap();
        symlink("real.md", root.join("b.md")).unwrap();
        symlink("nowhere", root.join("c.md")).unwrap();
        symlink("../private", root.join("Tetris")).unwrap();
        // Stands for a pipe too: neither is a plain file.
        let _socket = UnixListener::bind(root.join("d.md")).unwrap();
        for game in ["Tetris", "Deadlock"] {
            assert_eq!(show(&root, game, "a.md").names, ["real.md"]);
        }
        // The guides folder itself may be a link: the user made that one.
        let link = root.parent().unwrap().join("link");
        symlink(&root, &link).unwrap();
        assert_eq!(show(&link, "", "").names, ["real.md"]);
        remove(&root);
    }

    #[test]
    fn markdown_gets_its_looks_and_loses_no_text() {
        let blocks = markdown(
            "# Haze **build**\r\nBuy **Toxic Bullets** first.\n- then <b>this</b>\n\n\
             ## Late\n| item | cost |\n|---|---|\n```txt\n# not a heading **here**\n```\n\
             #1 rule: rating ***** or 2 ** 3 ** 4\n####### seven\n```buy Toxic```\n**open",
        );
        let owned =
            |pieces: &[&str]| -> Vec<String> { pieces.iter().map(|p| p.to_string()).collect() };
        assert_eq!(
            blocks,
            [
                ("h1", owned(&["Haze ", "build", ""])),
                (
                    "",
                    owned(&["Buy ", "Toxic Bullets", " first.\n- then <b>this</b>\n"])
                ),
                ("h2", owned(&["Late"])),
                (
                    "mono",
                    owned(&["| item | cost |\n|---|---|\n# not a heading **here**"])
                ),
                (
                    "",
                    owned(&[
                        "#1 rule: rating ***** or 2 ** 3 ** 4\n####### seven\n```buy Toxic```\n**open"
                    ])
                ),
            ]
        );
    }

    #[test]
    fn plain_text_stays_as_it_is() {
        let root = temp_root("guides-text");
        let map = "# not a heading\n  +--+  **\n  |  |";
        put(&root, "map.txt", format!("\u{feff}{map}"));
        put(&root, "notepad.md", "\u{feff}# Title");
        put(&root, "old.txt", b"caf\xe9");
        let blocks = |name| show(&root, "", name).blocks;
        assert_eq!(blocks("map.txt"), [("mono", vec![map.to_string()])]);
        assert_eq!(blocks("notepad.md"), [("h1", vec!["Title".to_string()])]);
        assert_eq!(
            blocks("old.txt"),
            [("mono", vec!["caf\u{fffd}".to_string()])]
        );
        remove(&root);
    }

    #[test]
    fn a_hostile_guide_stays_small() {
        let root = temp_root("guides-huge");
        put(&root, "long.txt", vec![b'x'; MAX_BYTES + 1]);
        put(&root, "full.txt", vec![b'x'; MAX_BYTES]);
        let long = show(&root, "", "long.txt").blocks;
        assert_eq!(long[0].1[0].len(), MAX_BYTES);
        assert!(long[1].1[0].contains("goes on"), "the cut is not silent");
        assert_eq!(show(&root, "", "full.txt").blocks.len(), 1);
        // 100,000 looks for the page to draw: all the text, few elements.
        for line in ["# x\na\n", "**x** **x** **x**\n", "**x** ", "|\na\n"] {
            let text = line.repeat(100_000);
            let blocks = markdown(&text);
            let pieces: usize = blocks.iter().map(|(_, text)| text.len()).sum();
            assert!(pieces < MAX_PIECES + 10, "{pieces} pieces");
            let count = |text: &str| text.chars().filter(|c| "xa|".contains(*c)).count();
            let shown: usize = blocks.iter().flat_map(|(_, t)| t).map(|t| count(t)).sum();
            assert_eq!(shown, count(&text));
        }
        remove(&root);
    }

    #[test]
    fn without_guides_it_says_where_they_go() {
        let root = temp_root("guides-none");
        let shown = show(&root, ".hack//G.U.", "gone.md");
        assert_eq!((shown.names.len(), shown.current.as_str()), (0, ""));
        assert!(text(&shown).ends_with("/guides/hack--G.U."), "{shown:?}");
        // The folder it names is one it finds.
        put(&root, "hack--G.U./x.md", "found");
        assert_eq!(text(&show(&root, ".hack//G.U.", "")), "found");
        // No game, or a folder that is not there yet: no crash.
        let missing = show(&root.join("missing"), "", "");
        assert!(text(&missing).starts_with("No guides yet"));
        remove(&root);
    }

    #[test]
    fn the_hint_shows_no_user_name() {
        let home = glib::home_dir().join(".local/share/glasspane/guides");
        assert!(how_to_add(&home, "").ends_with("\n~/.local/share/glasspane/guides"));
        let other = how_to_add(Path::new("/mnt/alice/glasspane/guides"), "Deadlock");
        assert!(!other.contains("alice"), "{other}");
        assert!(other.ends_with("\n$XDG_DATA_HOME/glasspane/guides/Deadlock"));
    }
}
