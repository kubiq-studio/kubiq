# Versions of the API

The API of a space has one version for all of its parts: `kubiq`, `kubiq/a2ui`, `kubiq/jsx-runtime`,
`window.space` in a page and the default style of a page. It is `MAJOR.MINOR.PATCH`, as in npm.

## What to write

```toml
[space]
version = "0.1.0"      # the version of your space. You choose it
api = "0.5"            # the oldest version of the API that you tested with
```

`api = "0.5"` means what `^0.5` means in npm: this version or a later compatible one. Write
`MAJOR.MINOR` and nothing else. `^0.1`, `0.x`, `*` and `0.1.0` are errors. `space_new` writes the
key with the newest version that it has.

| You write | Kubiq has | The space |
|---|---|---|
| `0.1` | 0.1.4 | runs with 0.1.4 |
| `0.1` | 0.1.4 and 0.2.0 | runs with 0.1.4 |
| `1.2` | 1.5.0 | runs with 1.5.0 |
| `1.5` | 1.2.0 | is refused |
| `1.2` | 2.0.0 and no 1.x | is refused |
| `0.1` | 0.2.0 and no 0.1 | is refused. Before 1.0 a new minor version may break |

Do not raise `api` because a newer version exists. Raise it when you use something that is newer. A lower
number runs for more users.

One Kubiq can hold more than one version, and it then runs spaces of each side by side. Today it has 0.1,
0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8 and 0.9. The newest is 0.9. Version 0.2 added `projects`, `tasks` and `agents` ([kubiq.md](kubiq.md)). Version 0.3 added split
regions and docks ([compose.md](compose.md)), live pages ([html.md](html.md)) and seven components of Kubiq
([a2ui.md](a2ui.md)). Version 0.4 added
`scopes` ([scopes.md](scopes.md)). Version 0.5 added what the user selects, `connections`, `secrets`, `shell`,
`tools` and agents that a space writes to and starts ([permissions.md](permissions.md), [kubiq.md](kubiq.md)).
Version 0.6 added `oidc` ([permissions.md](permissions.md)), `editor` and `channel` ([kubiq.md](kubiq.md)), and
`layout.dock` ([compose.md](compose.md)). Version 0.7 added NSH views, `ui.nsh` ([nsh.md](nsh.md)).
Version 0.8 added `kubiq/nsh/kit`, the controls of Kubiq for a view ([nsh.md](nsh.md#the-look-of-kubiq)).
Version 0.9 added `links` ([kubiq.md](kubiq.md#web-pages)) and `[web] webgl` ([html.md](html.md#webgl)). None changed anything else. A manifest with a table of 0.5 needs
`api = "0.5"`, and one with `[[permissions.oidc]]`, `[permissions.channel]` or `scope = "app"`
([package.md](package.md#project-or-application)) needs `api = "0.6"`. `[ui] nsh = true` needs
`api = "0.7"`, and `[web] webgl = true` needs `api = "0.9"`.

## Read it in the script

```ts check
import { space } from "kubiq";

console.log(`${space.name} ${space.version} on API ${space.api}`);
```

`space.api` is the full version that this run got, for example `0.1.3`. Use it in a bug report. To know
whether something newer is there, look for the thing itself and not for the number.

## What a refusal means

A refused space does not start. The reason is on the screen and in the console.

| Message | What to do |
|---|---|
| `API 1.5 required. This Kubiq has 1.2. Update Kubiq.` | The user updates Kubiq. Or you test with 1.2 and lower `api` |
| `API 0.1 required. This Kubiq has 0.2. Update the space.` | Move the space to the new version, as below |
| ``space.api `0.1.0` must be MAJOR.MINOR`` | Write two numbers |
| ``space.toml has no `space.api`.`` | Add the line that the message shows. A folder without it runs with the newest version. `space_pack` refuses it, and so does a run of a package |
| `` `src/main.ts` imports `x` from `kubiq`. API 0.1.0 has no such export. `` | `space_check` found a wrong name, or a name of another version |

When a reload is refused, the version of the space that ran before still runs.

## What a script must tolerate

A later compatible version may add things. Write code that does not break on them:

* **An unknown value** in what you receive: an event kind, an error, a side, a status. Give each `switch` a
  `default`, and each lookup by such a value a fallback.
* **An unknown property** on an event or a record. Do not compare whole objects and do not count keys.
* **One more argument** to your callback. Do not pass a function with an optional argument of its own
  straight to `on`. Write `on("open", (e) => open(e.id))`.
* **Text that people read.** The wording of an error or a console line can change in any version. Test the
  class, for example `e instanceof PermissionError`, not the message.

```ts check
import { ui } from "kubiq";

const LABEL: Record<string, string> = { left: "Before", right: "After" };
const board = ui.canvas("board", { connect: true });
board.on("connect", (e) => {
  const label = LABEL[e.toSide] ?? "";
  board.edge({ id: `${e.from}-${e.to}`, from: e.from, to: e.to, label });
});
```

What is in neither the type files nor this guide is not the API. It can go away in any version.

## Deprecated names

A name that will go away still works until the next major version. Before 1.0 that is the next minor one.
Three places tell you about it:

* The editor strikes it through, and its comment says what to use.
* The first use in a run writes one line: `x is deprecated since API 1.3. Use y.`
* `space_check` names each file that imports it. It sees imports only, not a member such as `ui.x`.

## Move a space to a new version

1. Run `space_check` and `space_run` on the old version. Remove every deprecated name first, because
   the new way is already there.
2. Set `api` to the new version, for example `api = "1.0"`.
3. Replace the type files in `types/`, and `web/page.d.ts` when the space has a page. `space_docs` gives the current
   `kubiq.d.ts`, `a2ui.d.ts` and `page.d.ts`.
4. Run `tsc --noEmit -p .` and fix what it finds. It finds names and types.
5. Read the changelog of the new version for what a type cannot show: a new default, another unit.
6. Run `space_test`, then `space_run`. Ask the user to look before and after.
7. Raise `version` of the space and pack it.
