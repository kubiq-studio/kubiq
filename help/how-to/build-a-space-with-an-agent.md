---
id: how-to-build-a-space-with-an-agent
title: Build a space with an agent
summary: Make a space in a folder of its own, let an agent write and test it, answer its consent card and publish it.
keywords: [space, agent, create, mini app, test, publish, registry, kubiq-spaces, consent]
order: 140
status: draft
related: [workbench-spaces, settings-spaces]
---

Use this when you want a small application, and an agent to write it.

1. In [Spaces](workbench-spaces), press **New space…**. Give a **Name** and pick **Starts as**. Set **Goes into** to **Its own folder**, press **Choose…** to pick where it goes, and press **Create**. The space opens as a project in the IDE.
2. On the tab of the space, open the three dots and press **Ask an agent…**. The [new agent dialog](agents-new-agent) opens with the `kubiq-spaces` tools and an **Initial prompt** about this space.
3. Pick a harness, finish the sentence after `What I want:`, and ask for tests. Press **Start**. **Start in terminal** ignores the prompt.
4. When the space waits for permission, read the card and answer it yourself. The agent never answers it. See [the consent card](workbench-spaces#the-consent-card).
5. Try the space in its tab. You and the agent see the same running space. Tell the agent what to change.
6. Open the three dots and press **Developer tools**, then **Run tests** in **Checks**. If a test failed, open its row and give the text to the agent.
7. Open the three dots again. Press **Publish…**, check the **Version**, and press **Publish**. Only you can publish. The agent cannot.

You see the signed version on the list under **Registry**. Go on in the project, and publish again when the next version is ready.
