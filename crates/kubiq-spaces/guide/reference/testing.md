# Test a space

A test starts the space with no window, sends steps to it, and says what the interface must hold.
The tests are the files `tests/*.json` beside `space.toml`. `space_test {path}` runs all of them.
`space_test {path, file}` runs one. A space with no test gets one case that only starts it, with each
permission allowed.

The check runs first. With an error in it no test runs, and the answer has its problems in `check`. `check: false`
runs the tests without it. A case that fails has:

| Field | Means |
|---|---|
| `step` | The number of the step that failed, from 1 |
| `failures` | The reason of each failure |
| `errors` | The error lines of the console, with their places |
| `shown` | The first texts that the surfaces had when the step failed |
| `console` | The console of the run |

## The file

```json run=counter/tests/count.json
{
  "name": "Counts and resets",
  "steps": [
    { "expect": { "text": "Count: 0" } },
    { "click": "Add one" },
    { "expect": { "text": "Count: 1" } },
    { "click": "Reset" },
    { "expect": { "text": "Count: 0", "noText": "Count: 1" } }
  ]
}
```

| Field | Means |
|---|---|
| `name` | The name in the report. The default is the file name |
| `allow` | `false` (default) denies each permission. `true` allows each. A list allows those rows |
| `kubiq` | Fake projects, tasks and agents: [kubiq.md](kubiq.md). Also the fakes [below](#fakes-of-api-05) |
| `errors` | `true` when an error line in the console is not a failure |
| `steps` | The steps, in order |

An unknown field is an error. A row name in `allow` has one of these forms: `proc:<name>`,
`http:<host>`, `fs:<root>:read`, `fs:<root>:write`, `web:connect:<origin>`, `web:resource:<origin>`,
`web:live`, `web:webgl`, `ui:nsh`, `kubiq:projects:current`, `kubiq:tasks:read`, `kubiq:agents:read`, `kubiq:agents:message`,
`connections:<provider>:read`, `connections:<provider>:write`, `secrets:<name>`, `oidc:<name>`,
`channel:functions`, `channel:events`, `agents:chat`, `agents:headless`, `pick:files`, `shell:<name>`, `tools:<server>:read`, `tools:<server>:write`.

## Permissions in a test

In Kubiq, a test gets a permission only when two conditions are true:

1. The test allows it in `allow`.
2. The user already allowed the same ask for this space.

Run the space with `space_run`, let the user answer the card, then run the test again. The report
names each permission that the test allowed and the user did not. The rows of `kubiq`, `connections`,
`secrets`, `agents`, `tools`, `pick`, `oidc` and `channel` are different. A fake answers them, so `allow` alone decides. A scope that is off in the settings stays off:
[scopes.md](scopes.md). Outside Kubiq, the file alone decides.

A test has its own data folder, which goes away after it. So `state` starts empty. Pages do not run in
a test. One test has 60 s.

## Steps

Each step is an object with one key. A step that fails ends the test.

| Step | Does |
|---|---|
| `{"wait": 300}` | Waits for milliseconds |
| `{"click": "Add one"}` | Clicks the component with that label, text, title or placeholder |
| `{"click": {"component": "save", "surface": "editor"}}` | Clicks by id. `context` adds values to the event |
| `{"fill": {"text": "Name", "value": "relay"}}` | Writes into a control that has a bound value |
| `{"expect": {…}}` | See below |
| `{"command": "reset"}` | Runs a command of the space |
| `{"eval": "code"}` | Runs code in the script |
| `{"reload": true}` | Loads the space again |
| `{"kubiq": {"current": null}}` | Replaces those keys of the fake, as a change in Kubiq |
| `{"action": {"surface", "component", "name", "context"}}` | Sends the event of a component |
| `{"input": {"surface", "pointer", "value"}}` | Writes to the data model of a surface |
| `{"canvas": {"surface", "event"}}` | Sends a canvas event: [canvas.md](canvas.md) |
| `{"pick": ["id"]}` | Answers the dialog of a selection. See below |
| `{"confirm": true}` | Says yes, or with `false` no, to a confirm or to a site |
| `{"start": true}` | Accepts, or with `false` cancels, the dialog that starts an agent. It keeps the values that the dialog opened with |
| `{"signIn": {"code": "c1"}}` | Answers the dialog of a sign-in, and plays the service. The object has the parameters of the answer. `false` cancels |
| `{"call": {"function", "args", "agent"}}` | Calls a function of `channel.expose`, as an agent does. See [below](#calls-of-agents) |
| `{"answer": true}` | Answers the open dialog: `true` for a confirm, a text for a prompt, `null` for a cancel |
| `{"layout": {"change"}}` | The user closes, chooses or resizes a panel |

`click`, `fill` and `answer` try again for 3 s, as `expect` does. `click` and `fill` need one match. With more, the error lists the ids: use `component`. `click` and
`fill` work on A2UI surfaces only. Give an `id` to each component that a test uses.

## Fakes of API 0.5

A test never reaches a real service, keychain, agent or tool. Put what they give in `kubiq`:

```json
{
  "current": "p1",
  "projects": [{ "id": "p1", "name": "relay", "healthy": true, "openPanes": 0 }],
  "connections": {
    "list": [{ "id": "c1", "provider": "github", "label": "Work", "account": "ada", "instance": null }],
    "answers": { "GET /user/repos?per_page=20": { "status": 200, "body": [{ "full_name": "ada/relay" }] } }
  },
  "secrets": { "names": ["openai"] },
  "runs": { "says": [
    { "type": "text", "text": "Looks good." },
    { "type": "end", "ok": true, "text": "Looks good." }
  ] },
  "tools": {
    "list": [{ "server": "kubiq-kb", "name": "list_kb_documents", "description": "", "schema": {} }],
    "answers": { "kubiq-kb/list_kb_documents": [] }
  }
}
```

* The key of a connection answer is the method, a space, and the path with its query. A call with no answer
  fails and names the key.
* The value of a fake secret `name` is `fake-<name>`.
* `runs.says` is what each agent that the space starts says. Each `agents.start` needs the step `start`.
* `instances` has the lists `database`, `store` and `tab` for `tools.pick`. Each entry has `id`, `name` and
  `driver`.
* `tools.confirms` lists tools, as `server/tool`, that ask for a yes. The tools that run or write ask also
  without it.
* A tool answer `{"error": "..."}` is a failure.

The dialog of a script (`ui.confirm`, `ui.prompt`) takes the step `answer`. In a test too, it fails with `denied`
and `dialog` for one minute after 3 cancels in a row. The step `confirm` is for a confirm of Kubiq only.

The step `pick` answers the dialog. It takes a list of ids for a connection, a project or an agent. It takes
the value for a secret. It takes paths of files in the space for `fs.pick`: the test copies them. For `save`
it takes the name of the new file. An empty list cancels. A dialog of a `use` or of a provider name in
`fetch` takes `pick` too. A test remembers no choice. `space_act` refuses `confirm`, `start` and `pick`.

```json
{ "pick": ["c1"] }
```

The step `signIn` sends the answer and the state of this sign-in to the endpoint, as a browser does. No page
opens. `{"error": "access_denied"}` is a no at the service. The token request uses `http.fetch`, which is
real. `space_act` has no step `signIn`.

`shell`, `proc` and `http` are real in a test, so they need the answer of the user.

## Calls of agents

The step `call` calls a function of [`channel.expose`](kubiq.md#functions-and-events-for-agents). `args` is
`null` when it is absent, and `agent` is `test`. The answers are in `/returned`, in the order in which they
came. The events that left are in `/emitted`. Each of the two keeps the last 50.

```json
{
  "allow": ["channel:functions", "channel:events"],
  "steps": [
    { "call": { "function": "notes.add", "args": { "text": "Call Ada" }, "agent": "Reviewer" } },
    { "expect": { "at": "/returned/0", "equals": { "ok": true, "value": { "id": 1 } } } },
    { "expect": { "at": "/emitted/0", "equals": { "event": "notes.changed", "data": { "open": 1 } } } },
    { "call": { "function": "notes.add", "args": { "text": 7 } } },
    { "expect": { "at": "/returned/1/ok", "equals": false } }
  ]
}
```

With `ok` `false`, `value` is the text of the error. `space_act` has no step `call`, because an agent has the
tool `space_call`.

## `expect`

A test tries an expectation again for 3 s, because a timer or a call may still run.

| Key | True when |
|---|---|
| `surface` | Alone: the surface exists. With `text` or `noText`: they look at this surface only |
| `text` | A surface shows a text that contains it |
| `noText` | No surface shows it |
| `toast` | A toast contains it |
| `console` | A console line contains it |
| `dialog` | The title or the text of the open dialog contains it |
| `at` and `equals` | The value at this JSON Pointer of the screen is equal to `equals` |

`at` points into the screen: `/surfaces`, `/layout`, `/commands`, `/status`, `/toasts`,
`/dialogs`, `/console`, and `/files` for the files that the space opened in the editor. For agents there are
`/channel/functions`, `/channel/events`, `/returned` and `/emitted`. A list that is empty is not there.
`text` sees A2UI and canvas surfaces, not pages and not NSH views.

Write one file for each thing that a person comes to do. Keep the files with the space.

## A space with an NSH view

A test does not run a view. The screen holds the file of the view, its `data` and the last 50 events that the
program sent to it, not the inside of the view.

| `at` | Holds |
|---|---|
| `/surfaces/<id>/view` | The file, for example `ui/App.tsx` |
| `/surfaces/<id>/data` | The `data` option |
| `/surfaces/<id>/told/0` | An event: `{"kind": "emit", "name": "jobs", "data": …}` |

The surface is there only with `ui:nsh` allowed, on Kubiq on GPUI Fast. With `allow` `false`, a test sees the
form that stands in for the view. `space_screenshot` gives no picture on GPUI Fast, so ask
the user to look at the view. See [nsh.md](nsh.md#test-and-look).
