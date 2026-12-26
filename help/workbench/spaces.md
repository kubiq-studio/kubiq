---
id: workbench-spaces
title: Spaces
summary: Run the small applications that you and your agents make, write them as projects, and publish signed versions.
keywords: [space, mini app, dashboard, board, form, canvas, package, kubiqspace, permission, consent, reload, processor, memory, registry, publish, sign, version, editor, manifest, space.toml, problems, tests, devtools, console, inspector]
context: [rail.spaces]
targets: [ui.rail.mode.spaces]
order: 170
status: draft
related: [settings-spaces, how-to-build-a-space-with-an-agent, workbench-modes]
---

A *space* is a small application that runs inside the window: a board, a form, a dashboard or a canvas.
Pick **Spaces** ![Spaces](../img/ui/mode-spaces.png) on the rail to run one. It works with no project open.

A space is a folder with a `space.toml` file, or one package file that ends in `.kubiqspace`. You write a
space in its folder, which opens as a normal project. You publish its versions to your *registry*, which
is a list of signed packages on this computer.

## The parts

| Part | What it does |
|---|---|
| **This project**, **Yours**, **Registry**, **Examples** | The list: the project's `spaces/` folder (or the project folder, when it has a `space.toml`), your own and added folders, packages, and the built-in examples. The examples show only while **Enable dev settings** is on in **Settings › Experimental** |
| **New space…**, **Add folder…**, **Open package…** | Makes a space, or puts a folder or package of this computer on the list |
| **Read the list again** | Reads the list from disk |
| A card | **Open** runs it; **Edit as a project**, **Edit code** or **See the code** shows its source; **Clone…** copies it; **Publish…** makes a version; **Take it off the list** deletes no file |
| **dev** | The space runs from its folder, and not from a published package |
| Tabs | The open spaces, with a dot for the state; **All spaces** shows the list, **Running spaces** shows the costs, and **×** closes a space |
| **Commands**, **Permissions** | The commands of the space, and its consent card with your answers |
| **Reload the space** | Loads the space again |
| **Developer tools** | **Console**, **Inspector**, **Messages** and **Stats** of the running space |
| **Code** | Puts the source beside the space, or puts it away. For a space of another folder it is **Edit as a project** |

### The consent card

A space starts with no power over your files, the network or programs. Before it runs, a card lists
each thing that it asks for, with a risk level. Pick **Deny** or **Allow** on each row, then press
**Start with N of M**. High-risk rows start at **Deny**. **Deny all** starts the space with none of them.
**Remember for this space** keeps your answers.

The card also says **Signed with key …** or **Not signed**. A key shows that two versions have one
author. It does not show who that is. Kubiq asks again when the request, the source of the code or the
project changes. Only you answer this card. An agent cannot.

### The source of a space

Each save shows at once in the running space.

| Part | What it does |
|---|---|
| **Files** | The file list; **New file…**, **Rename the file…** and **Delete the file…** change it |
| **Save** | Saves the file in front, also with **⌘S** / **Ctrl+S** |
| **Check** | Looks for problems; the line under the editor counts them, and a click on one goes to its place |
| **Run tests**, **Restart** | Runs the tests, or starts the space again; both save first |
| **Ask an agent…** | Opens the new agent dialog, set up for this space |
| **Pin libraries** | Writes the hash of each library into the manifest |
| **Clone the space…**, **Publish…** | Copies the space, or puts a signed version into your registry |

Open `space.toml` and pick **Form** or **Text**. Both edit the same text, and the form keeps your
comments. **What the user will be asked** shows the rows of the consent card before you run the space.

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

- Run a space: press **Open** on its card. It opens in the project in front and stays in that project.
- Make a space: press **New space…**. **Its own folder** makes a project that you can keep in Git.
  **This project** puts it in the `spaces/` folder.
- Change a space: press **Edit as a project**. Its folder opens as a project, and the space runs from there.
- Make one with an agent: [Build a space with an agent](how-to-build-a-space-with-an-agent).
- Publish a version: press **Publish…**, check the **Version** and press **Publish**. Kubiq checks and tests
  the space, then signs the package. You can keep the published version open beside the **dev** one. Each has
  its own data and permissions. A new published version keeps the data and permissions of the last one.
  When the dialog says that another folder published the same id, go on only when it is the same space.
- Go back to an older version: press **Open** on its card in **Registry**. Kubiq asks before it runs.
- Change your answers: press **Permissions**. The space starts again.
- Turn spaces, or parts of what they may use, off: [Spaces settings](settings-spaces).
- See the costs: **Running spaces** shows **Processor**, **Real memory**, **Busy**, **Pages** and
  **Drawing** for each. **Stop** ends a space and closes its tab. All pages share one **Browser** line.

A space in a folder reloads on each save. Its state stays. A space keeps running when you switch mode,
until you close its tab or the window.

## When something goes wrong

- **A space stopped.** The card shows why. Press **Reload**, or **Open the console**.
- **The new version did not load.** The last good one still runs. Press **Show** to read the error.
- **Off in the settings.** Turn it on in [Spaces settings](settings-spaces).
- **Kubiq did not publish.** The dialog says why: a problem, a failed test, a file that changed during the
  tests, or a version that is in the registry already. A library with no hash is one cause: press **Pin libraries**.
  From a card, save the changes of the open editor first.
- **A package or a built-in example.** Both are read-only: press **Clone to edit**.
- **A file changed on disk too.** Press **Overwrite**, or **Take the file from disk**.
- **The space waits for permission in a test.** Run the space, answer its card, then run the tests again.
- **A narrow window** shows the code alone. Widen it to see the space beside the code.
- **A project on another machine.** Spaces run on this computer only. They do not run on a remote
  host, and they cannot use the folder of a remote project.
- **What a space cannot do.** It cannot use a file, a host or a program that its file does not name
  and you did not allow. It cannot read the clipboard, delete tasks or read a conversation.
- **The lock on the process.** The process of a space is fully locked in on Linux only. On macOS and
  Windows, run only spaces that you trust.
- **Your key.** The file `spaces/author.key` in the Kubiq configuration folder signs your versions. Keep a
  copy in a safe place. A version signed with another key starts with no data and asks for permission again.
