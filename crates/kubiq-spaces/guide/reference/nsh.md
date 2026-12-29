# NSH views

`ui.nsh(id, "ui/App.tsx", { data })` shows a view that you write in TSX. Kubiq draws it with
NSH (Native Shell), with native elements and no browser. From `api = "0.7"`.

NSH is not React and not the web. It has no DOM, no HTML tags and no CSS files. This page is the part of NSH
that a view in a space can use. The index of the full documentation is https://nsh.dev/llms.txt. Each page of
nsh.dev is also Markdown at its address plus `.md`.

## Choose the surface

| Take | When |
|---|---|
| A form, `ui.a2ui` | Lists, tables, trees, inputs, details, standard charts. This is the default: [a2ui.md](a2ui.md) |
| A canvas, `ui.canvas` | Things with a place that people move or connect: [canvas.md](canvas.md) |
| An NSH view, `ui.nsh` | A custom layout or control, direct feedback to the pointer, a long list with rows of your own design, motion |
| An HTML page, `ui.html` | A library that needs the DOM, such as d3. A space that needs a picture on the stock GPUI: [html.md](html.md) |

Only Kubiq on GPUI Fast loads a space with an NSH view. For a space that must run on each build of Kubiq,
use a form. Keep the main content and the controls in forms, and use a view for the one part that needs it.

## How it works in a space

A space with a view has two programs.

| | The program, `src/` | The view, `ui/` |
|---|---|---|
| Runs | In the process of the space | In the interface process, on a thread of its own |
| Holds | The data, `state`, all calls with a permission | What the screen shows at this time |
| Imports | `kubiq`, `kubiq/a2ui`, files, `[libs]` | `nsh`, `nsh/*`, `nsh/base`, `kubiq/nsh`, `kubiq/nsh/kit`, files, `[libs]` |
| Speaks | `s.emit`, `s.on`, `s.expose` | `space.emit`, `space.on`, `space.call` |

Do all heavy work and all input and output in the program. The view cannot read a file, run a program, use the
network, open a window or read the clipboard.

