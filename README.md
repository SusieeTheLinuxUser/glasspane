# Glasspane

An in-game overlay for Linux, in the spirit of Overwolf. Press a hotkey and see-through panels show up on top of your game: stats, notes, timers, guides.

**Status:** early proof of concept. See AGENTS.md for how to build and run it.

## How it works (plan)

- Panels live in a Wayland layer-shell window above the game. Glasspane never injects into the game, so anti-cheat (EAC, BattlEye) has nothing to flag.
- Clicks pass through to the game until you open the overlay with the hotkey.
- Panels are small web pages (HTML/JS), so anyone can make one.
- Gear panel: while [Rig Hub](https://github.com/SusieeTheLinuxUser/rig-hub) runs, the overlay also shows your gear — headset battery, cooler liquid temp, pump/fan RPM, CPU temp, mouse DPI — read from Rig Hub's status file (`rig-hub-status.json` in `$XDG_RUNTIME_DIR`, fallback `~/.cache/rig-hub`). Read-only; shows "Rig Hub not running" when the file is missing, stale or unreadable.
- Written in Rust. KDE Plasma 6 on Wayland is the first target.

## License

MIT, see [LICENSE](LICENSE).
