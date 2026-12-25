---
id: settings-spaces
title: Spaces settings
summary: Turn spaces on or off, limit what they may use, and read what a space asks for before it runs.
keywords: [spaces, scopes, permissions, run programs, clipboard, signature, manifest, disable, project settings]
order: 105
status: draft
related: [workbench-spaces, settings, settings-project]
---

Two sections decide what [spaces](workbench-spaces) may do. **Spaces** in [Settings](settings) holds the
rules of the application. **Spaces** in [Project settings](settings-project) holds the rules of one
project. A change applies at once. A running space whose rules change starts again.

## The parts

| Part | What it does |
|---|---|
| **Run spaces** | Off: no space runs, and the running ones stop |
| **What spaces may use** | One switch for each part: the network, files, programs, projects, tasks, agents and the clipboard |
| **The spaces** | Each space with its kind (**Example**, **Library**, **Project**, **Added folder** or **Package**) and its own run switch. An example shows only while **Enable dev settings** is on in **Settings › Experimental** |
| **Show the manifest** | Opens the inspector of one space |
| **Refresh** | Reads the list again |

The application switches are on or off. A project switch, and each switch for one space, offers
**Default**, **On** and **Off**. **Default** follows the next level, and its label says if that is on or off.

### One space

The inspector shows the path, the signer, the entry file, the limits, the libraries and the web origins.
**What it asks for** lists the rows of its consent card, with a risk level. A row that a rule turns off
says **Off in the settings**. **Parts of the API for this space** has one switch for each part that the
space asks for, with its state: **On**, **Off for all spaces** or **Off for this space**.

## Which value wins

Two rules must both say yes:

1. The general rule, for all spaces.
2. The rule of the one space.

In each rule, the value of the project wins over the value of the application. With no value, the answer
is on. An **On** for one space does not turn on a part that is off for all spaces.

A rule only takes a power away. A part that is on still needs your answer on the consent card. A call
to a part that is off fails in the space. Your earlier answers stay.

## What you can do here

- Read what a space asks for before you run it: **Show the manifest**.
- Stop one space everywhere: turn its run switch off in the application section.
- Allow programs in one project only: turn **Run programs** off for the application, then **On** in the
  project.

## When something goes wrong

- **The list of spaces did not load.** The message says why. Press **Refresh**.
- **A warning about locking in.** The process of a space is fully locked in on Linux only. On another
  system, run only spaces that you trust.
- **A space says a part is off.** Look for **Off** in the project first, then in the application.
