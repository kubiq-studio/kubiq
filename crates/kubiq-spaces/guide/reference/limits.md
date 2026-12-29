# What the platform cannot do today

Read this before you promise a screen. Each row has a way that works now. The showcases use them.

## Layout and components

| Not possible | Do this |
|---|---|
| The script cannot read the size of the window or of a panel, except of a canvas | Choose sizes that work at 1100 px and at 1440 px, and look at both |
| A table column does not hide in a narrow panel | Give few columns. Use `minWidth` and `cut: "middle"`, and put the rest in the details |
| All rows of a table have the same actions | One action such as "Start or stop", and the exact verbs in the details |
| A table does not scroll to a row that the script selects | Filter to the row, or show it in the details |
| A `Select` has one value and shows text only | One `Select` for each filter, or a `ChoicePicker` for several values |
| `Image` shows no picture. It draws the description | An icon, or an HTML page |
| Two `Cell span={6}` stack in a narrow panel | A `Row` with `weight={1}` on each child |
| No new component from a space | Compose the ones that exist, draw on a canvas, or use a page |
| A menu on a right click | Row actions, a toolbar, commands |

## Canvas

| Not possible | Do this |
|---|---|
| A card has fixed parts: a dot, an icon, a title, a subtitle, text, badges and a bar | Put a small A2UI surface in the node |
| A surface in a box changes its text size with the zoom, but not its layout | Short labels, boxes with room, and a look at 60 % and at 100 % |
| An edge does not go round a node | Choose the sides, leave a lane between columns, or lay out with a library |
| No drag from one surface to another | Choose in the palette, then click the board. A double click puts it in the centre |
| No typing on a node | `ui.prompt` on the `open` event |
| No layout of nodes by itself in a free group | A layout library in the script: see [diagram-editor](../recipes/diagram-editor.md) |

## Pages

| Not possible | Do this |
|---|---|
| A page needs a Chromium on the computer, and does not run on Windows. There the user sees "NO BROWSER" | Keep every control and the main content in A2UI. Use a page for one view, and offer a table of the same data |
| A page is a picture that the browser sends, with some delay | No games and no fine drawing by hand. Use the canvas for drags |
| Pages were tested on Linux only | Say so to the user, and test on theirs |

## NSH views

