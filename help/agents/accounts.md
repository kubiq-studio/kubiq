---
id: agents-accounts
title: Accounts
summary: The entries of the Harnesses list, how to add, sign in or hide one, and how accounts differ from connectors.
keywords: [account, login, credentials, identity, sign in, sign out, hide, default, usage, plan]
order: 20
status: current
related: [agents-new-agent, agents-definitions, settings-harnesses, settings-connectors]
---

An account is the login a harness such as Claude Code or Codex uses when it talks to its own service. You can
keep several, and choose one per agent in the [new agent dialog](agents-new-agent), so two agents of one
harness can run side by side, for example one for your personal account and one for work. Kubiq never holds a
password or a token. The harness keeps its own login. [Account questions](faq-accounts) answers the common
questions.

Accounts live in **Settings**, then **Harnesses**. The list has one row per entry, and there are two kinds:

- The **default** entry uses your own configuration, as in a terminal. A harness has only one. It is in the
  list when the harness is installed.
- A **named** entry, such as `Codex · work`, has a sign-in and a configuration of its own. You can add as many
  as you want.

## The parts

Every row has the same buttons:

| Part | What it does |
|---|---|
| **Refresh** | Reads the harness, the sign-in and the plan again |
| **Sign in** / **Sign in again** | Runs the harness's own sign-in |
| **Sign out** | Signs the entry out, after a confirm. The entry stays in the list |
| **Hide** / **Show** | Takes the entry out of the agent dialogs, or puts it back |
| **Edit** | Opens the entry's page: its name, its sign-in, the command that starts the harness, and **Delete** |
| State | **Signed in**, **Expired**, **Not signed in**, or **Not verified** when the login may be in the system keychain |
| Plan readout | Where the provider states limits: the reading of each window, when it resets and how old it is |
| **Add harness** | Adds an entry |

**Delete** removes a named entry and its sign-in for good. The default entry has no **Delete**. Hide it instead.

## What you can do here

- Add an account: press **Add harness**, pick the harness, choose **Named** and type a name. Press **Sign in**.
  The harness's own sign-in runs in a terminal inside a dialog, the same screen it shows in a shell. A web
  address it prints appears as a button under the terminal, with a small button beside it that copies it. When
  the sign-in finishes cleanly, the entry is in the list.
- Add the default entry of a harness Kubiq did not find: pick it in **Add harness**, choose **Default** and set
  the command that starts it.
- Hide what you do not use. A hidden entry is not offered when you start an agent. An agent definition that
  already uses it keeps it.
- Pick an account when starting an agent, or save it in an [agent definition](agents-definitions). For several clients, see
  [accounts and agent definitions for several clients](guides-accounts-and-definitions).
- Check how much of a plan is left without starting anything: the readout sits under the entry and
  **Refresh** asks the provider again.

Accounts are not connectors. A connector is a signed-in identity at a code host such as GitHub or GitLab, used
for work like cloning. It is set up in [Settings](settings-connectors); the steps are in
[sign in a connector](how-to-sign-in-a-connector).

## When something goes wrong

- **Closing the dialog during sign-in.** The sign-in is abandoned and costs nothing; start again.
- **A rename or delete is refused.** A banner over the section says why. It clears when you open another
  page or dismiss it.
- **Signing out of a default entry.** Your terminal is signed out too, because it uses the same configuration.
  Some harnesses have no sign-out command, and the button is disabled for them.
- **A row says Not verified, but you are signed in.** On macOS the login may be in the keychain,
  which Kubiq does not read. The agent still works.
- **A red line says that a command or the model list failed.** The harness is installed but does not work.
  Run it in a terminal to repair it, then press **Refresh**. If another program has the same name, set the
  full path of the correct one as the entry's **Command**.
- **A readout says the harness did not answer.** The sentence is the provider's; press **Refresh** to ask again.
  A harness that states no limit shows no meter, rather than an empty one.
- **A harness is not in the list.** Kubiq did not find it. Add its default entry with **Add harness**. The ACP
  versions of Claude Code and Codex appear when **ACP connection** is on, on the page of the tool's entry.
