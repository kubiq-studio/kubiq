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
| **Current project**, **Registry**, **Examples** | The list: the spaces of the project in front, your packages, and the built-in examples. **Current project** also has the spaces with the tag **App** of the other open projects. A group with nothing in it is not there. The examples show only while **Enable dev settings** is on in **Settings › Experimental** |
| **New space…**, **Open folder…**, **Open package…** | Makes a space, or runs a folder or package of this computer |
| **Read the list again** | Reads the list from disk |
| A card | **Open** (the triangle) runs it; **Edit code** shows its files in the IDE; **Clone…** copies it; **Publish…** makes a version; **Take it off the list** deletes no file |
| **dev** | The space runs from its folder, and not from a published package |
| **Running**, or another state | The space is open in this project. **Open** shows it |
| **App** | The space runs once for the whole window, and you see it in each project |
| **Running spaces**, **All spaces** | Shows the spaces that run in all projects with their costs, or goes back to the list |

### A space that runs

Each space that runs is a tab of the window, with its icon and a mark for its state. You see the same tab in
**Spaces**, **IDE** and **Explorer**. **×** closes the space. You can drag the tab to a side of the window.

You see the spaces of the project in front and the ones with the tag **App**. The spaces of your other projects
keep running, and their tabs come back with their project. The same space can run in several projects at the
same time, once in each.

Everything else is in the menu behind the three dots, under the tab:

| Part | What it does |
|---|---|
| The first line | The version, and **folder** or **package** |
| **Permissions** | Its consent card, with your answers |
| **Reload** | Loads the space again |
| **Developer tools** | Shows or hides one panel in the bottom dock, with the tabs **Console**, **Inspector**, **Messages**, **Stats** and **Checks**. It shows the tools of the space in front |
| The commands | What the space itself offers, with its keys |
| **Edit code**, **Publish…**, **Ask an agent…** | For a space that you write |

A space can have panels in the side docks. They work as the other panels there.

### The consent card

A space starts with no power over your files, the network or programs. Before it runs, a card lists
each thing that it asks for, with a risk level. Pick **Deny** or **Allow** on each row, then press
**Start with N of M**. High-risk rows start at **Deny**. **Deny all** starts the space with none of them.
**Remember for this space** keeps your answers.

The card also says **Signed with key …** or **Not signed**. A key shows that two versions have one
author. It does not show who that is. Kubiq asks again when the request, the source of the code or the
project changes. Only you answer this card. An agent cannot.

### NSH views

Some spaces draw a part of their screen as an *NSH view*, a custom screen that Kubiq draws itself. The consent
card has the row **Run views of the space inside Kubiq** at medium risk. A view cannot use your files,
programs or the network. It gives less protection than a form or an HTML page, so allow it only for a space
that you trust. To turn views off, turn off **NSH views** in [Spaces settings](settings-spaces).

A space can require a Kubiq that is built on GPUI Fast. Each space with an NSH view does. On another build,
its card shows **This space requires Kubiq on GPUI Fast**, and it does not open.

### The files of a space

A space is a normal project. Press **Edit code**: its files are in the explorer and the editor of the
[IDE](workbench-modes), and the running space is a tab beside them. Each save shows at once in the space.

The **Checks** tab of the developer tools looks for problems, runs the tests and pins the libraries. A click on a problem opens the
file at its line.

Open `space.toml` to edit the manifest as a form or as text. Both edit the same text, and the form keeps your
comments. **What the user will be asked** shows the rows of the consent card before you run the space.
**Opens in** sets where the tab of the space goes first: the main view, or a side dock for a space that
goes with your other work. **Tags** are words that its card shows.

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
- Find a space of another project: press **Running spaces**. Each row has the tag **App** or the name of its
  project. Click a row to go to that project and see the space.
- Make a space: press **New space…**. **Its own folder** makes a project that you can keep in Git.
  **This project** puts it in the `spaces/` folder.
- Change a space: press **Edit code**. Its project opens in the IDE, and the space runs beside the files.
- Make one with an agent: [Build a space with an agent](how-to-build-a-space-with-an-agent).
- Publish a version: press **Publish…**, check the **Version** and press **Publish**. Kubiq checks and tests
  the space, then signs the package. You can keep the published version open beside the **dev** one. Each has
  its own data and permissions. A new published version keeps the data and permissions of the last one.
  A bar shows the progress, and **Cancel** stops the publish and changes nothing.
  When the dialog says that another folder published the same id, go on only when it is the same space.
- Go back to an older version: press **Open** on its card in **Registry**. Kubiq asks before it runs.
- Change your answers: press **Permissions** in the menu of the space. The space starts again.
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
  Save the changes of the open files first.
- **A package or a built-in example.** Both are read-only: press **Clone…** and edit the copy.
- **The space waits for permission in a test.** Run the space, answer its card, then run the tests again.
- **A project on another machine.** Spaces run on this computer only. They do not run on a remote
  host, and they cannot use the folder of a remote project.
- **What a space cannot do.** It cannot use a file, a host or a program that its file does not name
  and you did not allow. It cannot read the clipboard, delete tasks or read a conversation.
- **The lock on the process.** The process of a space is fully locked in on Linux only. On macOS and
  Windows, run only spaces that you trust.
- **Your key.** The file `spaces/author.key` in the Kubiq configuration folder signs your versions. Keep a
  copy in a safe place. A version signed with another key starts with no data and asks for permission again.
