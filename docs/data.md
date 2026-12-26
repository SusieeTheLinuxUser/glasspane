# Game detection, play time, settings, saved files

For work on `src/game.rs`, `src/history.rs`, `src/config.rs` and anything that saves a file.

## Which game runs

- Steam games: of all processes with a Steam app id in their environment, the one with the most memory is the game. Launchers and helpers are small. The name comes from Steam's `appmanifest_<id>.acf`.
- Other Wine games: the biggest process whose own program name ends in `.exe`.
- A session starts when the game's process started (`/proc/<pid>/stat`), for a Steam game the earliest one with its app id. So it survives a restart of the overlay.
- Read `stat` and `comm` as bytes: the kernel cuts long names, even in the middle of a character.
- The icon is the file in Steam's `appcache/librarycache/<app id>/` whose name is 40 hex digits and `.jpg`. The other pictures there, like `header.jpg`, are not icons.

## Play time: `sessions.jsonl`

In `$XDG_DATA_HOME/glasspane/`, one JSON object per line: `game`, `app_id`, `start` and `end` in unix seconds. A torn line is skipped on load.

- Sessions never overlap, so totals never count a minute twice. The same game started at most 60 s after the last session ended continues that session.
- **Sleep is not play time.** `poll` compares the wall clock with Linux's monotonic clock, which stands still during sleep. A gap of more than 60 s beyond the time awake always starts a new session, also after the clock was set back.
- `resume_at` in a session keeps later scans and restarts from filling that gap again. If the scan after a gap finds no game, a last line `pending_resume` keeps the place until one is seen again.
- Sleep before the first poll can't be seen, so it counts as play time.
- A later scan can find an earlier process and move the start of a session back. Not while the clock is behind the session's recorded end, though: after the clock was set back, that only looks like an earlier start. `end` is the last time recorded, so this can last for many polls.
- Steam games are matched by app id, others by name. Days and weeks (from Monday) start at local midnight, also on a day that skips midnight for summer time.

## Settings: `config.ini`

In `$XDG_CONFIG_HOME/glasspane/`. A change made by hand counts from the next start.

| Key | Values |
|---|---|
| `[display] monitor` | A connector like `DP-1`. With an unknown name, Glasspane prints the connected ones and uses the default output. |
| `[hud] position` | `top-center` (default), `top-left`, `top-right`, `bottom-center`, `bottom-left`, `bottom-right` |
| `[hud] opacity` | `0.0` to `1.0`, default `1.0`. Fades the backgrounds, not the text. |
| `[hud] pinned` | `true` or `false`, written by Shift+F3 |

- A comment line starts with `#` or `;`. glib's parser knows only `#`, so after a parse error the file is read again with `;` lines turned into `#` lines. A `;` inside a value stays: it separates list items.
- A UTF-8 BOM at the start of the file is ignored. If the file is not UTF-8 and cannot be parsed, the keys above the bad line still count for this run, and pinning does not save over the file.
- After a typo the keys above the broken line still count. Pinning saves over such a file only after copying it to `config.ini.bak`.

## Saving files

- `sessions.jsonl`, `notes.txt` and `timers.json` are saved with `history::atomic_write`: a temporary file, fsync, rename. New files are private (0600), and an existing file keeps its mode. glib saves `config.ini`, atomically too.
- Any of these files can be a symlink into a dotfiles folder. Every save, `config.ini` too, follows the whole chain of links to the real file, even if that doesn't exist yet, and leaves the links alone (`resolve_links`). A chain that loops or is too deep is an error, never replaced.
- `notes.txt` and `timers.json` share the store `notes::Notes`. It has a limit of 1 MiB, and a file over it is neither loaded nor saved over. An outside change that Glasspane has not read is kept as a `.bak` beside the file before a save.
- Only the notes pick up an outside change while Glasspane runs: opening their panel reads `notes.txt` again, if there are no unsaved edits. `timers.json` is read once, at the start.
