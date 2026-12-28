# Why things are the way they are

Dated notes that still explain a choice or a guard in the code. Not a progress log: git and the PRs have that.

## Choices

**2026-12-02: GTK 4 + gtk4-layer-shell + WebKitGTK 6.** Three ways were weighed:

- This one: layer-shell, input regions and keyboard modes are one call each. WebKitGTK 6 is a GTK 4 widget, so HTML panels sit in the same window. The Rust bindings are maintained. The price is that these libraries must be installed.
- smithay-client-toolkit with our own drawing: full control, but we would write text, layout and input ourselves, and there is no web view for HTML panels.
- wry on GTK 3: nice, but stuck on GTK 3, and nobody maintains the GTK 3 bindings for Rust.

**2026-12-02: play time as JSON lines, not SQLite.** No C code to compile, a person can read the file, and it stays tiny.

**2026-12-26: a switch for each of the user's own panels, in the overlay.** Three ways to open them were weighed:

- This one: no new hotkey, and each panel by itself. The price is one click more.
- A hotkey that shows all of them: it takes one more key from every game, KDE asks the user about it, and it is all or nothing.
- All of them whenever the HUD shows: the least code, but every panel would cost a web process all the time.

## Bugs behind the guards

| Date | What went wrong | What guards it now |
|---|---|---|
| 2026-12-04, 2026-12-21 | Logging out, Ctrl+C or closing the terminal lost up to 30 s of play time, later also notes. | SIGTERM, SIGINT and SIGHUP quit cleanly, so the save runs. |
| 2026-12-05 | The portal closed its session, and Glasspane ran on with dead hotkeys. | It quits. |
| 2026-12-07 | After the clock was set back, the same process seemed to have started earlier, so its session grew. | The start stays while the clock is behind the recorded end. |
| 2026-12-11 | A typo in `config.ini` reset every setting. A `;` comment hid the ones below it, and pinning then dropped them. | A second parse, and `config.ini.bak`. |
| 2026-12-12 | Sleep counted as play time: with 8 hours of it, 91 s of play became 28,891 s. | Wall clock against monotonic clock, `resume_at`, `pending_resume`. |
| 2026-12-19 | The notes opened on old text, and the next key saved it over an edit made outside. | Opening blurs the field and sends the stored text. |
| 2026-12-20 | One paste over 1 MiB locked the notes until a restart. | `read_only` and `save_ok` are two things. |
| 2026-12-21 | Right-click → Reload emptied the notes page, and the next key saved that. | No Reload in the menu. |
| 2026-12-22 | A closed panel stayed on the screen and kept the game's clicks and keys. Boxes came up as big as the window. | `update_window` and `web::framed`. |
| 2026-12-22 | On a small screen a guide lay over the timers and took their clicks. | `guides_area` keeps it beside the HUD. |
