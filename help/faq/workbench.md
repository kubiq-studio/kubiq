---
id: faq-workbench
title: Workbench questions
summary: What people ask about tabs, panels and the window.
keywords: [tab, panel, dock, window, layout, rail, mode, dropdown, keyboard]
order: 20
related: [workbench-panels, panes]
---

## A panel or a whole region has disappeared. How do I get it back?

A region you close stays closed until you reopen it. Press its button in the title bar, and the region opens with that mode's own panel in it. A single panel closed from its tab is reopened from the new-pane chevron, for example **Logs**. See [Panels and the dock](workbench-panels).

## Why will a panel not stay where I dropped it?

Some kinds of panel only sit in some regions. The explorer stays in the left or right region and a file stays in the centre, so a panel dropped elsewhere goes back to its own region. Terminals, chats, the logs, search and outline can go anywhere. See [Split and move panes](how-to-split-and-move-panes).

## Can I move panels with the keyboard?

No. You move a panel by dragging its tab, and a tab's right-click menu offers **Hide**, **Close** and **Pin** but not a move. See [Split and move panes](how-to-split-and-move-panes).

## Can I use a dropdown with the keyboard?

Yes. Open the list, then press **Up** and **Down** to move between the rows and **Enter** to pick one. In a list with a search field, type to filter it. In a list that takes several values, **Enter** ticks or clears the row, and **⌘⏎** or **Ctrl+Enter** closes the list. **Escape** closes a list and picks nothing.

## Why does my tab have no ×?

The tab is pinned, and a pinned tab cannot be closed or hidden. Right-click it and pick **Unpin**. See [Hide or close a tab](how-to-hide-or-close-a-tab).

## Where is DB mode?

**DB** is off until a project asks for it. Open the project's settings, go to **General**, and light the **DB** tile under **Modes**. See [Rail modes](workbench-modes).

## How do I switch to another project?

Click the project's name in the title bar, or click its badge on the rail when the window holds several; **⌘1** to **⌘9** jump to the nth badge. Switching project keeps the mode you are on. See [The rail](workbench-rail).

## Why did the bell's list empty after I restarted Kubiq?

The notification list and any silences you set are kept only while Kubiq runs, so a restart clears both. The list also holds only the 200 most recent. See [Notifications](workbench-notifications).

## Why did Stop not end my command on a remote host?

Stop and a timeout end the `ssh` process on your machine. They do not signal the command on the remote host, which can run on after it. Check the host and end the command there. See [Run a cell on a remote host](how-to-run-a-cell-on-a-remote-host).

## Why is a value my remote cell wrote not in the next cell?

A cell that runs on a remote host or a connection gets its variables, but a value it writes to `$RUNBOOK_ENV` is not carried back. Local cells do carry it. Write the value into the next cell's command, or run both cells locally. See [The runbook editor](workbench-runbooks).

## Why does a cell show an error after I renamed a connection?

The name in **Runbook settings** and the `target=` on a cell are separate. Renaming a connection does not change the cells that name the old one. Open each cell's connection picker and pick the new name. See [Run a cell on a remote host](how-to-run-a-cell-on-a-remote-host).
