# Glasspane

An in-game overlay for Linux, in the spirit of Overwolf: hotkeys put see-through panels over the running game (play time, stats, notes, timers, guides). Rust and GTK 4 with layer-shell; every panel is an HTML page in WebKitGTK. First target: KDE Plasma 6 on Wayland.

Keep this file short: only what the next agent would get wrong without it. Delete what's outdated. No progress logs; git and PRs have those.

## Hard rules

**Safe with games and anti-cheat (EAC, BattlEye)**

- Never inject anything into a game: no Vulkan or OpenGL layers, no `LD_PRELOAD`, no reading of game memory. The overlay is its own Wayland layer-shell surface on the `overlay` layer.
- So there is no FPS counter: it would need the game's pipeline.
- Games are found through `/proc` and Steam's files. System info comes from `/sys` and `/proc`. Gear values come only from Rig Hub's status file, never from D-Bus, USB or the hardware.
- Click-through by default (empty input region). The overlay takes mouse and keyboard only while `takes_input()` is true, and Escape always gives them back.

**Panels are local, files are the user's**

- No remote URLs in a panel. Keep the CSP (`default-src 'none'`), the ephemeral network session and the blocked navigation. Text goes into a page as text (`textContent`), never as HTML.
- Guides can come from anywhere, so they are untrusted: a name from the game or the page is only compared with what is in the folder, never joined to a path, and links in there are never followed.
- The user's own panels can too. Their pages get data from Rust and must have no way to answer: never give them a message handler. Never call `evaluate_javascript` on them either: WebKit takes that for a click of the user. Don't loosen a lock in `web::UserPanel` before reading [what each one stops](docs/panels.md#the-users-own-panels-srcpanelsrs-webuserpanel).
- A file that could not be read is never saved over: play history, notes, timer presets, config.

**On the owner's PC**

- Never start the overlay on the owner's desktop. Build and test headless. To see a change, use a virtual session: [docs/testing.md](docs/testing.md).
- Unit tests use fixtures and temp folders, never the user's real files.
- No Python. Podman, never Docker.

## Build, test, release

- Arch packages: `gtk4 gtk4-layer-shell webkitgtk-6.0`. Building and installing: see README.
- Run what CI runs: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `nice -n 19 cargo test`.
- `cargo run -- --status` is safe anywhere: it prints the game, play time and Rig Hub's state for scripts, exits before GTK starts and writes nothing.
- CI runs in an Arch container because Ubuntu 24.04 has no gtk4-layer-shell package. `ci-ok` is the required check.
- `dev` is the default branch and every PR goes into it. `main` is prod: a release is a PR from `dev` into `main`. Squash or merge commits are both fine.

## Working on X? Read this first

| Working on | Read |
|---|---|
| The window, modes, hotkeys, giving input back to the game, quitting | [docs/window.md](docs/window.md) |
| Any panel or its HTML page, or a new one | [docs/panels.md](docs/panels.md) |
| Panels the user adds, or what their pages get | [docs/your-own-panels.md](docs/your-own-panels.md), then [docs/panels.md](docs/panels.md) |
| Game detection, play time, `config.ini`, saved files | [docs/data.md](docs/data.md) |
| Trying a change; what was never tried in a real game | [docs/testing.md](docs/testing.md) |
| Why something is the way it is | [docs/history.md](docs/history.md) |

## Code map

- `src/main.rs`: the window, the modes (`Overlay::apply`), hotkeys, the 2 s refresh, `--status`, saving on quit.
- `src/web.rs`: the WebViews, what Rust sends to each page, the heights of the views.
- `data/*.html`: one page per panel. `panel.html` is the info box.
- `src/game.rs`: which game runs, since when, and its Steam icon.
- `src/history.rs`: play sessions and totals. Also `atomic_write` and `resolve_links`, which the other saved files use.
- `src/config.rs`: `config.ini`.
- `src/gear.rs`: Rig Hub's status file. `src/sysinfo.rs`: uptime, load, memory, temperatures.
- `src/notes.rs`: the notes, and the file store that `timers.json` uses too.
- `src/timers.rs`, `src/guides.rs`: the data of these two panels.
- `src/panels.rs`: the user's own panels: their folders, `panel.json`, and which files a page gets. `examples/panels/` has one to copy, and a test runs it.
- `data/io.github.SusieeTheLinuxUser.Glasspane.desktop`: the portal ties the hotkeys to this app ID. Don't rename it.

## Decisions (don't "fix" these)

- The overlay can't follow the game to its monitor: Wayland doesn't tell other apps which output a window is on. It would take a KWin script. `[display] monitor` in `config.ini` picks the output instead.
- GTK 4, gtk4-layer-shell and WebKitGTK 6 were picked over smithay-client-toolkit and wry ([why](docs/history.md)).
- The app writes only `[hud] pinned` into `config.ini`. The other keys are set by hand.
- Only the pinned HUD comes back after a restart. The other panels start closed, and running timers end with Glasspane.
- The user's own panels have switches under Shift+F2 instead of a hotkey, because every global key is one less for the games ([why](docs/history.md)).
- "Session" is the age of the game's process, sleep included. The totals leave sleep out.
- "Time's up" takes no input, ignores `[hud] opacity` and stays until it is cleared. While it shows, the timers key only clears it, so it can't grab the mouse in a fight.

## Gotchas

**Window and hotkeys**

- KWin gives the keyboard back to the game only when the window leaves the screen, and GTK skips a frame with nothing to draw. So `apply` hides the window first, and `update_window` keeps it up only while something shows.
- After "Cancel" in KDE's shortcut dialog that key stays off, and KDE never asks again. The user sets it in System Settings → Shortcuts.
- glib timeouts stand still while the PC sleeps, so the timers go by the boot clock (`/proc/uptime`).
- `glib-unix` 0.22 doesn't compile without its default features. glib itself has no binding for Unix signals.
- GTK 4.24 prints a `gdkframetimings.c` warning now and then when the window comes back. Harmless.

**Panels**

- Every view goes into the window through `web::framed`. A bare WebView grows to the size of its page and never shrinks again. Only the guides go without: `guides_area` sizes them.
- A WebView takes the clicks on its transparent parts too, so the guides must never reach over the HUD.
- The view heights in `web.rs` repeat numbers from the CSS of the pages. Change both.
- New panels use `web::Page`, which loads a page on first use (about 45 MB each).

**Data**

- Wine rewrites a game's command line after the start, so it is read again on every scan.
- `eprintln!` here is our own, from the top of `main.rs`: Rust's panics when the terminal is gone, and the rest isn't saved. Keep it above the `mod` lines and never write `std::eprintln!`.
