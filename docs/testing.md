# Trying a change

Never on the owner's desktop.

## Unit tests

`nice -n 19 cargo test` needs no display, no game and no Rig Hub. The parsers take paths or text as parameters, so tests give them fixtures (`tests/fixtures/`) or a temp folder. But unit tests see neither the layout nor who gets a click.

## The real overlay in a virtual session

This is how the panels were tried on 2026-12-22, with KWin 6.8. The tool for it was a throwaway and is not in the repo.

- Seal it off, for example with `bwrap`: its own home, XDG folders, `/run/user` and `/tmp`, no network, no input or sound devices, its own `dbus-daemon --session`.
- `kwin_wayland --virtual --width 1920 --height 1080 --socket NAME --no-lockscreen --no-kactivities`
- The "game" is a small fullscreen Wayland program that logs every click and key it gets. Only that shows whether the game really has its input back.
- Clicks and keys go in through KWin's `org_kde_kwin_fake_input` protocol. Screenshots come from `org.kde.KWin.ScreenShot2` on D-Bus.
- Copy the desktop file into the private `applications` folder, or the portal refuses the app ID. KDE's shortcut dialog comes up once; Enter accepts it.
- Don't use Meta+G as a test key: KWin's own Grid View crashes the virtual session.
- For another screen size, delete `kwinoutputconfig.json` in the test home first. Try 1280 × 720 and 1536 × 864 too (1080p at 150% and 125%): panels that cover each other show up only there.

## What was tried where

- In a real game on a real desktop: only the first version, in Deadlock on 2026-12-02. That was the box on Shift+F2.
- In the virtual session: every panel, KDE's shortcut dialog, clicks and keys going back to the "game", a page that crashes, small screens, and panels of the user's own that are broken or hostile.
- Never so far: today's panels in a real game, a real sleep and wake-up, the lock screen.
