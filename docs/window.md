# The window, its modes and the hotkeys

For work on `src/main.rs`. The Gotchas in [AGENTS.md](../AGENTS.md) come first; this is the rest.

## Six flags

| Flag | Default key | While it is on |
|---|---|---|
| `interactive` | Shift+F2 | the panel shows, the screen is dimmed, clicks and keys go to the overlay |
| `pinned` | Shift+F3 | the panel shows as a click-through HUD, without dimming |
| `stats` | Shift+F4 | the stats show, click-through |
| `notes` | Shift+F5 | the notes show and take clicks and keys, because you type in them |
| `timers` | Shift+F6 | the same for the timers, once their page has loaded |
| `guides` | Shift+F7 | the guides show beside the panel, click-through |

A hotkey changes its flag and calls `Overlay::apply()`, which works out the rest:

- The panel with the info box and the gear shows while any of the first five is on.
- `takes_input()` decides dimming, keyboard grab and input region together: interactive mode, notes or an open timers panel. Notes and timers count only once their page is there, so input is never taken for an empty screen. Closing the notes hides the window and flushes that to the compositor before the notes are saved, so a slow disk cannot keep the keyboard.
- `pinned_hud()` means pinned and not taking input. The boxes are lighter then.
- The user's own panels have no flag. Turning on `interactive` lists them, each with a switch, and `user_panels` holds the open ones. They stay up like the guides, click-through.

Escape closes interactive mode, notes and timers together. With the HUD pinned you are back at the HUD. Stats, guides and the user's own panels stay open. So does "time's up", unless the timers panel was open. The window catches Escape in the capture phase, before a page with the focus can swallow it.

## The window comes and goes

- It covers the whole monitor. `[hud] position` moves the boxes inside it, not the window.
- It is on the screen only while there is something to see: the panel, the guides, a panel of the user's own or "time's up".
- When input goes back to the game, it leaves the screen for a moment, even with the HUD pinned.
- The surface exists only after realize, and it is made anew when the monitors change. So `connect_realize` calls `apply()` again.
- `guides_area` gives the guides the room beside a HUD of `web::HUD_WIDTH`, 620 px at most: at the right, or at the left when the HUD is at the right. "Time's up" keeps inside the HUD's width, clear of the guides.
- There is a column for each of the six positions, for the user's own panels. The one at the HUD's position also holds the HUD, at the edge of the screen, and lies over the other five. So no panel can cover or push away the HUD, "time's up" or the switch that closes it. The guides lie over everything.

## Hotkeys

They come from the XDG GlobalShortcuts portal (`ashpd`, on the GLib main loop).

- KDE knows them by the app ID. So `register_host_app` runs first, and the desktop file has to be installed.
- Subscribe to the portal's signals before binding, or one sent right after the bind is lost.
- Each new shortcut makes KDE ask the user once more. After "Cancel" the portal still lists the shortcut, but without a key. That counts as not bound and is logged.
- If the bind itself fails, Glasspane keeps running, and launching it again retries. A second launch never makes a second overlay. The session of the failed bind is closed: left open, KDE reports every key press twice after the retry.
- If the portal closes the session, Glasspane logs it and quits, rather than run on with dead hotkeys.
- "Time's up" and the hint in the guides name the key the user has set, also after a change in System Settings while Glasspane runs. A "time's up" that already shows keeps the old name. Without a key, "time's up" says "the timers shortcut" and the guides show no hint.

## Every 2 and 30 seconds

- 2 s: `refresh()` if one of the six flags is on or a panel of the user's own is open, and `check_timers()`.
- 0.5 s: `UserPanel::tick()`, only while such a panel is open.
- 30 s, also with everything closed: the running game goes into the history. Then history, notes and timer presets are saved if they changed.

## Quitting saves

- SIGHUP (terminal closed), SIGINT (Ctrl+C) and SIGTERM (logout) call `app.quit()`. GApplication handles none of them itself, so without this the last play time and notes would be lost.
- The handlers stay installed. Without them a second Ctrl+C would kill the save.
- The `shutdown` handler records the running game once more, then saves history, notes and timer presets, in that order. A panic in one loses the ones after it.
