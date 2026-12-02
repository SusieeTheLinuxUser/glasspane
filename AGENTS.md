# AGENTS.md

Notes for coding agents and fresh sessions working on Glasspane.

## What this is

An Overwolf-style in-game overlay for Linux. Rust. First target: KDE Plasma 6, Wayland.

## Design rules

- **No injection into games.** No Vulkan/OpenGL layers, no LD_PRELOAD, no reading game memory. The overlay is its own Wayland layer-shell surface on the `overlay` layer. This keeps anti-cheat games (EAC, BattlEye) safe.
- Click-through by default (empty input region). A global hotkey (XDG GlobalShortcuts portal) toggles interactive mode.
- Panels are HTML/JS pages rendered in a webview.
- Game detection: read `/proc`. For Proton/Wine games the real `.exe` is in the command line, and Wine rewrites argv after start, so re-read it on every poll.
- No Python. Podman, never Docker.

## UI stack: gtk4 + gtk4-layer-shell (+ webkit6 for HTML panels)

Options weighed (2026-12-02):

- **(a) gtk4 + gtk4-layer-shell + webkit6** — picked.
  - Layer-shell, input regions and keyboard modes are one call each (`gtk4-layer-shell` crate, `gdk::Surface::set_input_region`).
  - WebKitGTK 6 is a GTK4 widget, so HTML panels drop into the same window later. Maintained gtk-rs bindings.
  - Cost: system libs (gtk4, gtk4-layer-shell, later webkitgtk-6.0) must be installed.
- (b) smithay-client-toolkit + own rendering: full control, but we'd write text, layout and input ourselves, and there's no webview to host HTML panels. Too much work for the "panels are web pages" goal.
- (c) wry/webkit2gtk + gtk3 layer-shell: wry is nice, but it's stuck on GTK3, and the gtk3-rs bindings are unmaintained. A dead end.

Milestone 1 panel is a native GTK label (simplest). webkit6 is not a dependency yet; add it when the first HTML panel lands.

## Layout

- `src/main.rs`: layer-shell window, click-through/interactive switching, GlobalShortcuts portal (`ashpd`, `async-io` runtime on the GLib main loop).
- `src/game.rs`: game detection from `/proc` + Steam manifests, session time formatting. Unit tests live here.
- `data/*.desktop`: desktop entry. The portal ties shortcuts to the app ID `io.github.SusieeTheLinuxUser.Glasspane`.

## Build and run

- Arch deps: `sudo pacman -S --needed gtk4 gtk4-layer-shell`.
- `cargo build --release`, then `install -Dm755 target/release/glasspane ~/.local/bin/glasspane` (the desktop entry runs `glasspane` from `PATH`).
- `install -Dm644 data/io.github.SusieeTheLinuxUser.Glasspane.desktop ~/.local/share/applications/` so the portal can match the app ID and the launcher shows Glasspane.
- Run `glasspane` from a Plasma Wayland session (or pick it in the app launcher).
- First run: KDE asks to confirm the shortcut (default **Shift+F2**). Change it later in System Settings → Shortcuts → Glasspane.
- Agents: never launch the overlay on the user's desktop. Build and test headless (`nice -n 19 cargo test`).
- CI (`.github/workflows/ci.yml`) runs fmt, clippy and tests in an `archlinux` container because Ubuntu 24.04 has no gtk4-layer-shell package. `ci-ok` is the required check.

## Branches

`dev` is the default branch and every PR goes into it. `main` is prod; a release is a PR from `dev` into `main`. Squash or merge commits are both fine.

## Status

- 2026-12-02: repo created.
- 2026-12-02: milestone 1 (proof of concept) code done: click-through overlay, Shift+F2 toggles a panel showing "Game · 2h 13m". Not yet tried on a real desktop.
  - Session time = since the game's earliest process started (`/proc/<pid>/stat`), so it survives overlay restarts.
  - Known gaps: only one monitor (the compositor's default output); Escape also closes interactive mode.
