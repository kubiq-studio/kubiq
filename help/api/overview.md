---
id: api-overview
title: API
summary: API mode — send HTTP requests that live in the project as OpenCollection files, with environments, secrets, examples and a history of the answers.
keywords: [api, rest, http, request, response, opencollection, environment, variable, secret, curl, example, header, body, auth, history, source]
context: [rail.api, panel.kubiq.api.request]
targets: [ui.rail.mode.api]
order: 10
status: current
related: [workbench-modes, workbench-rail, storage-overview]
---

**API** on the rail holds a project's HTTP requests. A request is a YAML file in the OpenCollection
format, so it goes through git with the code. API is off until a project asks for it: open the
project's settings, go to **General**, and light the **API** tile under **Modes**.

## The parts

| Part | What it does |
|---|---|
| The environment picker, at the top of the explorer | The environment that every request uses. The names of all sources are in one list. **Protected** marks one that asks before a request that changes data |
| **+** in the explorer header | A new request, folder, environment or source |
| The tree | Sources, then their folders and requests, then one **Environments** row for each source |
| The request tab | One request. **Request** is the form and **YAML** is the file's text. Both show the same text |
| The method, the URL and **Send** | **Send** becomes **Stop** while the request runs |
| The example picker, before **Send** | Named variants of the request. The same menu adds, renames and removes one |
| The row under the URL | The variables the request uses. A red one has no value |
| **Params**, **Headers**, **Body**, **Auth**, **Docs** | The parts of the request. The kind of the body or of the auth is a picker at the right of this row |
| **Body**, **Headers**, **Sent**, **History** | The answer, and the sends before it |

Right-click a row in the tree for its menu: **Open**, the **New** entries, **Clone**, **Rename**,
**Copy path** and **Delete**.

## What you can do here

- Add a source: in the project's settings, **APIs**, **Add source**. A source is a folder with an
  `opencollection.yml`. Kubiq also lists the collections that it finds in the project. It adds none
  without a click.
- Send a request: press **Send**, or press Cmd+Enter (Ctrl+Enter). You do not have to save first.
- Stop a request: press **Stop**, or press Cmd+. (Ctrl+.).
- Copy a request: press the clone button at the top of the tab, or **Clone** in the row's menu. The
  copy opens beside the original.
- Download an answer: press the down arrow above the body and choose a place. There is no download
  for a body over 32 MiB, because Kubiq does not hold all of it.
- Fill a table from the keyboard: Enter goes to the next cell and makes a new row after the last one.
  Up and Down change the row. Tab goes through every control.
- Paste a curl command into the URL field to fill the form. **Copy as curl** is in the tab's menu.
- Use a variable: write `{{name}}` in any field. Hold the pointer over its chip to see its value and
  where the value comes from. Click a red chip to set the value on this machine.
- Keep a secret: open the environment, tick **Secret** on the variable, type the value and press
  **Save**. The value is sealed on this machine. It is never in the file, and Kubiq never shows it.
- Save an answer: the **+** above the body, **Save as an example**, writes the response into the request's file as shown. Read it
  first, because it can hold a token.

## When something goes wrong

- **A variable has no value.** The request is not sent, and the answer area names the variable.
- **Kubiq asks about an origin.** A secret goes to a server for the first time only after your yes.
- **The file changed.** Another program wrote the file while the tab had changes. **Reload** takes
  the file. **Overwrite** keeps the tab.
- **A change is refused.** The form cannot write that change into the text. Make it in **YAML**.
