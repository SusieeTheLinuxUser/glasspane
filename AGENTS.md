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

The info box is an HTML page (`data/panel.html`) in a `webkit6::WebView` since milestone 3. The native GTK box stays as a fallback: it shows until the page finishes loading, and takes over for the rest of the run if the load fails or the web process dies.

## Layout

- `src/main.rs`: layer-shell window, mode switching, GlobalShortcuts portal (`ashpd`, `async-io` runtime on the GLib main loop). Three flags drive everything through `Overlay::apply()`: `interactive` (Shift+F2: panel shown, dimmed, takes clicks and keys), `pinned` (Shift+F3: panel shown as a click-through HUD, no dimming, persisted) and `stats` (Shift+F4: stats panel shown, in-memory toggle). Panel visible = any of the three; input region and keyboard grab = `interactive` only. Escape clears `interactive` only, so closing interactive mode while pinned goes back to the HUD. `glasspane --status` prints game/session/today/week/total and the Rig Hub state and exits before GTK starts (headless; the history is read, never saved). A failed shortcut bind (KDE dialog cancelled) keeps the overlay running; launching Glasspane again retries the bind. A pin save over a config.ini with a syntax error first copies the original to `config.ini.bak`.
- `src/history.rs`: play sessions in `$XDG_DATA_HOME/glasspane/sessions.jsonl`, one JSON object per line (`game`, `app_id`, `start`, `end` in unix seconds). Saved every 30 s and on exit by an atomic rewrite (`.tmp` + fsync + rename) that follows a symlink chain to its final target (intermediate links stay intact) and keeps the file's mode; a torn line is skipped on load. Picked JSON lines over SQLite: no C build (bundled SQLite would be a slow compile), human-readable, and the file stays tiny. The same game that started before the last session's end + 60 s continues that session, so sessions never overlap and totals never double count. The start can move earlier when an earlier process is first seen in a later scan, but not while the current time is before the session's recorded end: `end` tracks the last recorded `now`, so after a clock rollback later polls can still have `now < end` for a long time, and during that whole window the recorded start is kept (a rollback must not look like an earlier process start). `today_start` / `week_start` (Monday) use the local timezone via `glib::DateTime`.
- Shutdown: `glib-unix` `unix_signal_add_local` (kept installed, so a second Ctrl+C cannot kill the save) turns SIGTERM/SIGINT (logout, Ctrl+C) into `app.quit()`, so the `shutdown` handler still saves the history. glib 0.22 itself has no signal binding, and `glib-unix` with `default-features = false` does not compile (0.22.8), so keep its defaults.
- `src/config.rs`: settings in `$XDG_CONFIG_HOME/glasspane/config.ini` (glib `KeyFile`, atomic save). Holds `[hud] pinned` (written by Shift+F3), plus hand-set keys the app never writes: `[display] monitor` (a connector name like `DP-1`; an unknown name prints the connected connectors and falls back to the default output), `[hud] position` (`top-center` default; also `top-left`, `top-right`, `bottom-center`, `bottom-left`, `bottom-right` — moves the panel box inside the full-size window) and `[hud] opacity` (0.0-1.0, default 1.0, clamped — scales the panel background alphas in the native CSS and in every HTML page). Comment lines may start with `#` or `;` (a `;` inside a value is a list separator): glib's parser only knows `#` and stops at a `;` line, so after a parse error the file is reloaded with `;` lines turned into `#` lines.
- `src/game.rs`: game detection from `/proc` + Steam manifests, session time formatting, game icon lookup (`steam_icon`: the top-level `<40 hex>.jpg` 32x32 file in `<steam root>/appcache/librarycache/<appid>/`; other art there has fixed names or sits in hex-named subfolders). Unit tests live here.
- `data/*.desktop`: desktop entry. The portal ties shortcuts to the app ID `io.github.SusieeTheLinuxUser.Glasspane`.
- `src/web.rs` + `data/panel.html`: the HTML info box. Rust pushes a `PanelData` JSON (serde_json, so text is escaped) into `window.glasspane.update()` on every refresh; the page sets text with `textContent` only. Panels are local-only: ephemeral network session, a CSP meta tag (`default-src 'none'`, images only as `data:` URIs, so the Steam icon is base64-inlined), and `decide-policy` blocks every navigation except the initial `about:blank` page and every new window. Keep it that way: no remote URLs in panels.
- `src/gear.rs` + `data/gear.html`: the "Gear" panel, a second webview under the info box showing Rig Hub's status (headset battery, cooler liquid temp, pump/fan RPM, CPU temp, mouse DPI). Its only data source is Rig Hub's read-only status file `rig-hub-status.json` — XDG_RUNTIME_DIR when that is an absolute path to a directory, else `${XDG_CACHE_HOME:-$HOME/.cache}/rig-hub` (the same file Rig Hub's KDE widget polls); no D-Bus/USB/hardware access, and the fallback dir is never created. The file is rewritten only when values change and outlives Rig Hub, so it counts as live while its mtime is fresh (< 10 s; a future mtime only within a 5 s skew) or a `rig-hub` process exists in `/proc` (the widget's `pgrep -x` check); missing, oversized (> 1 MiB), garbled or stale-without-process means the panel shows "Rig Hub not running". Rust pushes a `GearData` JSON into `window.gear.update()` on the same ~2 s refresh, skipping no-change pushes, and resizes the view to the row count (`web::gear_view_height`, matching gear.html's fixed line-heights, capped at 480 px; past the cap the gear page scrolls the extra rows) so added rows are never silently clipped; if the gear webview fails to load it is hidden for the rest of the run (no native fallback). The parser's unit tests read fixtures from `tests/fixtures/`, never the user's real file.
- `src/sysinfo.rs`: the stats panel's System section, read only from `/sys` and `/proc` — uptime/load/memory from `/proc`, CPU and GPU temperatures from `/sys/class/hwmon` (`tempN_input` + `tempN_label` under each hwmon device's `name`, preferring package labels like "Package id 0"/"Tctl" for the CPU and "edge" for the GPU). No FPS counter: that would need the game's pipeline. No injection. Every read is size-capped and failure-tolerant; a missing sensor or file just omits its row. The parsers take paths/text as parameters and are unit-tested against fake hwmon trees in temp dirs.
- `src/web.rs` + `data/stats.html`: the stats panel, a third webview under the gear panel toggled by the `stats` shortcut (Shift+F4). Rust pushes a `StatsData` JSON (header clock, per-game rows from `history::per_game_totals`, a "Recent sessions" section from `history::recent_sessions` — the five newest sessions, `end` clipped at now, each with its length and a "Today 18:32"/"Yesterday 21:05"/"Mon 08 Dec 21:05" start label from `history::session_when` in the local timezone — system rows from `sysinfo::collect`, opacity, pinned; the page renders Play time, then System, then Recent sessions, so past the 480 px cap the recent rows are the ones that scroll out of view) into `window.stats.update()` on the same ~2 s refresh, skipping no-change pushes, and resizes the view to the content (`web::stats_view_height`, matching stats.html's fixed line-heights, capped at 480 px; past the cap the stats page scrolls) so added rows are never silently clipped; if the stats webview fails to load it is hidden for the rest of the run (no native fallback). Same local-only rules as the other pages (ephemeral session, CSP, no navigation).

## Build and run

- Arch deps: `sudo pacman -S --needed gtk4 gtk4-layer-shell webkitgtk-6.0`.
- `cargo build --release`, then `install -Dm755 target/release/glasspane ~/.local/bin/glasspane` (the desktop entry runs `glasspane` from `PATH`).
- `install -Dm644 data/io.github.SusieeTheLinuxUser.Glasspane.desktop ~/.local/share/applications/io.github.SusieeTheLinuxUser.Glasspane.desktop` so the portal can match the app ID and the launcher shows Glasspane.
- Run `glasspane` from a Plasma Wayland session (or pick it in the app launcher).
- First run: KDE asks to confirm the shortcuts (defaults **Shift+F2** interactive panel, **Shift+F3** pin HUD, **Shift+F4** stats panel). A newly added shortcut triggers that confirm once more. Change it later in System Settings → Shortcuts → Glasspane.
- Agents: never launch the overlay on the user's desktop. Build and test headless (`nice -n 19 cargo test`).
- CI (`.github/workflows/ci.yml`) runs fmt, clippy and tests in an `archlinux` container because Ubuntu 24.04 has no gtk4-layer-shell package. `ci-ok` is the required check.

## Branches

`dev` is the default branch and every PR goes into it. `main` is prod; a release is a PR from `dev` into `main`. Squash or merge commits are both fine.

## Status

- Play history compares wall time with Linux monotonic time on every poll. Gaps over 60 s beyond awake time split sessions. A gap always starts a new session, even after a clock rollback. If a scan misses the game, a final `pending_resume` JSON line holds the boundary until the next game observation. The optional session field `resume_at` prevents later scans and overlay restarts from restoring the gap. The Session label still shows process age. Sleep before the first poll cannot be inferred.

- 2026-12-02: repo created.
- 2026-12-02: milestone 1 (proof of concept) code done: click-through overlay, Shift+F2 toggles a panel showing "Game · 2h 13m". Not yet tried on a real desktop.
  - Session time = since the game's earliest process started (`/proc/<pid>/stat`), so it survives overlay restarts.
  - Known gaps: Escape also closes interactive mode.
- 2026-12-02: milestone 1 tested live in Deadlock by the user: works.
- 2026-12-02: milestone 2 pinned HUD: Shift+F3 pins the info box as a click-through HUD (no dimming, all input goes to the game). The pinned state survives restarts.
- 2026-12-02: play time history: sessions are tracked every 30 s even while the panel is hidden; the info box shows "Today … · This week …" for the running game.
- 2026-12-02: nicer info box: game icon (from the Steam library cache) next to the name, "Session …" and "Today … · This week …". The icon is loaded once per game; if Steam has not cached it yet, it shows from the next game launch.
- 2026-12-02: milestone 3 first HTML panel: the info box is rendered by WebKitGTK 6 from a local page fed by Rust, with the native box as fallback. Not yet tried on a real desktop.
- 2026-12-02: monitor setting: `[display] monitor = DP-1` in config.ini picks the output. Following the game's monitor automatically is not possible: Wayland does not tell other apps which output a window is on (it would need a KWin script).
- 2026-12-04: bug sweep: the HTML panel title is one line with an ellipsis (a wrapped title pushed the totals out of the fixed 110 px view); SIGTERM/SIGINT now quit cleanly so the last play time is saved. Open question, not checked on a real desktop: whether Escape still reaches the window's key controller while the WebView has keyboard focus.
- 2026-12-05: bug sweep: Wine games whose truncated `comm` is cut mid-UTF-8 character are detected again (`stat`/`comm` read as bytes, converted lossily); a backwards clock step can no longer store an inverted session that let a later session overlap; the overlay now logs and quits when the shortcut portal closes its session instead of running on with dead hotkeys.
- 2026-12-06: release 0.1.0 review fixes: Escape is caught in the capture phase, so a focused WebView cannot swallow it (still not checked on a real desktop); the shortcut portal streams are subscribed before binding and missing bound shortcuts are logged; saving `pinned` writes through a symlinked config.ini; week start is right on a day whose midnight DST skips.
- 2026-12-06: gear panel: a second HTML panel under the info box shows Rig Hub's `rig-hub-status.json` (read-only) every ~2 s, with "Rig Hub not running" for a missing, garbled, or stale file with no rig-hub process. Not yet tried on a real desktop.
- 2026-12-07: SubQ audit fixes: gear rows past the 480 px cap scroll in the gear page and the gear box is centered under the info box; history saves write through a symlinked `sessions.jsonl` and keep its file mode; a status-file mtime in the future only counts as fresh within a 5 s skew; a session's start can move earlier when an earlier process is first seen late (still never overlapping the previous session).
- 2026-12-09: v0.2.0 HUD settings: `[hud] position` (top/bottom × left/center/right, default top-center) and `[hud] opacity` (0.0-1.0, default 1.0) in config.ini, hand-set like `[display] monitor`; position moves the panel box, opacity scales the panel background alphas in the native CSS and all HTML pages. Not yet tried on a real desktop.
- 2026-12-09: v0.2.0 stats panel: Shift+F4 toggles a third HTML panel (data/stats.html) with per-game totals from sessions.jsonl (today / this week / all time, running game highlighted), fed by `history::per_game_totals`. Not yet tried on a real desktop.
- 2026-12-09: v0.2.0 system info in the stats panel: clock, uptime, load, memory and CPU/GPU temperatures read from /sys and /proc only (src/sysinfo.rs); no FPS counter. Not yet tried on a real desktop.
- 2026-12-09: v0.2.0 `glasspane --status`: prints game/session/today/week/total and the Rig Hub state, exits before GTK starts; the history is read, never saved. Ran headless in tests; not yet tried on a real desktop.
- 2026-12-16: stats panel: a "Recent sessions" section under the per-game totals lists the five most recent sessions (game, duration, Today/Yesterday/date start label), fed by `history::recent_sessions` and `history::session_when`. Not yet tried on a real desktop.
