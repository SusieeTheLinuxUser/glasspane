# Glasspane

An in-game overlay for Linux, in the spirit of Overwolf. Press a hotkey and see-through panels show up on top of your game: stats, notes, timers, guides.

**Status:** early proof of concept. To build and run it, see [Install](#install).

## How it works

- Panels live in a Wayland layer-shell window above the game. Glasspane never injects into the game, so anti-cheat (EAC, BattlEye) has nothing to flag.
- Clicks pass through to the game until you open the overlay with the hotkey.
- Panels are small web pages (HTML/JS), so anyone can make one: put a folder with an `index.html` into `~/.local/share/glasspane/panels/`, press **Shift+F2** and tick it. No building, no restart. Your panel gets the game, the play time and your gear to show. It cannot reach the internet, your other files or Glasspane's own panels. See [Make your own panel](docs/your-own-panels.md).
- **Shift+F2** toggles the interactive panel (game, session, today/week totals); **Shift+F3** pins it as a click-through HUD; **Shift+F4** shows the stats panel; **Shift+F5** shows an editable notes panel; **Shift+F6** opens the timers; **Shift+F7** shows your guides.
- Stats panel: per-game play totals (today / this week / all time) from `~/.local/share/glasspane/sessions.jsonl`, the five most recent sessions (game, duration, when you started), plus system info — clock, uptime, load, memory, CPU/GPU temperatures — read from `/sys` and `/proc` only (no FPS counter; that would need the game's pipeline).
- Notes panel: **Shift+F5** opens a small editable text panel; the notes are saved to `~/.local/share/glasspane/notes.txt` every 30 s, when the panel is closed and on exit (atomic write, so a crash never tears the file).
- Timers panel: **Shift+F6** opens a stopwatch and your countdowns. Add your own with a name and a length; they are saved to `~/.local/share/glasspane/timers.json`. Start one, close the panel and play on: with the HUD pinned, running timers stay on screen as small rows. When a countdown ends, a pulsing "time's up" box shows over the game, also with every panel closed. It stays until you press **Shift+F6**, and that press only clears it. Timers stay right while the PC sleeps, but they stop when Glasspane quits.
- Guides panel: **Shift+F7** shows your own guide files at the side of the screen, and they stay there while you play. Put `.md` or `.txt` files into `~/.local/share/glasspane/guides/`. Files in a folder in there that is named after a game, like `guides/Deadlock/`, show only in that game, before the others. Press **Shift+F2** for the mouse, to scroll or to pick another guide. On a small screen, put the HUD in a corner (see below) to give a wide guide more room. Headings, bold text, tables and code blocks get their look and the rest shows as typed. A guide is only ever text, so one from the internet cannot load pictures, open links or run anything. Edits show up by themselves.
- Gear panel: while [Rig Hub](https://github.com/SusieeTheLinuxUser/rig-hub) runs, the overlay also shows your gear — headset battery, cooler liquid temp, pump/fan RPM, CPU temp, mouse DPI — read from Rig Hub's status file (`rig-hub-status.json` in `$XDG_RUNTIME_DIR`, fallback `~/.cache/rig-hub`). Read-only; shows "Rig Hub not running" when the file is missing, stale or unreadable.
- HUD position and opacity: set `[hud] position = bottom-left` and `[hud] opacity = 0.8` in `~/.config/glasspane/config.ini` (hand-edited, like `[display] monitor = DP-1`; the allowed values are in [docs/data.md](docs/data.md#settings-configini)).
- `glasspane --status` prints the detected game, session, today/week/total and the Rig Hub state as text and exits — for scripts and status panels.
- Written in Rust. KDE Plasma 6 on Wayland is the first target.

## Install

Arch deps:

```sh
sudo pacman -S --needed rust pkgconf gtk4 gtk4-layer-shell webkitgtk-6.0
```

Build and install the binary and the desktop entry (the desktop entry is what lets the shortcuts portal match the app ID, so the hotkeys bind):

```sh
cargo build --release
install -Dm755 target/release/glasspane ~/.local/bin/glasspane
install -Dm644 data/io.github.SusieeTheLinuxUser.Glasspane.desktop ~/.local/share/applications/io.github.SusieeTheLinuxUser.Glasspane.desktop
```

`~/.local/bin` must be on `PATH` — both the `glasspane` command and the desktop entry resolve the binary through `PATH`.

Run `glasspane` from a Plasma Wayland session (or pick it in the app launcher). First run: KDE asks to confirm the shortcuts (defaults **Shift+F2** interactive panel, **Shift+F3** pin HUD, **Shift+F4** stats panel, **Shift+F5** notes panel, **Shift+F6** timers panel, **Shift+F7** guides panel); change them later in System Settings → Shortcuts → Glasspane. After an update KDE asks once more for each new shortcut. If you press Cancel there, that key stays off until you set it in the same place.

## License

MIT, see [LICENSE](LICENSE).
