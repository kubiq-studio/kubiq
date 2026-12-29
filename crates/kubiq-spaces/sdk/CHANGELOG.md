# Changes of the space API

One section for each version, the newest first. `docs/api-versioning.md` says which number goes up.
A section names each thing that changed or went away, with the before and the after.

## 0.9.0

Links to web pages, and WebGL.

- **Links.** `links.open(url)` opens a web page in an action of the user. Kubiq shows the address, and the user
  selects the browser of the system or the one of Kubiq. No permission is necessary.
- **Texts and pages.** A click on an `http` or `https` link in the Markdown of a `Text`, or on an `<a>` in an HTML
  page, does the same. Before, it did nothing. This holds for each version.
- **WebGL.** `webgl = true` under `[web]` lets the browser that draws the pages use the graphics card. It needs
  the permission `web:webgl` and the scope `web-gl`.

No name changed and nothing went away, so a space moves from 0.8 with one edit: `api = "0.9"`.

## 0.8.0

The look of Kubiq in NSH views.

- **Kit.** A view imports `Panel`, `Card`, `Button`, `Choice`, `Field`, `Chip` and `Label` from
  `kubiq/nsh/kit`. They are square, with a coloured left edge, as the controls of Kubiq.
- **Look.** `ui.nsh(id, file, { look: "standard" })` keeps the corners and the type sizes of Tailwind. The default is
  `"kubiq"`. A space of 0.7 can write it too.
- **Theme.** In each view with the look `kubiq`, also of 0.7, `rounded-*` is square, but not `rounded-full`. `text-xs` to `text-lg` are
  the type sizes of Kubiq, and `font-mono` is its font. A view follows the interface size and the accent.
  New colour tokens: `primary-soft`, `primary-muted`, `destructive-soft`, `faint-foreground`, `disabled` and
  `disabled-foreground`. For one round corner, write a length: `rounded-[8px]`.

No name changed and nothing went away, so a space moves from 0.7 with one edit: `api = "0.8"`.

## 0.7.0

Views in TSX that Kubiq draws with NSH.

- **NSH views.** `ui.nsh(id, file, options)` opens a surface from a `.tsx` file of the space. The view imports
  `nsh` and `nsh/base`, and it speaks to the program with `kubiq/nsh`: `space.data`, `on`, `emit` and `call`.
  The surface has `emit`, `on` and `expose`, as a page does. It needs `nsh = true` under `[ui]`, the
  permission `ui:nsh` and the scope `ui-nsh`. Only Kubiq on GPUI Fast has NSH. Another build does not load a
  space with `nsh = true`.
- **Requirements.** `requires = ["gpui-fast"]` under `[space]` names what the build of Kubiq must have. Another
  build does not load the space, and says why.

`Surface.kind` has the new value `nsh`, and `PermissionError.permission` the new value `ui:nsh`.
No name changed and nothing went away, so a space moves from 0.6 with one edit: `api = "0.7"`.

## 0.6.0

Sign-in at a service, files in the editor, panels in the docks at any time, and functions for agents.

- **Sign-in.** `oidc.authorize(name, options)` signs the user in with OpenID Connect or OAuth 2.0, with the
  authorization code flow and PKCE, in the browser of the system. `[[permissions.oidc]]` and the scope `oidc`.
  The script gets the code and exchanges it itself. In a test, the step `signIn` answers it.
- **Editor.** `editor.link(path, line?)` makes a link to a file of the project, for the Markdown of a `Text`
  and for `<a>` in a page. `editor.open(path, line?)` opens the file in an action of the user. No permission.
- **Docks.** `layout.dock(side, panel)` opens a panel in the docks of the window and brings it to the front,
  8 at most.
- **The application.** `[space]` can have `scope = "app"`. The space then runs once in the window for all
  projects, its tab stands under each of them, and `$project` names nothing. The default is `"project"`.
- **Agents.** `channel.expose(name, options, run)` lets agents of Kubiq call a function of the running space,
  and `channel.event(name, options)` sends events to the agents that subscribed. `[permissions.channel]` with
  `functions` and `events`, and the scope `channel`. In a test, the step `call` stands for an agent.

