# Make your own panel

A panel is a small web page in a folder. Glasspane finds the folder by itself: nothing to build, no restart.

## Try the example

In the folder of this repo:

```sh
mkdir -p ~/.local/share/glasspane/panels
cp -r examples/panels/break-clock ~/.local/share/glasspane/panels/
```

If you have set `XDG_DATA_HOME`, `glasspane/panels` belongs in there instead of `~/.local/share`.

Press **Shift+F2** and tick "Break clock" under "Your panels". It shows how long you have been playing, and after two hours it asks for a break. Close the overlay: the panel stays, and your clicks go through it to the game. To get rid of it, press **Shift+F2** again and untick it.

## Make one

1. Make a folder in `~/.local/share/glasspane/panels/`, for example `hello`.
2. Put a file `index.html` into it:

   ```html
   <!DOCTYPE html>
   <meta charset="utf-8">
   <body style="color: white; font: 20px sans-serif">
   <div id="text"></div>
   <script>
   function update(data) {
     document.getElementById('text').textContent = 'Playing: ' + (data.game || 'nothing');
   }
   </script>
   ```

3. Press **Shift+F2** and tick `hello`. After a change to the file, untick it and tick it again.

### Name, size and place

They go into a file `panel.json` next to `index.html`. You can leave out any line, or the whole file. The last line has no comma at its end. These are the defaults:

```json
{
  "name": "hello",
  "width": 300,
  "height": 150,
  "position": "top-left"
}
```

- Width and height are pixels, 20 to 4000. The panel does not grow with its page: a longer page scrolls.
- The position is `top-left`, `top-center`, `top-right`, `bottom-left`, `bottom-center` or `bottom-right`. Panels with the same one stand below each other.
- Glasspane's own panels lie on top of yours, so pick a free place. Without changes in `config.ini` the HUD is at the top in the middle and the guides are at the right.

## The data

Glasspane calls your `update(data)` when the page has loaded, and then every 2 seconds.

| Key | What it is |
|---|---|
| `data.game` | the name of the running game |
| `data.session` | how long it has been running, in seconds |
| `data.today` | play time in this game today, in seconds |
| `data.week` | the same since Monday |
| `data.gear` | what [Rig Hub](https://github.com/SusieeTheLinuxUser/rig-hub) shows, as a list of pairs: `[["Headset", "75%"], …]` |
| `data.opacity` | how solid your background should be, 0 to 1. It follows the user's settings: `'rgba(20, 20, 28, ' + data.opacity + ')'` |

Without a game the first four are `null`, and without Rig Hub `data.gear` is.

Show names with `textContent`, not with `innerHTML`: they can hold any character.

## What a panel can and cannot do

It can:

- run its own JavaScript and use scripts, styles, pictures and fonts from its folder
- react to clicks and the mouse wheel while the overlay has your mouse: after **Shift+F2**, or with the notes or timers open
- use links to a place in the page, like `<a href="#more">`

It cannot:

- reach the internet or your home network. Copy what the page needs into its folder.
- read any other file. Links (symlinks) in the folder do not work either, and neither does `fetch()`: put data into a script.
- run a program, open a link or a window, load itself again, download, or ask for your microphone, camera or files
- see or change your notes, timers and guides
- get your keyboard
- open a drop-down (`<select>`) or a calendar: use buttons
- use WebGL, `<video>` or `<audio>`
- show icons with `<use href="icons.svg#a">` from another file. Put the symbols in `index.html` and use `<use href="#a">`, or use `<img>` for a separate image.
- read pixels back from a canvas after drawing an image loaded normally from its folder
- use `localStorage` or save anything. What it remembers is gone when you untick it.

So trying a panel from somebody else is like opening a web page that has no internet: it runs code, but WebKit keeps that apart from your files. Like a web page it can change your clipboard when you click in it. While the overlay has your mouse, it can also change what a middle click pastes.

## When something is wrong

- In place of the panel there is a message: a typo in `panel.json` (with its line), no `index.html`, the page crashed, loaded itself again, used more than 500 MB of memory or of graphics memory (if the graphics driver tells how much: AMD's and Intel's do), or got stuck: no answer for 10 seconds (sooner if it fills the memory), or 1000 tries to open a link or itself. Repair it, untick the panel and tick it again.
- A red bar at the bottom shows script errors. Glasspane asks for the message, file and line for script tags in your HTML, including `async` and `defer`. If your JavaScript creates a script, set `script.crossOrigin = "anonymous"` before setting `script.src` and adding it to the page. Otherwise you may see only “Script error.” and line 0.
- It is not in the list: it has to be a real folder right inside `panels`, not a link, and its name must not start with a dot.

## Leave the game its speed

- Glasspane removes `startViewTransition` and `createImageBitmap`. The sandbox also blocked access through frames in our WebKitGTK tests. Where the driver reports graphics memory, Glasspane checks every half second and stops panels over 500 MB. A short spike can still happen between checks.
- An open panel takes about 60 MB of memory. One that is not ticked takes nothing.
- The PC has to draw every change on top of the game. Change the page in `update` and leave out animations that never stop. One in a `<canvas>` costs more than in a browser: the processor draws it, because the game needs the graphics card.