| Not possible | Do this |
|---|---|
| Kubiq on the stock GPUI does not load a space with a view | Use a form for a space that must run on each build: [nsh.md](nsh.md#choose-the-surface) |
| A view has no file, program, network, window or clipboard | Call a function of the program |
| A view does not import `kubiq`, a picture or a CSS file, and has no `import()` | [nsh.md](nsh.md#imports-of-a-view) |
| A test does not run a view | [testing.md](testing.md#a-space-with-an-nsh-view) |

| Limit of one view | |
|---|---|
| Modules, compiled code | 256, 4 MiB |
| One message | 4 MiB |
| Messages from the view | 400 a second, with bursts of 800 |
| Data from the view | 8 MiB a second, with bursts of 16 MiB |
| Lines of the console | 100 a second, with bursts of 200, 8 KiB each |
| Calls that wait | 256 |
| Heap, nodes | 128 MiB, 20 000 |
| Load, one call into the view | 5 s, 1 s |

## Powers and data

| Not possible | Do this |
|---|---|
| No open socket, no server, no listening port | `http.fetch` and a timer, `proc.spawn` for a program that follows, or a socket from a page with a `[web]` row |
| No input to a program that runs | `stdin` of `proc.exec`, for a program that reads once and ends |
| No read of the clipboard | A multi-line field that the user pastes into |
| No terminal, and no conversation of an agent that the space did not start | [kubiq.md](kubiq.md) has what a space can do. Read files of `$project` |
| No read of a secret | `secrets.use` in a header of `http.fetch`, and in the body with `body = true`. 32 different values for each open space. For a program, use one that is signed in already, such as `az` or `kubectl` |
| A secret does not go to a program, a page or a connection | Send the request with `http.fetch` |
| `connections` reaches one API address: not Gmail, Sheets or Docs of Google, not the GraphQL of GitHub Enterprise or of a self-hosted GitLab, not the uploads of GitHub | Say so. `http.fetch` with a secret reaches another host |
| Azure DevOps: a path under a project is out when the connection is for an organization. `vssps` and `vsrm` are out | Use the paths of the address that the user connected |
| Tools and agents do not work in a project on another machine | Say so |
| No screenshot in the browser of a space, and no page of this computer | `browser_get_content`. `[web]` for a page of the space |
| No export, download, presigned address, maintenance, backup, restore or import with the tools | `query` or `read_text` with `fs`, or `execute` |
| A confirm shows the text of a step, and not the files that it loads | Keep the code of a step whole |
| One confirm is 256 KiB at most, an upload 256 MiB, 8 browser tabs, 8 plans in a project | Do smaller steps |
| 8 dialogs wait in a line, and a call waits 10 minutes for its turn and 10 for the answer | Ask one thing at a time |
| 20 starts of an agent in one hour. A failed or cancelled start counts | Start one agent with a whole task, and send it texts |
| `ui.confirm` and `ui.prompt` fail for one minute after 3 cancels in a row in one minute | Ask from a button, and handle `denied` with `dialog` |
| Nothing of the script is over a permission dialog or the card | Do not count on a toast while one is open |
| No space with the name `Kubiq` | Another `name` in `space.toml` |
| No shell on Windows | `proc`, one program for each row |
| An update of a package with no signature starts with no data | Sign every version with one key: [package.md](package.md) |
| A signature does not prove who the author is, and a lost key cannot be replaced | Publish the short form of your key, and keep a copy of the key file |

## Speed

Measured with a debug build. A release build is faster.

| Work | About |
|---|---|
| One tick that updates four charts and a table | 13 ms, 24 ms at most |
| Rows in a table before it feels slow | Send at most some hundreds. Filter in the script |
| Processor time of one space | Half of one processor over time, and 10 s at once. Over that the space is slowed down, and the console says so |
| A step that does not end | The space is stopped one second after `limits.step_ms`. The user sees the reason and the last screen, and can reload |
| `space.onClose` | 500 ms. After that the space ends, done or not. Save while you work, not at the end |

### How large a surface can be

A surface over a limit is not drawn. A message stands in its place, and the console names the limit and the
size. The other surfaces go on. Send less, and the surface comes back. Plan with the middle column.

| Surface | Plan with | Limit |
|---|---|---|
| Canvas: nodes, edges, groups | 1000, 1000, 100 | 5000, 5000, 1000 |
| Canvas: groups inside each other | 3 | 16 |
| Nodes in view with all their details | 100 | 400. Past it each node is a plain shape |
| Edges in view | 200 | 1000. Past it each edge is a thin straight line |
| Edges in view that move | 20 | 200. Past it none moves |
| Nodes in view that hold a surface | 20 | 100. Past it they show their title only |
| Text of one node | 200 characters | 5000. The rest is cut. A title or a label: 500 |
| Place of a node | | 1 000 000 from the origin, and 100 000 for a side |
| Form: components, with each item of a template | 200 | 1000 |
| Form: components inside each other | 8 | 16, and 18 with the surfaces inside it |
| Form: inputs | 30 | 200 |
| Table: rows, columns | 500, 10 | 10 000, 60 |
| Tree: items. Log: lines | 1000 | 20 000 |
| One line of a log, one cell, one label | 200 characters | 4000 |
| `Code` | 500 lines | 128 KiB |
| All `Text` of one form | 5000 characters | 30 000 |
| Chart: points of a line | 1000 | 50 000. Send what the width can show |
| Chart: bars, dots or cells. Series | 1000, 6 | 10 000, 50 |
| Data of one surface | 1 MiB | 32 MiB |
| A write past the end of a list | | 1000 places |
| All surfaces on the screen | 500 components | 2000 |

**Rows inside rows add up.** The layout measures what is in a `Row` once more, so a component inside three rows
costs four times as much as one in no row. Columns, cards, lists and tabs add nothing. The message speaks of
"steps of layout", with a limit of 2000. A `Scroll`, a `Split`, a `Panel` or a `Cell` starts the count again.
Heavy components count for more than one: a table, a tree, a log or a code block for 50, a chart for 20, an
input or a `Stat` for 5.

**Changes are joined.** The screen is drawn once for each frame, at most 60 times a second, however often you
write. When a batch of changes takes long, the next one waits as long. Send only what changed: one write of a
cell costs less than a new list.

The script has one thread. While a step runs, no event is handled. A step over 50 ms is worth a look, and
the Stats tab shows the longest one.

A timer that is due while a step runs fires after the step. Do work that must not be late in small steps.

The share of the processor is measured on Linux only today. On macOS and Windows a space is not slowed
down, and the processor and memory numbers of the Stats tab are empty.
