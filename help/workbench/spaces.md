---
id: workbench-spaces
title: Spaces
summary: Run the small applications that you and your agents make, answer what each one asks for, and see what they cost.
keywords: [space, mini app, dashboard, board, form, canvas, package, kubiqspace, permission, consent, reload, processor, memory]
context: [rail.spaces]
targets: [ui.rail.mode.spaces]
order: 170
status: draft
related: [workbench-space-ide, settings-spaces, how-to-build-a-space-with-an-agent, workbench-modes]
---

A *space* is a small application that runs inside the window: a board, a form, a dashboard or a canvas.
Pick **Spaces** ![Spaces](../img/ui/mode-spaces.png) on the rail to run one. It works with no project open. To write or change one, use the
[Space IDE](workbench-space-ide).

A space is a folder with a `space.toml` file, or one package file that ends in `.kubiqspace`.

## The parts

| Part | What it does |
|---|---|
| **This project**, **Yours**, **Packages**, **Examples** | The list: the project's `spaces/` folder (or the project folder, when it has a `space.toml`), your library and added folders, packages, and the built-in examples. The examples show only while **Enable dev settings** is on in **Settings › Experimental** |
| **New space…**, **Add folder…**, **Open package…** | Makes a space, or puts a folder or package of this computer on the list |
| **Read the list again** | Reads the list from disk |
| A card | **Open** runs it; **Edit code** or **See the code** opens the Space IDE; **Clone…** and **Package** copy or pack it; **Take it off the list** deletes no file |
| Tabs | The open spaces, with a dot for the state; **All spaces** shows the list, **Running spaces** shows the costs, and **×** closes a space |
| **Commands**, **Permissions** | The commands of the space, and its consent card with your answers |
| **Reload the space** | Loads the space again |
| **Developer tools** | The console and other tools; see [Space IDE](workbench-space-ide) |
| **Edit in the Space IDE** | Opens the source of the space in front |

### The consent card

A space starts with no power over your files, the network or programs. Before it runs, a card lists
each thing that it asks for, with a risk level. Pick **Deny** or **Allow** on each row, then press
**Start with N of M**. High-risk rows start at **Deny**. **Deny all** starts the space with none of them.
**Remember for this space** keeps your answers.

The card also says **Signed with key …** or **Not signed**. A key shows that two versions have one
author. It does not show who that is. Kubiq asks again when the request, the source of the code or the
project changes. Only you answer this card. An agent cannot.

## What you can do here

- Run a space: press **Open** on its card. It opens in the project in front and stays in that project.
- Change your answers: press **Permissions**. The space starts again.
- Make one with an agent: [Build a space with an agent](how-to-build-a-space-with-an-agent).
- Turn spaces, or parts of what they may use, off: [Spaces settings](settings-spaces).
- See the costs: **Running spaces** shows **Processor**, **Real memory**, **Busy**, **Pages** and
  **Drawing** for each. **Stop** ends a space and closes its tab. All pages share one **Browser** line.

A space in a folder reloads on each save. Its state stays. A space keeps running when you switch mode,
until you close its tab or the window.

## When something goes wrong

- **A space stopped.** The card shows why. Press **Reload**, or **Open the console**.
- **The new version did not load.** The last good one still runs. Press **Show** to read the error.
- **Off in the settings.** Turn it on in [Spaces settings](settings-spaces).
- **A project on another machine.** Spaces run on this computer only. They do not run on a remote
  host, and they cannot use the folder of a remote project.
- **What a space cannot do.** It cannot use a file, a host or a program that its file does not name
  and you did not allow. It cannot read the clipboard, delete tasks or read a conversation.
- **The lock on the process.** The process of a space is fully locked in on Linux only. On macOS and
  Windows, run only spaces that you trust.
