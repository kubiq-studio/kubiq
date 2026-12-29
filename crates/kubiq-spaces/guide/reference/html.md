# HTML pages

`ui.html(id, "web/index.html", { data })` shows a page of the space. Use one when neither A2UI nor the
canvas can draw the picture. Keep the controls round it in A2UI: the user then sees one product.

```
my-space/
  web/index.html   the page. Its folder is all that it can load, with vendor/ and assets/
  web/page.js      script, always in a file
  web/page.css
```

```tsx run=page/src/main.tsx
import { ui, layout, bind } from "kubiq";
import { Column, Slider, Text } from "kubiq/a2ui";

const page = ui.html("ring", "web/index.html", { data: { count: 12 } });
const side = ui.a2ui("side", { count: 12 });
let picked = "nothing";

side.render(() => (
  <Column>
    <Slider label="Dots" value={bind("/count")} min={3} max={40} />
    <Text tone="muted" text={`You picked ${picked}`} />
  </Column>
));
const send = () => page.emit("count", Math.round(side.model.count));
side.onInput(send);
page.on("ready", send);          // the page started, or started again
page.on("pick", (e: { index: number }) => { picked = `dot ${e.index}`; side.refresh(); });

layout.set({ centre: page, right: { size: 280, panels: [{ id: "side", title: "Controls", surface: side }] } });
```

```html run=page/web/index.html
<!doctype html>
<meta charset="utf-8">
<title>Ring</title>
<style>
  body { margin: 0; height: 100vh; display: grid; place-items: center }
  circle { fill: var(--kubiq-chart-1); cursor: pointer }
  circle:hover { fill: var(--kubiq-accent) }
</style>
<svg id="ring" viewBox="-110 -110 220 220" width="70%" height="70%"></svg>
<script type="module" src="page.js"></script>
```

```js run=page/web/page.js
const ring = document.getElementById("ring");

function draw(count) {
  ring.replaceChildren(...Array.from({ length: count }, (_, index) => {
    const dot = document.createElementNS("http://www.w3.org/2000/svg", "circle");
    const turn = (index / count) * 2 * Math.PI;
    dot.setAttribute("cx", 90 * Math.cos(turn));
    dot.setAttribute("cy", 90 * Math.sin(turn));
    dot.setAttribute("r", 8);
    dot.addEventListener("click", () => space.emit("pick", { index }));
    return dot;
  }));
}

draw(space.data.count);
space.on("count", draw);
space.emit("ready");
```

```toml run=page/space.toml
manifest = 1
[space]
id = "example.page"
name = "Page"
version = "0.1.0"
api = "0.4"
entry = "src/main.tsx"
```

## The bridge

| In the page | In the script |
|---|---|
| `space.data` | the `data` option |
| `space.emit(name, data)` | `page.on(name, fn)` |
| `space.on(name, fn)` | `page.emit(name, data)` |
| `await space.call(name, ...args)` | `page.expose(name, fn)` |

Data is JSON. Messages keep their order and none is lost. A page may send 400 a second, and waits when it
is faster. Send the result of a gesture, not each pointer move: a brush sends its range when it changes,
not the points inside it.

The script keeps the truth. A page can reload at any time. `space.data` then still has its first value,
and earlier events do not come again. So a page sends `ready` when its listeners are in place, and the
script answers with the current state, as above.

## Rules of the page

* Script comes from files. Inline script, `eval` and script from another address are refused. Inline
  style is allowed.
* `localStorage` is empty after each load. Give what must stay to the script.
* The network needs `[web]` in the manifest, and the user agrees. Prefer to fetch in the script and send
  the data to the page.
* No new window, no download, no dialog.
* A click of the user on `<a href="https://…">` opens the page in the browser that the user selects, one in a
  second at most. The page of the space stays.
* A click of the user on `<a href="kubiq://./files/…">` opens a file of the project in the editor, one in a
  second at most. Make the address with `editor.link` in the script and send it to the page
  ([kubiq.md](kubiq.md#files-in-the-editor)).
* Pages are plain JavaScript. TypeScript in `web/` is not compiled.

## Look native

Every theme token is a CSS variable: `--kubiq-surface`, `--kubiq-text`, `--kubiq-text-muted`,
`--kubiq-border`, `--kubiq-accent`, `--kubiq-success`, `--kubiq-chart-1`. They change with the theme and
no reload is needed. A library that wants colour values reads `space.theme.tokens` and listens to
`space.onTheme`. `--kubiq-chart-1` to `--kubiq-chart-4` are the colours of the native tones `chart-1` to
`chart-4`, so a mark in a page matches a badge in a panel.

A bare page already looks like Kubiq: its font, its colours and square controls. `--kubiq-font` and
`--kubiq-mono` are the faces that the panels use on this system. Do not bundle a font to match them. Look at
the page beside a native panel in both themes.

## Libraries

A name in `[libs]` works in the page as it does in the script: `import { forceSimulation } from "d3"`.
See [package.md](package.md).

## A live page or a picture

By default Kubiq runs the page in a hidden browser and shows pictures of it. With `render: "live"` the page
is in the browser of the system, in the window. From `api = "0.3"`.

```ts
const page = ui.html("chart", "web/index.html", { render: "live" });
```

```toml
[web]
live = true
```

| Take | When |
|---|---|
| A picture | A chart or a diagram that changes now and then. A page in a canvas box or a form. Each system |
| Live | Text input with an input method, drag and drop, long scrolls, animation at the rate of the screen |

* The user must agree. After a no, on Linux, in a canvas box and in a form the page is a picture. So the page
  must work both ways. Do not depend on more than a click, a key and the wheel.
* A live page lies over the window. A toast is under it. It hides while a dialog or a menu is open.
* The files, the policy and the bridge are the same in both.

## WebGL

Write `webgl = true` for a 3D scene, a shader or thousands of moving marks. From `api = "0.9"`.

```toml
[web]
webgl = true
```

```js
const gl = canvas.getContext("webgl2") ?? canvas.getContext("webgl");
if (!gl) drawFlat(canvas.getContext("2d"));   // no WebGL: a plain picture, not an empty panel
```

* The pages of the space are then drawn by a browser that can use the graphics card. Without a card the
  processor does the work, which is slower. The script does not change, and `render` can be either value.
* The user must agree to `web:webgl`. After a no, and without the line, WebGL is slow or absent. So always write
  the second way.
* In a picture, each frame of an animation is sent as an image. A large panel gets some 25 frames a second, or less.
  Draw only when something changes. For full speed, use `render: "live"` too.
* Listen to `webglcontextlost` on the canvas, and draw again after `webglcontextrestored`.
* A library such as three.js goes in `[libs]`. It must not use `eval`. Textures come from the files of the page.
* There is no WebGPU.
