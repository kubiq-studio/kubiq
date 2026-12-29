# Scopes: what the user can turn off

A scope is a part of the API that the user can turn off in **Settings > Spaces**. A scope is not a
permission. The manifest asks, the user answers the card, and the scopes stand above both.

| Scope | The user sees | Covers |
|---|---|---|
| `http` | HTTP requests | `http.fetch` |
| `web` | Network for pages | `[web]` `connect` and `resource` |
| `web-live` | Live pages | `ui.html` with `render: "live"` |
| `web-gl` | Graphics card for pages | `[web]` `webgl` |
| `ui-nsh` | NSH views | `ui.nsh` |
| `fs-read` | Read files | `fs.read`, `fs.list`, `fs.exists` under the roots of the manifest |
| `fs-write` | Write files | `fs.write` under those roots |
| `proc` | Run programs | `proc.exec` |
| `proc-stream` | Long-running programs | `proc.spawn` |
| `projects` | See the current project | `projects` |
| `projects-all` | See every project | `projects = "all"` |
| `tasks-read` | See tasks | `tasks.list`, `tasks.on` |
| `tasks-write` | Change tasks | `tasks.create`, `move`, `setTitle`, `comment` |
| `agents-read` | See agents | `agents` |
| `clipboard` | Write the clipboard | `ui.clipboard.write` |
| `fs-pick` | Ask for files | `fs.pick` and `$picked` |
| `connections` | Use connections | `connections` |
| `connections-write` | Change through connections | The rows with `access = "write"` |
| `secrets` | Keep secrets | `secrets`, and the marks in `http.fetch` |
| `agents-message` | Write to agents | `agents.pick`, and `send` and `cancel` to that agent |
| `agents-start` | Start agents | `agents.start` |
| `agents-headless` | Start agents with no tab | `agents.start` with `kind: "headless"` |
| `shell` | Run shell lines | `shell` |
| `tools-read` | Read with the tools of Kubiq | `tools` that only read |
| `tools-write` | Change with the tools of Kubiq | `tools` that can change something |
| `oidc` | Sign in at a service | `oidc` |
| `channel` | Work with agents | `channel`. With the scope off it throws nothing, and agents see nothing |

## Who turns a scope off

The user sets a scope for the application, for one project or for one space. For a project the value of
the project wins over the value of the application. For a space with `scope = "app"` only the application
counts. There are two switches: the general one, and the one of the space. Both must be on. So a
general "on" does not turn on a space that the user turned off by name. The user can also turn off all
spaces, or one space. Such a space does not run.

A change of the settings starts a running space again.

## In the script

A scope that is off takes its rows off the card. A call under it rejects with the code `denied`, as after
a "no". Since API 0.4 the script can ask first. It needs no permission.

```ts check
import { scopes } from "kubiq";

async function explain(): Promise<string | null> {
  const state = await scopes.state("proc");
  if (state === "off") return "Turn on \"Run programs\" in Settings > Spaces.";
  if (state === "denied") return "Allow the program on the permission card.";
  return null;
}
void explain();
```

| Call | Gives |
|---|---|
| `scopes.list()` | Each scope with its state |
| `scopes.state(id)` | `granted`, `denied`, `not-asked` or `off` |
| `scopes.has(id)` | `true` for `granted` |

## Degrade, do not stop

A good space works with less. For each scope that it asks for:

* Keep the screen. Say which part is missing and where the user turns it on.
* Offer sample data with a clear label, when that helps.
* Do not ask again in a loop.
