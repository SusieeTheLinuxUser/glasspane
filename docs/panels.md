# The panels and their pages

For work on `src/web.rs`, `data/*.html` and the files behind each panel. The hard rules and Gotchas in [AGENTS.md](../AGENTS.md) come first; this is the rest.

Top to bottom: "time's up", info box, the list of the user's own panels, timers, gear, stats, notes. The guides stand beside them, and the user's own panels where their `panel.json` says.

## Every page

This is about Glasspane's own pages. The user's have [other rules](#the-users-own-panels-srcpanelsrs-webuserpanel).

- The pages are built into the program and load as `about:blank`. `blank_view()` and the CSP in each page lock them down. Only `panel.html` may show pictures, and only `data:` ones, so the game's icon goes in as base64.
- Rust sends one JSON object (`serde_json`, so any text is escaped) to `window.<name>.update()`. The name is `glasspane` for the info box, else `gear`, `stats`, `notes`, `timers` or `guides`.
- Apart from the info box, unchanged data is not sent again. So a page must never restart: it would stay empty. That is why Back, Forward, Stop and Reload are gone from the right-click menu.
- For gear, stats and timers, `web.rs` works out the height of the view from the number of rows, 480 px at most. Past that the page scrolls. The info box and the notes have a fixed size, and the guides get theirs from `guides_area`.
- `[hud] opacity` fades only the backgrounds: 0.88 normally, 0.6 with the HUD pinned, 0.35 for the dimmed screen, each times the opacity. The native CSS (`css_for`) and every page work this out themselves.
- Unit tests check every page for the CSP, for `http://` and `https://`, and for `innerHTML`. `run_page` in `web.rs` runs the real scripts of the timers and guides pages without a window.

## When a page fails

| Panel | Its page can't load, or its web process dies |
|---|---|
| Info box | The native GTK box takes over for the rest of the run. It also shows until the page has loaded. |
| Gear, stats | Hidden for the rest of the run. |
| Notes | The same. The game gets its input back first, then the notes are saved. |
| Timers, guides | Closed. The next opening loads the page again. Countdowns run on. |
| The user's own | A message in its place, until the user switches it off. |

Timers and guides are a `web::Page`. The four older panels load their pages when Glasspane starts.

## Info box: `panel.html`

- 440 × 110. The title stays on one line with an ellipsis: a wrapped title pushed the totals out of the view.
- The icon is loaded once per game. If Steam has not cached it yet, it shows from the next launch of the game.

## Gear: `src/gear.rs`, `gear.html`

- The source is Rig Hub's `rig-hub-status.json`, the same file its KDE widget reads. It is in `$XDG_RUNTIME_DIR` when that is an absolute path to a folder, else in `${XDG_CACHE_HOME:-$HOME/.cache}/rig-hub`. Glasspane never creates that folder.
- Rig Hub writes the file only when a value changes, and the file stays when Rig Hub quits. So it counts as live when it is less than 10 s old or a `rig-hub` process runs. A time in the future counts only up to 5 s.
- Missing, garbled, over 1 MiB, or old without a process: "Rig Hub not running".
- A new row in the file shows up without a change here.

## Stats: `stats.html`, `src/sysinfo.rs`

- The order is play time, system, the five newest sessions. The sessions are last, so they are what scrolls out of view.
- Nothing is read while the panel is closed.
- A missing sensor or file only leaves out its row. Every read has a size limit.
- For the CPU the package value wins ("Package id 0", "Tctl"), for the GPU "edge". With two GPUs the one with more sensors wins: that is the graphics card, not the small GPU inside the CPU.

## Notes: `src/notes.rs`, `notes.html`

- The page sends every edit at once, so quitting right after typing loses nothing. The notes are saved every 30 s, when the panel closes and on quitting.
- The page takes new text only while the text field doesn't have the focus, so a refresh can't disturb typing. Hiding the panel doesn't take the focus away. So opening it blurs the field, sends the stored text and then focuses the field. If the page is still loading, that focus waits until it is ready.
- Don't merge the two "can't save" states. `read_only`: Glasspane could not load the file or found it over 1 MiB, at the start or later. The file is left alone for the rest of the run, and the field is locked. `save_ok` false: also when a paste was too long and got dropped, or a save failed. That alone only shows the hint "not saving". The field stays editable, or nobody could delete the paste again.
- What happens to the file itself: [data.md](data.md#saving-files).

## Timers: `src/timers.rs`, `timers.html`

- A stopwatch and one countdown per preset, all independent. They run on the boot clock (`/proc/uptime`), which counts on during sleep and doesn't care when somebody sets the wall clock.
- Nothing ticks in Rust. A running timer is only the moment it was started. The page gets the boot time at which it reads zero (`Row::zero`) and works out the digits. It stops 3 s after the last push, so a hidden page does no work.
- With the timers panel closed, the timers in use still show as small rows without buttons, wherever the info box shows.
- `check_timers()` finds the end of a countdown on the 2 s tick. Only the last 3 s get a timeout of their own.
- "Time's up" is a native label, so it needs no page and no open panel. Closing the timers panel or pressing its key clears it.
- The page sends `timers::Action` as JSON. Unknown ids and garbage do nothing. Its rows are changed in place, never rebuilt, or a push between mouse down and mouse up would swallow the click.
- Presets are written only when one is added or removed. A `timers.json` that isn't a list of presets is left alone, and the panel says "not saving".

## Guides: `src/guides.rs`, `guides.html`

- The `.md` and `.txt` files in `$XDG_DATA_HOME/glasspane/guides`. First come those in a folder in there that is named after the game. Only letters and digits count (`key`), so "nier automata" fits "NieR:Automata™".
- Why they can't be trusted with a path: a game can be called "..", and the name of the wanted guide comes from the page. `DirEntry::file_type` drops links, pipes and devices before anything is opened, and hidden files are skipped. Only the `guides` folder itself may be a link.
- Limits: 1 MiB per guide, 5000 entries per folder, 5000 guides in the list, 5000 styled pieces per guide.
- Rust turns a `.md` file into a flat list of blocks: headings, bold, tables, code. The rest stays as typed. A `.txt` file is one block in a monospace font, because such guides draw tables and maps with characters. The page shows all of it as text, so a guide can't bring a script, a link or a picture.
- The panel never asks for input. While the overlay has the mouse anyway, the page also shows the list of guides, if there are at least two.
- Folder and guide are read again every 2 s while the panel shows (about 4 ms, even for 1 MB), so edits show by themselves. The page remembers for the run how far each guide was scrolled.
- The last game's guides stay when the game is gone, or a missed scan would close the guide somebody is reading.
- The path in the hint "No guides yet" starts with `~`, so no user name shows on a stream. A data folder outside the home folder shows as `$XDG_DATA_HOME/glasspane/guides`.

## The user's own panels: `src/panels.rs`, `web::UserPanel`

What they are for the user: [your-own-panels.md](your-own-panels.md). A test compares its table of keys with `UserData`.

- Each folder in `$XDG_DATA_HOME/glasspane/panels` is one. They are read every time Shift+F2 opens the overlay, so there is no reload button: a panel that is switched off and on starts anew from its files.
- The switches are GTK widgets, so no page can press one. They never take the focus, or the Space of a jump would press one.
- The files come through our own address, `glasspane://panel/`, and `panels::file` decides which. A path counts only if it is its own real path inside the folder. That leaves out `..`, links, pipes and folders.
- Every open panel has its own `WebContext`, process and session. Switching it off drops the `UserPanel`, and that ends the process. So the handlers on its view hold weak references only.
- The page loads its data itself, every 2 s, changed or not: `USER_DATA` is a script that calls its `update(data)`.

A page can come from anywhere, so nothing in it is trusted. On 2026-12-26 a hostile page tried this in the virtual session, with a stand-in for the network. What got through without each lock:

| Lock | Without it |
|---|---|
| `USER_RULES`, a CSP the page cannot change | Requests of every kind go out. |
| `worker-src 'none'` in there | A worker starts without any CSP and fetches what it likes. |
| The proxy that is not there | `<link rel="preconnect">` looks up a host and connects to it. No CSP stops that. |
| `may_open` | The page goes to another address and takes its data along. |
| Cancelling downloads | `<a download>` starts one. |
| Swallowing dialogs and choosers, no fullscreen | `alert()` stops the page, and a click can open a window or a file chooser. |
| `POPUPS` off, no drop-downs | A calendar, a drop-down or the bubble at a wrong form field is a window of its own. It stays when Shift+F2 closes the overlay, and keeps the mouse and the keys from the game. |
| `set_can_focus(false)` | A text field in the page takes the keys. |
| No WebGL, no canvas on the graphics card | 20 WebGL textures or canvases of 4096×4096 take 1.3 GB on the graphics card, which the game needs, and WebKit's limit does not count that. In normal memory it stops such canvases after a second. |
| Remove `startViewTransition` and `createImageBitmap` at document start and use `sandbox allow-scripts` | Either can fill the card between checks. Without the sandbox a panel can borrow them from a frame before WebKit runs the removal script. |
| The limit for the graphics card in `tick` | Other ways of holding graphics memory could leave too little for the game. |
| No script message handler | It could do what Glasspane's own pages do, like saving notes. |
| No `evaluate_javascript` | WebKit takes a script from Rust for a click of the user. While it runs, the page can write to the clipboard, and with enough callbacks it hits that moment. |

WebRTC is off as well: it uses UDP, which passes by a proxy. There is no lock for the middle click: while the overlay takes input, it pastes what a page selects, also by script.

- WebKit looks at the memory limit only every 30 s unless told otherwise. A page that eats memory takes gigabytes in that time.
- The limit of a page counts its own process only. Blobs and databases are in the network process, which all pages share, so that has a limit too (`limit_shared_memory`). Every load that comes to nothing leaves a few KB in Glasspane itself. So a page of the user's loads once, and 1000 refused tries stop it, or fewer when the addresses are very long.
- `HardwareAccelerationPolicy::Never` would keep a page off the graphics card for good. But then WebKitGTK 2.54.5 draws see-through pages wrong: a change wipes everything around it ([WebKit bug 324543](https://bugs.webkit.org/show_bug.cgi?id=324543)), and `document.startViewTransition()` crashes the page. Try it again with 2.56. On a PC where WebKit finds no OpenGL, that drawing fault is there without the setting.
- Keep `allow-same-origin` out of the sandbox. In headless WebKitGTK 2.54.5 neither function was accessible through `contentWindow`, `contentDocument.defaultView` or `window[0]`, immediately or after load (for `srcdoc`, after four seconds because no load event fired). We tried HTTP, data, blob and JavaScript URLs, `srcdoc`, a missing file, the panel itself and a `<frame>`. Where the driver reports memory, `tick` checks every half second and stops panels over 500 MB. Short spikes are still possible.
- The sandbox gives the page an opaque origin. It loses `localStorage` and cannot read pixels from a canvas after drawing a normal image from its folder. SVG `<use>` references to other files silently draw nothing. Put the symbols in `index.html` or use `<img>`. To keep file and line numbers in the error bar, `panel_response` sends a CORS header only for this panel’s files and data. `USER_START` sets `crossOrigin` for the data script and watches for script tags during parsing. For scripts added by JavaScript the request can start before the observer runs, so set `crossOrigin` first (see the [panel guide](your-own-panels.md#when-something-is-wrong)).
- What a page holds on the graphics card comes from `drm-total-*` in `/proc/PID/fdinfo`. Skip Intel xe's `drm-total-cycles-*` clocks. Only when there are no memory totals, use `drm-memory-*` (AMD before Linux 6.13). Without either, the page restrictions still apply. WebKit does not say which process belongs to which panel, but it starts it inside `load_uri`: the child that is new after that call is the one.
- Moves to a `#here` in the page have to stay allowed. When a script makes one, WebKit does not wait for our answer. When the user clicks, a no counts, so a test with scripts alone misses that. But `reload()`, a form, `pushState` or a frameset can turn the same address into a load. So a second `LoadEvent::Started` stops the page, and each move counts as a hundredth of a refused try.
- `is-web-process-responsive` stays true for a page in an endless loop, and nobody looks at its memory meanwhile. So `UserPanel::tick` asks the page something twice a second and counts the missing answers. It has less patience when one of our processes is over 1 GB: a greedy loop fills up to 3 GB in a second.
- `console.log` does not reach the terminal, whatever the setting for it says. So `USER_START` shows the errors in the page.
