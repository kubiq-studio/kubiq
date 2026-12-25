---
id: workbench-space-ide
title: Space IDE
summary: Write a space beside its running preview, edit its manifest, check it, test it and package it.
keywords: [space, editor, manifest, space.toml, lint, problems, tests, pack, package, devtools, console, inspector]
context: [rail.space-ide]
targets: [ui.rail.mode.space-ide]
order: 180
status: draft
related: [workbench-spaces, how-to-build-a-space-with-an-agent, settings-spaces]
---

**Space IDE** ![Space IDE](../img/ui/mode-space-ide.png) shows the source of a space beside the running
space. Each save shows at once. It has the same list and tabs as [Spaces](workbench-spaces).

## The parts

| Part | What it does |
|---|---|
| **New space…** | Asks for a **Name**, **Starts as** (**Form**, **Canvas** or **Page**) and **Goes into** (**Your library** or **This project**, which is its `spaces/` folder) |
| **Code** | Puts the source beside the space, or puts it away |
| **Files** | The file list; **New file…**, **Rename the file…** and **Delete the file…** change it |
| **Save** | Saves the file in front, also with **⌘S** / **Ctrl+S** |
| **Check** | Looks for problems; the line under the editor counts them, and a click on one goes to its place |
| **Run tests**, **Restart** | Runs the tests, or starts the space again; both save first |
| **Ask an agent…** | Opens the new agent dialog, set up for this space |
| **Pin libraries** | Writes the hash of each library into the manifest |
| **Clone the space…**, **Package** | Copies the space into your library, or packs it into one file there |
| **Developer tools** | **Console**, **Inspector**, **Messages** and **Stats** of the running space |

### The manifest

Open `space.toml` and pick **Form** or **Text**. Both edit the same text, and the form keeps your
comments. The form has groups for the space, its entry, permissions, web, libraries and limits.
**What the user will be asked** shows the rows of the consent card before you run it. A problem shows at
its field and at its line.

### Tests

A test is a file `tests/*.json` in the space. It runs with no window, with its own data folder.

```json
{
  "name": "Counts and resets",
  "steps": [
    { "expect": { "text": "Count: 0" } },
    { "click": "Add one" },
    { "expect": { "text": "Count: 1" } }
  ]
}
```

A space with no test gets one check: that it starts. A test gets a permission only when the file has it
in `allow` and you allowed the same request for this space before.

## What you can do here

- Make a space and a package with an agent: [Build a space with an agent](how-to-build-a-space-with-an-agent).
- Make a package: press **Package**. The message has **Open it** and **Copy path**. The package is not
  signed, so a new version of it asks for permission again and starts with no data.
- Run code in the running space: type in **Evaluate in the running space** in the **Console**.

## When something goes wrong

- **A package or a built-in example.** Both are read-only: press **Clone to edit**.
- **A file changed on disk too.** Press **Overwrite**, or **Take the file from disk**.
- **The space waits for permission in a test.** Run the space, answer its card, then run the tests again.
- **There is no package.** The message says why. A library with no hash is one cause: press **Pin libraries**.
- **A narrow window** shows the code alone. Widen it to see the space beside the code.