The manifest needs `api = "0.7"`, or `"0.8"` for [the kit](#the-look-of-kubiq), and these keys:

```toml
[space]
requires = ["gpui-fast"]

[ui]
nsh = true
```

`nsh = true` includes the requirement. Write `requires` too, so that a reader sees it.

The user allows the permission `ui:nsh` on the consent card. The user can turn off the scope `ui-nsh`,
"NSH views": [scopes.md](scopes.md).

## A small example

`space.toml`:

```toml run=nsh-hello/space.toml
manifest = 1
[space]
id = "example.nsh-hello"
name = "NSH hello"
version = "0.1.0"
api = "0.8"
entry = "src/main.ts"
requires = ["gpui-fast"]
[ui]
nsh = true
```

`src/main.ts`:

```ts run=nsh-hello/src/main.ts
import { ui, layout, state } from "kubiq";
import { Text } from "kubiq/a2ui";

let count = state.get("count", 0);

function view() {
  const surface = ui.nsh("main", "ui/App.tsx", { data: { count } });
  surface.expose("add", (by: number) => {
    count += by;
    state.set("count", count);
    return count;
  });
  return surface;
}

function fallback(reason: string) {
  const surface = ui.a2ui("main-form");
  surface.render(Text({ text: reason }));
  return surface;
}

try {
  layout.set({ centre: view() });
} catch (error) {
  console.warn(String(error));
  layout.set({ centre: fallback(String(error)) });
}
```

`ui/App.tsx`:

```tsx
import { mount, signal, Text } from "nsh";
import { space } from "kubiq/nsh";
import { Button, Panel } from "kubiq/nsh/kit";

function App() {
  const count = signal<number>(space.data.count);
  const add = async () => count.set(await space.call<number>("add", 1));
  return (
    <Panel class="gap-3 p-4">
      <Text class="text-lg">Count: {count()}</Text>
      <Button variant="primary" onPress={add} class="self-start">Add one</Button>
    </Panel>
  );
}

mount(App);
```

The entry file of the view calls `mount`. Do not write `<Window>`: the view stands in its surface.
https://nsh.dev/modules/nsh#mount

## The surface and the bridge

| In the view | In the program |
|---|---|
| `space.data` | the `data` option |
| `space.emit(name, data)` | `s.on(name, fn)` |
| `space.on(name, fn)` | `s.emit(name, data)` |
| `await space.call(name, ...args)` | `s.expose(name, fn)` |

* `s.close()` closes the surface. `ui.nsh` with an id that exists gives the same surface back.
* Data is JSON.
* `space.data` keeps its first value. Get the current state with `space.call` when the view starts.
* `space.on` keeps the events that come before the first listener of their name, up to the last 256. It gives
  back a function that removes the listener.
* `space.call` has no time limit. The program can wait for an answer of the user. When the function of the
  program throws, the call rejects.
* `console` in the view writes to the console of the space. Read it with `space_logs`.

## Imports of a view

* Files of the space, by a relative path: `.ts`, `.tsx`, `.js`, `.json`. The view and the program can share a
  file that imports neither `kubiq` nor `nsh`.
* The libraries of `[libs]`. A library that needs the DOM does not work.
* `nsh`, `nsh/base` and the other `nsh/*` modules that NSH has. `kubiq/nsh` and `kubiq/nsh/kit`.
* Not `kubiq` and not `kubiq/a2ui`. Not `import()`. Not a picture or a CSS file.
* There is no npm.

The types of `kubiq/nsh` and `kubiq/nsh/kit` are in `view.d.ts`. A new space from the template
`nsh` has it in `ui/`. The `tsconfig.json` of a new space does not include `ui/`.

## Errors

`ui.nsh` throws. Catch the error, show the reason, and keep the space useful.

| Case | Error |
|---|---|
| No permission, or the scope is off | `PermissionError` with `.permission === "ui:nsh"` |
| A test (`space_test`) in Kubiq on the stock GPUI | `Error`: `An NSH surface requires Kubiq on GPUI Fast. This build uses the stock GPUI.` |
| No `nsh = true` under `[ui]` | `Error` |
| The view does not compile, or an import is refused | `Error` with the file name |

Kubiq on the stock GPUI does not load the space, so there the program does not start. Open a form in the
`catch`, as the example does, and show the text of the error in it. A compile error of your view then stays visible.

An error that comes while the view runs goes to the console. After a fatal error the surface shows
`The view stopped. The console has the reason.` A save of a file reloads the space, and the view starts again.

## Rules that differ from React

* A component function runs one time. A signal updates only the expressions that read it.
* Tags are imports in PascalCase, such as `View` and `Text`. A lowercase tag is a build error.
* A string shows only inside `<Text>`.
* Children stack in a column. `flexShrink` is 0.
* Do not destructure props. Read `props.title` where you use it.
* A signal compares with `===`. Write a new array or object.

https://nsh.dev/docs/jsx-and-components

## State and effects

```tsx
const count = signal(0);
count();                                  // read and follow
count.set(5);
count.update((n) => n + 1);
const double = computed(() => count() * 2);
effect(() => console.log(double()));
cleanup(space.on("changed", (rows) => items.set(rows)));
```

* Import `signal`, `computed`, `linkedSignal`, `effect`, `batch`, `untracked`, `cleanup` and `context` from `nsh`.
* An effect follows only synchronous reads. A read after `await` does not count.
* Create effects and computed values in the body of a component.
* Use `computed`, not an effect that writes a signal.
* `<ErrorBoundary fallback={(error, reset) => …}>` from `nsh` keeps a failure in one part.
* `setTimeout` and `setInterval` do not stop with a component. Stop them with `cleanup`.

https://nsh.dev/docs/reactivity

`resource(source, loader)` loads a value and gives `loading()`, `error()` and `refetch()`. In a view, the loader
is a `space.call`. https://nsh.dev/docs/reactivity#resource

## Control flow

`If` and `Each` are globals. Do not import them.

```tsx
<If when={error()} else={<Text>Ready</Text>}>
  {(e) => <Text>{e()}</Text>}
</If>
<Each of={items()} key={(item) => item.id}>
  {(item, index) => <Text>{index() + 1}. {item().title}</Text>}
</Each>
```

The row gets accessors: `item()` and `index()`. Give a `key`, because new data from the program has new objects.
https://nsh.dev/elements/control-flow

## Elements and components

* From `nsh`: `View`, `Text`, `Scroll`, `List`, `Canvas`, `Overlay`. https://nsh.dev/elements
* From `kubiq/nsh/kit`: the controls of Kubiq. Take these first: [the look of Kubiq](#the-look-of-kubiq).
* From `nsh/base`: components with behaviour, focus and accessibility, and no look. You give the look.

| Group | Components |
|---|---|
| Actions | `Button`, `Toggle`, `ToggleGroup`, `Toolbar` |
| Inputs | `Input`, `NumberInput`, `Checkbox`, `Radio`, `Switch`, `Slider`, `Select`, `Combobox`, `DatePicker` |
| Overlays | `Dialog`, `Popover`, `Tooltip`, `Menu`, `ContextMenu` |
| Data | `DataTable`, `Table`, `Tree`, `Progress` |
| Layout | `Tabs`, `Accordion`, `Collapsible`, `ResizablePanelGroup`, `DockArea`, `Scrollbar` |
| Rich | `TextView`, `Editor`, `DiffView`, `Command` |

The page of a component is `https://nsh.dev/elements/<kebab-name>`, for example
https://nsh.dev/elements/data-table. The module is https://nsh.dev/modules/nsh-base

A `Button` takes `onPress`, `disabled`, `class` and `style`. https://nsh.dev/elements/button

## Layout

The engine is flexbox, grid and block. Lengths are points. Percent strings work.

```tsx
<View style={{ flexDirection: "row", alignItems: "center", gap: 12, padding: 16 }}>
  <Text class="text-foreground" numberOfLines={1} style={{ flex: 1 }}>{props.name}</Text>
  <Text class="text-muted-foreground">{props.time}</Text>
</View>
```

* A `View` is a column. Use the class `flex-row` for a row.
* Give the root `flex: 1` or the class `flex-1`.
* `onLayout` measures an element.
* A view does not scroll by itself. Use `Scroll` or `List`.

https://nsh.dev/docs/layout

## The look of Kubiq

Use `kubiq/nsh/kit` (from `api = "0.8"`), so that the view looks like the rest of Kubiq. A surface is square. A
coloured edge on its left says what it is, and a field with the keyboard has a bottom edge too.

```tsx
<Panel class="gap-3 p-4">
  <Label text="Jobs" />
  <Choice options={[{ value: "all", label: "All" }, { value: "failed", label: "Failed" }]}
    value={filter()} onChange={(value) => filter.set(value)} />
  <Field value={name()} onChange={(value) => name.set(value)} placeholder="Name" />
  <Card tone="danger" selected={open()} onPress={() => open.set(true)} class="p-3">
    <Text>Build web</Text>
    <Chip tone="danger" label="failed" />
  </Card>
  <Button variant="primary" onPress={retry} class="self-start">Retry</Button>
</Panel>
```

| Control | Properties |
|---|---|
| `Panel` | The root of the view: ground, text colour and text size. A `Text` in it needs no colour class |
| `Card` | `tone`, `selected`, `onPress`. With `onPress` it is a button |
| `Button` | `variant`: `primary`, `secondary` (the default), `ghost`, `danger`. `disabled`, `onPress` |
| `Choice` | `options` of `{ value, label }`, `value`, `onChange(value)` |
| `Field` | `value`, `onChange(value)`, `onSubmit`, `placeholder`, `masked`, `tone` |
| `Chip` | `label`, `tone`. A dot and a word for a state |
| `Label` | `text`. The heading of a group |

* `tone` is `neutral`, `accent`, `success`, `warning`, `danger` or `info`.
* All but `Label` take `class` and `style`, for a place or a size. `Label` takes `class`.
* For your own surface, write `border-l-2 border-primary bg-card`. For a field, add
  `focus-within:border-b-2 focus-within:border-ring`.

### Choose the look

`ui.nsh(id, file, { look })` in the program sets the shape that the classes of this view have.

| `look` | Classes of the view |
|---|---|
| `"kubiq"` (the default) | `rounded` and `rounded-md` are square, `text-xs` to `text-lg` are the type sizes of Kubiq, and `font-mono` is its font. `rounded-full` stays round, for a dot |
| `"standard"` | The corners, the type sizes and the font of Tailwind |

* The colours and the interface size come from Kubiq in both.
* The kit looks the same in both. So a `standard` view can take single controls of the kit.
* A view keeps its look. To change it, close the surface and open it again.

## Style and theme

Classes of Tailwind 4 work, with no CSS output. `style` is an object with camelCase names, and it wins over
`class`. Use `classList` for a class that changes.

```tsx
<View class="rounded px-4 py-2 transition-colors"
  classList={{ "bg-primary": selected(), "opacity-50": busy() }} />
```

The theme of Kubiq arrives as the tokens of shadcn/ui. Use the token classes and no literal colour. A token
follows the light and the dark theme.

| Token | For |
|---|---|
| `background`, `foreground` | The panel and its text |
| `card`, `popover`, `muted`, `secondary` | Surfaces on the panel. Each has a `-foreground` |
| `muted-foreground` | Secondary text |
| `primary`, `primary-foreground` | The main action |
| `accent` | The hover background |
| `border`, `input`, `ring` | Lines and focus |
| `destructive`, `success`, `warning`, `info` | State |
| `chart-1` … `chart-4` | Marks of a chart. They match the native tones |
| `primary-soft`, `primary-muted`, `destructive-soft` | A selected ground, the hover of the main action, the hover of a dangerous one |
| `faint-foreground`, `disabled`, `disabled-foreground` | Headings of groups, and a control that is off |

* The corners and the type sizes come from the [look](#choose-the-look) of the view.
* A view follows the interface size that the user set.
* The default text of NSH is black. A `Panel` gives its colour to all text in it. Without one, put
  `text-foreground` on the root.
* Variants: `hover:`, `active:`, `focus-visible:`, `disabled:`, `selected:`, `dark:`. Not `peer-*`,
  `before:` or `after:`.
* `token("chart-1")` from `nsh` gives the colour of a token as a string, for a canvas.

https://nsh.dev/docs/tailwind, https://nsh.dev/docs/styling, https://nsh.dev/modules/style-reference

## Press, pointer and drag

* `onPress` works on a `View`. Use `Button` for a control, because it has a role and a disabled state.
* Give feedback with `active:` and `hover:` classes. They need no script.
* Drag and drop: https://nsh.dev/elements/drag-and-drop
* Gestures: https://nsh.dev/docs/touch-and-gestures
* Select text across views with `selectable`: https://nsh.dev/elements/text-selection

Send the result of a gesture to the program, not each move of the pointer.

## Long lists

```tsx
<List each={items()} keyExtractor={(item) => item.id} estimatedItemSize={36} style={{ flex: 1 }}>
  {(item) => <Text class="px-3 py-2 text-foreground">{item().title}</Text>}
</List>
```

* `List` makes only the rows that show. `Each` makes each row. Use `List` over some hundreds of items.
* The row function runs one time for each cell, not for each item. Read `item()` inside the JSX. Do not copy it
  into a variable.
* Keep the state of an item in your data, not in a signal of the row.
* The list needs a size from its parent: `flex: 1` or a height.

https://nsh.dev/docs/lists, https://nsh.dev/modules/nsh-list

## Text and Markdown

A `Text` inside a `Text` is a span of the same paragraph. `numberOfLines` cuts a long line.
https://nsh.dev/docs/text

`TextView` from `nsh/base` shows Markdown: `<TextView markdown={text()} />`. A link reports to
`onLinkPress`. https://nsh.dev/elements/text-view

## Inputs

```tsx
const name = signal("");
<Input value={name()} onChange={({ value }) => name.set(value)} placeholder="Name"
  class="border border-input px-3 py-2 text-foreground" />
```

`onSubmit` comes on Enter. `multiline` and `masked` are properties.
https://nsh.dev/elements/input, https://nsh.dev/docs/forms-and-keyboard

## Charts and canvas

`Plot` from `nsh/base/plot` has the marks `Line`, `Area`, `Bar`, `Dot`, `Cell`, `Pie` and more. It has no look
of its own. https://nsh.dev/elements/plot

`Canvas` has a part of the 2-D canvas of HTML. A signal that `draw` reads draws it again.

```tsx
<Canvas style={{ height: 200 }} draw={(cx, { width, height }) => {
  cx.fillStyle = token("chart-1");
  cx.fillRect(0, height - 40, width * share(), 40);
}} />
```

https://nsh.dev/docs/canvas

## What a view does not have

* `fetch`, sockets, files and processes. Call a function of the program.
* A web view, a window, a menu of the system, a tray, a system notification or a file dialog. For a
  confirmation, call a function of the program that uses `ui.confirm`.
* The clipboard. The program writes it with `ui.clipboard.write`, in a step of the user.
* A store that lasts. Keep what must stay in `state` of the program.
* The command line of NSH, its development server, its tests and its packages.

## Limits

| | |
|---|---|
| Modules of a view, compiled code | 256, 4 MiB |
| One message, `data` | 4 MiB |
| Messages from the view | 400 a second, with bursts of 800 |
| Data from the view | 8 MiB a second, with bursts of 16 MiB |
| Lines of the console | 100 a second, with bursts of 200, 8 KiB each |
| Calls that wait | 256 |
| Heap, nodes | 128 MiB, 20 000 |
| Load, one call into the view | 5 s, 1 s |

A `space.call` over a limit rejects. A `space.emit` or a line of the console over a limit is lost, and the
console says so once. See [limits.md](limits.md).

## The view stays in its surface

* An overlay, such as a `Popover` or a `Menu`, stands inside the surface. Give the panel enough room.
* `focus()` and `autoFocus` mark a field, and the keys go to the view only after the user clicks in it.
* `desktop={{ windowControl }}` and `windowDrag` do nothing.
* When the program stops, its views stop too.

## Test and look

A test has the file of the view, its `data` and the events of the program, and not the inside of the view:
[testing.md](testing.md#a-space-with-an-nsh-view). Put the logic in the program and in shared files, and test
it there. Then run the space with `space_run`. `space_screenshot` gives no picture on GPUI Fast, so ask the user
to look at the view in the dark and the light theme. `space_logs` has the errors of the view.

A recipe with a list, a call and an event: [nsh-queue](../recipes/nsh-queue.md).
