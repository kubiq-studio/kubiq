# Test a space

A test starts the space with no window, sends steps to it, and says what the interface must hold.
The tests are the files `tests/*.json` beside `space.toml`. `space_test {path}` runs all of them.
`space_test {path, file}` runs one. A space with no test gets one case that only starts it, with each
permission allowed.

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
| `kubiq` | Fake projects, tasks and agents: [kubiq.md](kubiq.md) |
| `errors` | `true` when an error line in the console is not a failure |
| `steps` | The steps, in order |

An unknown field is an error. A row name in `allow` has one of these forms: `proc:<name>`,
`http:<host>`, `fs:<root>:read`, `fs:<root>:write`, `web:connect:<origin>`, `web:resource:<origin>`,
`web:live`, `kubiq:projects:current`, `kubiq:tasks:read`, `kubiq:agents:read`.

## Permissions in a test

In Kubiq, a test gets a permission only when two conditions are true:

1. The test allows it in `allow`.
2. The user already allowed the same ask for this space.

Run the space with `space_run`, let the user answer the card, then run the test again. The report
names each permission that the test allowed and the user did not. The rows of `kubiq` are different.
A fake answers them, so `allow` alone decides. A scope that is off in the settings stays off:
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
| `{"answer": true}` | Answers the open dialog: `true` for a confirm, a text for a prompt, `null` for a cancel |
| `{"layout": {"change"}}` | The user closes, chooses or resizes a panel |

`click`, `fill` and `answer` try again for 3 s, as `expect` does. `click` and `fill` need one match. With more, the error lists the ids: use `component`. `click` and
`fill` work on A2UI surfaces only. Give an `id` to each component that a test uses.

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
`/dialogs`, `/console`.
`text` sees A2UI and canvas surfaces, not pages.

Write one file for each thing that a person comes to do. Keep the files with the space.
