# Changes of the space API

One section for each version, the newest first. `docs/api-versioning.md` says which number goes up.
A section names each thing that changed or went away, with the before and the after.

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
