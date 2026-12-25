---
id: how-to-build-a-space-with-an-agent
title: Build a space with an agent
summary: Make a space, let an agent write and test it, answer its consent card and package it.
keywords: [space, agent, create, mini app, test, pack, kubiq-spaces, consent]
order: 140
status: draft
related: [workbench-space-ide, workbench-spaces, settings-spaces]
---

Use this when you want a small application for your project, and an agent to write it. Open the project first.

1. In [Space IDE](workbench-space-ide), press **New space…**. Give a **Name**, pick **Starts as**, set **Goes into** to **This project**, and press **Create**.
2. Press **Ask an agent…**. The [new agent dialog](agents-new-agent) opens with the `kubiq-spaces` tools and an **Initial prompt** about this space.
3. Pick a harness, finish the sentence after `What I want:`, and ask for tests. Press **Start**. **Start in terminal** ignores the prompt.
4. When the space waits for permission, read the card and answer it yourself. The agent never answers it. See [the consent card](workbench-spaces#the-consent-card).
5. Try the space beside the code. You and the agent see the same running space. Tell the agent what to change.
6. Press **Run tests**. If a test failed, open its row and give the text to the agent.
7. Press **Package**.

You see a message that names the package. It is in your library and on the list under **Packages**.
