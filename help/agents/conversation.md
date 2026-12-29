---
id: agents-conversation
title: Inside a conversation
summary: The parts of a conversation — header, transcript, prompts, queue, activity bar, composer and footer — and the three-dots menu.
keywords: [composer, queue, activity, transcript, permission, three dots, info, fork, abort, enqueue]
order: 45
status: current
related: [agents-chat, agents-columns, agents-permissions]
---

A conversation looks the same in an [agents column](agents-columns), a [chat tab](agents-chat) and the
maximized chat. From top to bottom it is a header, the transcript, anything waiting on you, and the composer
with its footer.

## The parts

| Part | What it does |
|---|---|
| Header | The three-dots menu at the left and, at the right, a chip naming what the agent is doing |
| Transcript | Messages, thinking and tool calls; follows the end while you are there, and a **Go to last message** button appears when you scroll away |
| Tool call | A card with a verb, its target and a status; click to see its output or diff |
| Figure | A diagram or a chart the agent drew; click it to open it large |
| Canvas | A live page that a second agent keeps for this conversation; **Open** shows it in a tab |
| **N earlier calls** | Three or more tool calls of one kind fold into this row; click to open them |
| **THINKING** box | A run of reasoning in one box, open while the agent is still thinking |
| Permission prompt | On the tool call it concerns, with one button per answer the harness offers |
| **NEEDS YOU** strip | Above the footer, with **Yes**, **All** and **No** for the oldest request, each only if offered |
| Queued messages | Above the composer, oldest first, each with **Send ASAP**, edit and delete |
| Activity bar | A subagent chip on the left and a todo chip on the right; each appears only when it has something |
| Composer | The field, with its **+** for attaching files; its button is **Send**, **Stop**, **Enqueue** or **Steer** |
| Pickers beside **Send** | The model, thinking level and [permission mode](agents-permissions) the conversation runs with, each shown only if the harness offers it; change them at any point in the conversation |
| Footer | **ctx** (how full the context is now), **tot** (all tokens billed, subagents included) and rings for the account's plan |

## What you can do here

- Send with **Enter**; **⇧Enter** / **Shift+Enter** adds a line; **⌘Enter** / **Ctrl+Enter** sends too. **Up** on the first
  line walks back through what you sent, **Down** forward.
- While a turn runs, an empty composer offers **Stop**; with text typed it offers **Enqueue**, and the message goes
  when the turn ends. Native Codex offers **Steer**, which sends into the running turn at once.
- Attach files: the **+**, typing `@` at the start of a word, or pasting a copied file or picture. A tag turns
  yellow past 300 KiB and red past 500 KiB, because a large file costs context.
- Answer a prompt with its buttons, or press **⌘⌥Y** to allow and **⌘⌥N** to reject the oldest one. A long
  request shows an expand button that opens the full text. See [permission modes](agents-permissions).
- Click the subagent chip to read a subagent's own transcript; its first row returns to the main agent. The todo
  chip lists the plan.
- Answer a structured question the agent raises in its dialog; typing in the composer instead closes it.

## Figures

An agent can draw a diagram, a chart, a drawing, a still page or a set of cards and tables into its conversation. A Mermaid block in a reply draws as a picture too.

- Click a figure to open it large, where you can pan and zoom. The arrows go through its revisions, and the play
  button goes through its steps if it has any.
- Click a part that names a file or a folder to go there.
- Point at the card to copy the figure or save it to the project, as PNG, SVG or its source. Cards and tables
  give their source only.
- **Ask about this** puts the figure and the selected part into the composer, ready for your question.
- **Retry** draws a failed figure again. **Ask the agent to correct it** writes the request for you to send.

An agent in a terminal shows its figure in a tab instead. To stop agents from drawing, switch off **Agents can draw
figures** under **Settings**, then **Editor**.

## Canvases

A canvas is a live page beside the conversation, such as an animated flow or a chart that grows. Your agent opens it, and a second
agent writes the page. To allow this, switch on **Agents can open a canvas** under **Settings**, then **Editor**, and start a
new agent.

- **Open** on the card shows the page in a tab. On Linux the page opens in your browser.
- Write under the page to tell its agent what to change. This does not interrupt your conversation.
- Use the comment button, then click an element, to pin a comment to it. The agent answers in the comment.
- The arrows go through the revisions of the page. **Reload** starts the page again when it hangs.
- **Pin to chat** puts a picture of the page into the conversation. It works for a page that draws with SVG.
- **Save to project** writes the page into the `canvas` folder of the project, with one HTML file that opens without Kubiq. Saving again replaces the page.
- **Stop the agent** ends the work in progress. **Close canvas** ends the agent for good, and the page stays readable.
- **Retry** on a failed canvas sends your last messages again.

The page cannot read your files, and Kubiq blocks its requests. It can still send short texts out through name lookups, and
the blocks are tested in Chromium only. So the setting is off until you switch it on. Only Claude Code can write a canvas.

## The three-dots menu

The three-dots menu has three groups. Each item is dimmed, never removed, when it does not apply.

- **Stop** interrupts the turn and leaves the harness up. **Abort** kills a harness that stopped answering and
  keeps the conversation. **Unload** shuts it down and keeps the conversation. **Resume** starts it again.
- **Info** opens a panel with the harness, model, permission mode, account, token spend, context and the
  conversation's id, with buttons that reveal its folders. **Update agent settings** changes the model, effort, mode, extra
  folders, policies, MCP servers and skills of this agent. A running agent restarts, after a confirm, and
  continues with its history. **Fork** copies the conversation and launches a second
  agent from this point. **Make persistent** keeps it across restarts, where the harness allows.
  **Accept all** answers every permission for you. **Dump messages** writes its traffic to a file and copies the
  path.
- **Hide** closes this chat tab only. **Close** ends the conversation and deletes its transcript, after a confirm.

See [resume or fork a conversation](how-to-resume-or-fork-a-conversation).

## What the harness supports

To see what a harness can do, open **Info** from the three-dots menu and press **Capabilities**. In
[Settings](settings-harnesses) the same reading is on the harness's page, under **Capabilities**.

The dialog is titled with the harness's name and shows who answered and its protocol version, then groups of
capabilities. A check mark means the harness has it; a dash means it does not. Under **Authentication** the sign-in
methods it offers are listed, and the default one carries a check mark. The foot reads how long ago Kubiq learned this.
**Close** dismisses it. It only reports; nothing in it can be changed.

A harness that does not use the Agent Client Protocol has no such list, so its **Capabilities** button is dimmed. Before the
first agent on a harness connects, the dialog says the answer is discovered then.

## When something goes wrong

- **The harness failed to start.** The transcript shows the error with a **Retry**, which is the menu's **Resume**.
  Sending a prompt retries too.
- **The agent seems stuck.** Press **Stop**; if nothing answers, use **Abort** and then **Resume**.
- **No prompt appeared for a tool call.** **Accept all** is on for this conversation; the menu reads
  **Stop accepting all**.
- **No ring in the footer.** The harness stated no context window or plan limit, so none is drawn.