`PermissionError.permission` has two new words: `oidc` and `channel`.
No name changed and nothing went away, so a space moves from 0.5 with one edit: `api = "0.6"`.

## 0.5.0

What the user selects, and more of Kubiq. Each part has a table of its own in the manifest and a scope.

- **Files.** `fs.pick(options)` asks the user for files anywhere on the disk, with `[permissions.pick]`. The
  answer has paths under `$picked`, which work in each call of `fs`. `fs.readBytes` and `fs.writeBytes` are
  for files that are not text.
- **Connections.** `connections.pick`, `list` and `fetch` send requests with a connection of the user. The
  user selects which one, and the space never sees the credential. `[[permissions.connections]]`.
  `connections.use` asks only when nothing is selected, and `fetch` takes the name of a provider and then
  does the same.
- **Secrets.** `secrets.ask`, `set`, `has`, `delete` and `use` keep a key and put it into a header of
  `http.fetch`. No call gives one back. `[[permissions.secrets]]`, with `body = true` for the body.
- **Agents.** `agents.pick`, `send` and `cancel` reach an agent that the user selected, with
  `agents = "message"`. `agents.start` starts one, and `agents.stop` ends it, with `[permissions.agents]`.
  The user confirms each start in a dialog and can change its setup. In a test, the step `start` answers it.
- **Projects.** `projects.pick` asks the user for one more project.
- **Shell.** `shell.run` and `shell.spawn` run lines that the manifest writes down.
  `[[permissions.shell]]`.
- **Tools.** `tools.list` and `tools.call` use the tools of the MCP servers of Kubiq.
  `[[permissions.tools]]`. `tools.pick` asks the user for a database, a store or a tab for them.
- **Browser.** The tools of `kubiq-browser` work in tabs from `browser_open` and in selected ones, and only on
  sites that the user allowed one by one. `browser_screenshot` is refused.
- **Tools that run or write.** `run_cells` and `kernel` of `kubiq-notebook`, `request_run` and `request_check`
  of `kubiq-runbook`, `kubiq-sql-write` and `kubiq-store-write` each need a yes of the user for each call.
- **What the user selects** holds until the space closes, also after a reload. With "Remember"
  in the dialog it holds the next time too. The setup of an agent holds only with "Remember". The
  permissions of the space list it, with "Remove".

`PermissionError.permission` has new words: `pick`, `connections`, `secrets`, `agents`, `shell`, `tools` and
`dialog`.
No name changed and nothing went away, so a space moves from 0.4 with one edit: `api = "0.5"`.

## 0.4.0

- **Scopes.** `scopes.list()`, `scopes.state(id)` and `scopes.has(id)` say which parts of the API this run
  has. The user can turn a scope off in the settings of Kubiq, for all spaces, for a project or for one
  space. A call under such a scope rejects with the code `denied`, as after a "no" on the card.

- **The manifest.** `[space]` can have `tags`, and `pane` for the side of the window where the space opens.
- **Docks.** The panels of the side regions stand in the docks of the window when the space has a centre.
  `dock: false` keeps a panel in the space.

No name changed and nothing went away, so a space moves from 0.3 with one edit: `api = "0.4"`.

## 0.3.0

Nothing changed and nothing went away, so a space moves from 0.2 with one edit: `api = "0.3"`.

- **Live pages.** `ui.html(id, page, { render: "live" })` runs a page in a browser inside the window. It
  needs `live = true` under `[web]` in the manifest, and the user is asked.
- **More panels.** A region can be split: `{ direction, groups }`, with a `share` for each group.
  `layout.open` takes `near` and `split`. A panel with `dock: true` stands in the docks of the window.
- **Kubiq components** in `kubiq/a2ui`: see `guide/reference/a2ui.md`.

## 0.2.0

Kubiq itself: `projects`, `tasks` and `agents`, and the table `[permissions.kubiq]` in the manifest. A
`PermissionError` of them has `permission` `kubiq`. Nothing changed and nothing went away, so a space
moves from 0.1 with one edit: `api = "0.2"`. A space that stays at 0.1 runs as before.

## 0.1.0

The first version: `kubiq`, `kubiq/a2ui`, `kubiq/jsx-runtime`, `window.space` and `page.css`.
`space.api` in a script is the full version that the host gave it.
