# The message contract

`crates/kubiq-proto/src/messages.rs` — one tagged enum, 1595 lines, serialisable by construction.
`#[serde(tag = "type", content = "payload")]`: the variant name travels in `type`, the body in
`payload`, and a body-less variant omits `payload` entirely.

```json
{ "type": "SpawnWorkspace",
  "payload": { "session_id": "…", "project_id": "…", "rel_path": null,
               "agent_type": "claude", "args": [] } }
```

Two properties follow from that one choice, and both are load-bearing: the set is **serialisable
by construction**, so moving the bus onto a socket needs no new types; and a message is
**inspectable**, so a log of the bus is a complete account of what happened.

**One enum, not separate request and event types.** One wire format, one dispatch, one place to
look. The direction column is documentation, not a type-level distinction — buying that
distinction would cost the single serialisable channel that makes the process split cheap.

`_docs/tech/transport-contract.md` **owns every variant, payload field and direction**. This file
organises them; it does not replace that table, and a change goes there.

## Picking a family

The test, in the order it is applied:

| It names | Family |
|---|---|
| A pane | pane |
| A project **and a path inside it** | file |
| A project **and a piece of work inside it** (task, step, agent) | work |
| A project **and a search inside it** | search |
| A project alone | project |
| An **agent**, carrying something that agent said | conversation |
| An **absolute path on the host's own filesystem**, no project yet | host browse |
| A **connection** at an external service, or a flow authenticating one | connector |
| A **project and a remote work item or pull request** | project provider |
| A **remote repository** — listing or cloning one | repository |
| A **subject Kubiq wants a sentence for**, carrying no prompt | assist |
| A project **and a database connection**, or a session against one | database |
| An **account** a harness runs as | account |
| A **saved setup** for a conversation | profile |
| Nothing in Kubiq at all, asking about the machine | command-line |
| Otherwise | session |

## The families

Banners in `messages.rs` split most families into a `UI → host` block and a `host → UI` block.
They appear in the file in this order: pane, session, account, profile, connector, repository,
project, command-line, host browse, file, git, work, conversation, search, assist.

### 1. Pane — the hot path

`TerminalOutput`, `TerminalInput`, `TerminalResize`, `Focus`, `PaneExited`, `PaneError`.

Every variant carries a `PaneId`. `bytes` is a byte sequence and never a string — a partial
multi-byte sequence must survive the trip. Output is **chunked, not lined**: a `TerminalOutput` is
whatever one read returned, and the UI reassembles nothing. A resize is incomplete until the
kernel signals the harness. `PaneError` is per-pane so the interface can put the message where the
user is looking; `Status` and `Error` (session family) are unaddressed, about the application.

**Why `Focus` is a message at all**, when focus looks like pure UI state: the host decides what to
do with output for an unfocused pane, and a detached host with two attached UIs needs to know
which one is typing.

### 2. Session — the control path

`ListSessions`/`SessionList`, `CreateSession`/`SessionCreated`, `AttachToSession`/`SessionAttached`,
`DetachFromSession`, `SpawnWorkspace`/`WorkspaceSpawned`, `CloseWorkspace`, `StopPane`,
`ListAgentTypes`/`AgentTypes`, `ListShells`/`ShellList`, `ListTools`/`ToolsListed`, `ListStats`/`Stats`, `HostInfo`, `Status`, `Error`.

- **`SpawnWorkspace` names a project, not a folder.** `project_id` is not optional: a pane's
  working directory is the project's folder and the interface never holds the path. A spawn into a
  missing or unreadable folder is refused with `ProjectError` **before a pseudo-terminal exists**.
- **`CloseWorkspace` names a pane** because a pane id *is* a workspace id, and the pane is what the
  user closed. It is the only variant that removes a pane. `StopPane` ends the process and keeps the
  pane: the host stops everything the pane started, as a close does, and the reaper's `PaneExited` follows.
- **`ToolsListed` rows carry `origin`**: `Defined`, or `Discovered { runner }` for a target read from
  a project's runner file. Discovered rows are never stored; their `ToolId` is `ToolId::derived`
  from `runner:target`. The host answers `ListTools` from a cache and resends unasked when a scan
  changes it (`D197`).
- **`HostInfo` is unsolicited**, sent once to each client as it attaches — the only way the status
  bar can say the run is not writing to the usual place. The interface reads no disk.
- **`ListShells` / `ListAgentTypes` are asked repeatedly** and answered from a fresh probe: which
  programs are on the machine can change while a window is open. Both feed
  `SpawnWorkspace.agent_type`; whether the harness library knows that name is what decides between
  a composed agent and a plain program.
- **`ListStats` is the one thing the interface polls** (every two seconds, only while the Control
  screen is up). Everything else is pushed because something happened; memory and uptime change
  when nothing happens, so there is no event behind them.

### 3. Project — the catalogue

`ListProjects`/`ProjectList`, `AddProject`/`ProjectAdded`, `ForgetProject`/`ProjectForgotten`,
`UpdateProject`, `LocateProject`, `OpenedProject`, `RefreshProject` (→ `ProjectChanged`),
`ProjectError`, `GetPreferences`/`Preferences`, `SetPreferences`, `GetSettings`/`Settings`,
`SetSettings`/`SettingsError`. `ServeProject` (→ `ProjectList` to every client, or `ProjectError`)
is a drone's one catalogue write — serve this far folder under the window's own id; a local host
refuses it, and the window addresses it with `Bus::send_to`, never `send`.

- **The only broadcast family.** `ProjectAdded`, `ProjectChanged`, `ProjectForgotten` reach every
  attached window, so every picker agrees by construction. `ProjectList`, `Preferences` and
  `Settings` go only to the asker.
- **A project id is stable** across rename, recolour and a move on disk. The path is a uniqueness
  key, never the identity.
- **No message browses a filesystem to find a project** — a folder is chosen in the platform's own
  dialog and arrives as a `path` (`D32`). Once a project exists, browsing inside it is the file
  family's and every path is relative.
- **Settings are not preferences.** View state (theme, dock, open tabs) is
  `GetPreferences`/`SetPreferences` with a `Scope`, opaque and debounced. How the application
  behaves is `GetSettings`/`SetSettings` with a `SettingsLayer` — `Ui` is opaque, `Host` is a
  `HostSettings` the host parses, and a schema this build does not understand is a `SettingsError`
  rather than a discarded default.
- **Four `HostSettings` fields are the host's to write**, not the interface's: `connections`,
  `oauth_apps`, `trusted_certs`, `ai_providers`. A `SetSettings` carrying a stale copy of them is
  discarded, because a background flow can finish while a dialog holds an old copy (`D86`).
  `remote_hosts` is the interface's and rides `SetSettings` whole, because nothing but a person on
  that settings page writes it.
- **`workarea` on every `ProjectSnapshot`** is the one path the interface acts on directly rather
  than over the bus: the host reserves and creates it, never reads inside it, and the interface
  uses the string it was handed rather than composing one from `config_root` — which is what makes
  a host on another machine a change of value rather than a change of code.

### 4. Host browse — finding a root

`BrowseHostDir` → `HostDirListing` or `HostDirError`.

The smallest family, and the one that exists so a picker can find a project root **on a host whose
disk the interface has never seen**. `path` is absolute and resolved against nothing; absent asks
the host for a sensible starting place, because a remote's home directory is a fact only that host
can state. `parent` is `None` only at the filesystem root. Capped at 2,000 entries with a
`truncated` flag. Hidden entries are **marked, not omitted**. `readable` is a hint for greying a
row out, never a promise. A deliberate departure from `D32`'s plan; `D82` records why.

### 5. File — a project and a path

`ProjectTree`, `ReadProjectFile`, `WriteProjectFile`, `DiffProjectFile`, `EditProjectPath`, their
five echoing replies, `ProjectFileError`, and `ProjectFilesChanged`.

- **Every variant names a project *and* a `rel_path`**, because an answer arrives after the click
  that asked for it and the window may have changed project since.
- **The interface holds project-relative paths only** — forward-slashed, no leading slash, no
  `..`, empty for the root. A path escaping the root after symlinks are resolved is refused. This
  is the seam a remote host slots into: a project id and a relative path do not say which machine
  answered.
- **A listing is one directory.** `depth` is clamped and the reply is always a flat list of
  one-level listings, so a depth change never changes a type.
- **A save names the version it read.** `expected` mismatched is a `Conflict` with the file
  untouched. A truncated read has no `version`, so it mechanically cannot be saved.
- **`EditProjectPath` is one message with a `PathOp`** — `Create`, `Move`, `Copy`, `Trash`,
  `Delete` — and the reply echoes the op, because what the interface does next depends on which
  gesture finished. `Trash` and `Delete` are two ops because they are two promises.
- **`ImportIntoProject` is the one message here with absolute paths** — files from outside every
  root, dropped or pasted, copied into the folder `into` under free `copy_name` names — and is sent
  only for a local host. `ProjectPathsImported` answers it whole: `imported[]` and
  `failed[(source, reason)]`.
- **`ProjectFilesChanged` is the one unasked message here**, naming paths and never contents.

### 6. Git — a project's repository

`ProjectGit`, `RefreshProjectGit`, `ProjectGitLog`, `ProjectGitRefs`, `WriteProjectGit`; `GitOverview`,
`GitWorkingTree`, `GitLogPage`, `GitRefs`, `GitError`.

Nothing broadcast — a project is open in exactly one window. No absolute path crosses. `overview`
absent is an ordinary answer (not a repository), not a failure. A reply carries a **generation**,
bumped when a full refresh starts, so an older one is discarded. The log is **cursor-paged, not
offset-paged**: an offset would re-walk from `HEAD` and be wrong the moment the tree moved. `lane`
and `merges` are computed host-side so two windows cannot lay out one history differently.

### 7. Work — tasks, sessions, agents

`ListWork`, `CreateTask`, `UpdateTask`, `MoveTask`, `AssignTask`, `DeleteTask`, `AddStep`,
`RenameStep`, `RemoveStep`, `MoveStep`, `ToggleStep`, `AddComment`, `AssignAgent`, `SendToAgent`; `WorkList`,
`TaskCreated`, `TaskChanged`, `TaskDeleted`, `AgentChanged`, `WorkError`.

Every variant names a project, because the store is per project. Nothing broadcast, nothing
unsolicited. **A mutation echoes the whole record, not a diff**, which makes the projection
idempotent. **A step is addressed by `StepId`, never by its place in a list.** `WorkList` is one
message rather than three so the board never draws a card naming a session it has not heard of.
`AgentChanged` **boxes its payload** — the only work variant that does.

### 8. Conversation — a live agent

`StartConversation`, `PromptAgent`, `CancelTurn`, `AnswerPermission`, `SetAgentConfig`,
`EndConversation`, `UnloadConversation`, `AbortConversation`, `ResumeConversation`,
`AskConversationSetup`, `UpdateConversationSetup`;
`ConversationStarted`,
`ConversationUpdate`, `ConversationEnded`, `ConversationUnloaded`, `ConversationError`,
`ConversationSetup`.

The one family whose vocabulary was borrowed rather than invented — the Agent Client Protocol's
(`D53`), with `_docs/references/acp-protocol.md` as the reference.

- **`agent_id` is the multiplexing key**, the role `sessionId` plays in ACP: one bus hosts many
  conversations and every variant names its own. **Minted by the window**, so a surface attaches
  with no round trip and `ConversationStarted` can answer before any harness exists.
- **Deltas, not records.** An absent field in a `ToolCallPatch` means unchanged; `content` and
  `locations` replace rather than append.
- **`seq` is per agent, monotonic, from 1.** A window that sees a gap says so and applies the
  update anyway — half a transcript is worth more than none.
- **The host is the only writer.** The composer appends nothing; the user's line appears as a
  `ConvUpdate::UserChunk` echoed back, which is what the harness actually received.
- **`UnloadConversation` kills the harness and keeps the conversation**; only `EndConversation`
  discards what was said. A resumed conversation picks the sequence up rather than restarting it.
- **`AbortConversation` is that unload without the asking** — the process is killed and then
  reaped, for a harness that does not act on the ask. Same reply (`ConversationUnloaded`), so an
  interface handles the two identically.
- **`ConversationUpdate` boxes its payload**, the second variant in the set to do so.

`kubiq-agents`'s `reference/wire.md` covers every `ConvUpdate` variant in detail.

### 9. Search — one live search per project

`SearchProject`, `CancelSearch`; `SearchMatches`, `SearchProgress`, `SearchFinished`,
`SearchError`. The UI mints the `SearchId` before the first request hits the wire. A new
`SearchProject` for a project already searching supersedes it. Batches flush on 64 files or 512
hits, no timer; `SearchProgress` every 100 files. Ceilings: `HITS_PER_FILE` 100,
`FILES_WITH_HITS` 1 000, `TOTAL_HITS` 10 000.

**Nav — code navigation, beside search** (`D257`). `FindDefinition`, `FindReferences`,
`ProjectSymbols`, `CancelNav`; `DefinitionsFound`, `ReferencesBatch`, `ReferencesFinished`,
`SymbolsListed`. Every variant carries the asking file panel's `pane_id` and an interface-minted
`NavId`; the requests and `CancelNav` carry `project_id` too, which is what routes them. The host
honours a `CancelNav` only from the window that asked. No supersede, except that a window's new
`ProjectSymbols` cancels its own unanswered one. No error variant: an unservable request answers
empty. `DefinitionsFound` and `SymbolsListed` carry `partial` when a ceiling left files unread.
`NavHit.line_text` is at most 240 bytes, a window of a longer line, and `NavHit.mark` is the name's
range inside it; `col` stays the column in the file's line. `ReferencesFinished.truncated` is set
only when an occurrence was dropped. Records in `crates/kubiq-proto/src/nav.rs`. Answered by
`crates/kubiq-host/src/nav/` on two threads; a drone answers empty.

### 10. Account — the identities a harness runs as

`ListAccounts`/`Accounts`, `BeginHarnessLogin { agent_type, account }` (an account's sign-in,
`D194`), `HarnessLoginStarted`, `HarnessHomeSignedIn { agent_type, account }`,
`HarnessLoginFailed { agent_type, account, error }`, `HarnessLoginLink`,
`CheckHarnessLogin` → `HarnessLoginStatus`, `DeleteHarnessLogin`,
`RenameAccount`, `DeleteAccount`, `AccountError`.

**References only, never material.** No credential and no path crosses — `AccountInfo` carries
`id` and `logged_in`, which harnesses have a home under that account and nothing about the home
itself. *The log sink listens to the same bus, so a secret here would be a secret in a log the user
might paste into an issue.* A sign-in runs in a real pane that belongs to no project, straight into
the account's own config home; nothing is captured, and **the outcome is the exit code** — a clean
one answers `HarnessHomeSignedIn` and is followed by `Accounts`. **A clean sign-in is also how an
account is made**, so there is no `AddAccount`. `CheckHarnessLogin` is the one message whose answer
comes from reading the login in place, and it is blind to a macOS keychain login (`G382`).

### 11. Profile — saved setups

`ListProfiles`/`Profiles`, `SaveProfile`. Three messages, sharing `AccountError` because profiles
are stored beside accounts. **There is no delete** — a stale profile costs a row in a list, not a
credential on disk. A profile named on `StartConversation` **seeds the picker, it does not bypass
it**: the host copies its model and mode into the pending conversation's picks, because a flag
outranks a profile inside the library's `resolve`.

### 12. Command-line — the `kubiq` shortcut

`CliShortcut { action }` → `CliShortcutState`. **The request carries no directory**: which
directory belongs on `PATH` is a fact about the machine, and the host is the half allowed to look,
so every path travels host → UI. One answer serves `Query`, `Install` and `Remove`.

`ShellIntegration { action }` → `ShellIntegrationState { supported, installed, stale, command?,
error? }` is the same shape for *Open in Kubiq* in Explorer's context menu — no key and no
executable in the request, `supported: false` off Windows, the answer read back from the registry.

### 13. Connector — identities at external services

`ListConnections`/`Connections`, `BeginConnect`/`ConnectPending`/`ConnectCaptured`/`ConnectFailed`,
`CancelConnect`, `SubmitConnectSecret`, `RenameConnection`, `DeleteConnection`,
`CheckConnection`/`ConnectionStatus`, `CheckReach`/`ConnectionReach` (one read for each kind of thing
Kubiq uses, on a thread), `ConfirmCertificate`/`TrustCertificate`,
`ForgetCertificate`, `SaveOauthApp`, `DeleteOauthApp`, `SetAppSecret`, `ClearAppSecret`,
`ConnectorError`.

**Two variants carry material** — `SubmitConnectSecret` and `SetAppSecret` — and the rule is the
*type*, not the list: material crosses only in a `Secret` (`D65`). **Creating a connection is
completing a flow**; an abandoned one leaves nothing. `BeginConnect.replaces` renews a connection and
keeps its id, and `ConnectError::NotRenewed` refuses another provider or server. **A pin is answered, never assumed**:
`TrustCertificate` must carry the same `sha256` the host offered. `OAUTH_REDIRECT` and
`OAUTH_REDIRECT_PORT` are constants on the contract because the host binds the port and the
interface shows the URL — a second spelling would drift.

### 14. Repository — listing and cloning

`ListRepos`/`Repos`, `ListRepoBranches`/`RepoBranches`, `CloneRepo`/`ClonePending`/`CloneFailed`,
`CancelClone`, `RepoError`. **There is deliberately no clone-success message**: a finished clone
registers the project, so the already-broadcast `ProjectAdded` is the success signal. A clone
reports a **stage, not a percentage**. A cancel and a failure are the same outcome on disk — the
partial destination is removed, so nothing half-cloned is registered.

### 15. Assist — a sentence for a subject

`GetAssist`/`Assist`, `Suggest`/`SuggestChunk`/`Suggestion`/`SuggestError`, `CancelSuggest`,
`GetAiProviders`/`AiProviders`, `AddAiProvider`, `UpdateAiProvider`, `ForgetAiProvider`,
`ListAiModels`/`AiModels`, `AiProviderError`.

**No variant carries prompt text** (`D83`). A `SuggestSubject` carries ids only; every prompt
string and truncation budget lives in `crates/kubiq-host/src/assist/subject.rs`. *A family that
accepted prompt text would be a generic model console whatever it was called.* **Availability is
asked, never inferred** — `GetAssist` is the only way the interface learns whether a suggestion
can be produced. A suggestion **streams**, and an interface may ignore that it does: every chunk
concatenated is the final message's text (`D87`). **`Suggest` is the one variant whose project is
inside its payload's payload** — `Message::project_id()` has a dedicated arm reaching through the
subject.

### 16. Database — connections, structure, tables and SQL

`DbConnections`/`DbConnectionsListed`, `SaveDbConnection`, `DeleteDbConnection`,
`TestDbConnection`/`DbTested`, `DbPassword`, `DbDisconnect`/`DbConnectionState`,
`DbTree`/`DbTreeListing`, `DbTableProps`/`DbTablePropsResult`, `DbRoles`/`DbRolesResult`, `DbTablespaces`/`DbTablespacesResult`, `DbSettings`/`DbSettingsResult`, `DbActivity`/`DbActivityResult`, `DbSignalBackend`/`DbBackendSignaled`, `DbMaintenance`/`DbJobStarted`/`DbJobOutput`/`DbJobFinished`, `DbJobCancel`, `DbAdminApply`/`DbAdminApplied`, `DbTablePage`/`DbTablePageResult`, `DbQuery`/`DbQueryResult`,
`DbApplyEdits`/`DbEditsApplied`, `DbCancel`, `DbCloseSession`, `CreateDbFile`/`DbFileCreated`/
`DbFileError`. **Every variant names a project and none names a pane**, as the knowledge-base
family. The model is `kubiq-db`'s, re-exported by `kubiq-proto/src/db.rs`. **A table page and a
batch of edits travel as structure, never as rendered SQL**; only `DbQuery` carries text. **No
variant towards the interface carries a decrypted password** (`SecretEdit`, `PasswordState`), and
one towards the host carries it in a `Secret`. `DbQuery` answers once per statement; `DbCancel`
answers nothing and the running reply ends `Cancelled`.

### 17. Browser — the internal browser tab and `kubiq-browser`

`BrowserHistoryGet`, `BrowserHistoryAdd`, `BrowserHistoryClear`, `BrowserHistory` (the address
field's history, one row per URL, 1000 at most) and `BrowserCommand`/`BrowserReply` (an agent's
tool call carried out by a window). A command of a space also has `space: SpaceReach` (name, tabs, sites),
and its answers `needs_site` and `needs_tab` mean that nothing happened (`D323`). **Every variant names a project and none names a pane.** The
records are `kubiq-proto/src/browser.rs`'s; the id is `BrowserReqId`, minted host-side. **A command
goes to exactly one window, chosen by the host** (the calling agent's, else one with the project
open, else the call fails) and is answered once within 30 seconds — the opposite of the archify
broadcast. `BrowserReply` echoes `project_id` so a multi-host window routes it back to the asker.

### 18. Tests, Discovery and Exec — the test runner, project discovery and the execution model

`Tests(TestsRequest)` and `TestsEvent` (`crates/kubiq-proto/src/tests.rs`, records re-exported from
`kubiq-test`), `Discovery(DiscoveryRequest)` and `DiscoveryEvent` (`discovery.rs`), and the
`Exec(ExecMessage)` family (`exec.rs`). Each carries a project id, except `Exec`, which is per
machine. Answered by `crates/kubiq-host/src/tests/`, `discovery/` and `exec/`. The rows are in
`_docs/tech/transport-contract.md`. A run an agent starts through `kubiq-tests` reaches every window.

### Spaces — the small applications of a window

`Spaces(SpacesRequest)` and `SpacesEvent(SpacesEvent)` (`crates/kubiq-proto/src/spaces.rs`). They carry
the message set of the engine whole (`kubiq-spaces/src/proto.rs`), and each window has an engine of its
own. No project id routes them. Answered by `crates/kubiq-host/src/spaces/`. For an agent, the host asks the
window of a space with `Show`, `Stop` and `Picture`. The window answers `Picture` with a ticket.
`SpacesEvent::Agent` comes before the `ConversationStarted` of an agent that a space starts. `Look` also has
the `session` of the window and its `open` roots. A dialog of Kubiq for a space (`D318`, `D321`, `D322`) is
`Event::Pick` and `PickOver` out, and `Request::Picked` (`chosen`, `remember`, `setup`) and `Unpick` in.
`PickWhat` names the kind, also `Database`, `Store`, `Tab`, `Site`, `Setup` and `Confirm`.
An NSH view (`D341`) is `Event::Nsh` (its compiled modules) and `NshTold` out, and `Request::Nsh` in.

### Project providers — remote items, pull requests and reviews

`Providers { project_id, request }` and `ProvidersEvent { project_id, event }`
(`crates/kubiq-proto/src/providers.rs`), one boxed enum each way, as the tests family. An `ask`
(`TaskSrcQueryId`, minted by the interface) goes back to the asker. `Config`, `Draft` and
`ItemChanged` report a change to every window. **A right is computed by the host** and rides each
`ItemView` and `Pull`. A write with `Right::Ask` needs `confirmed`, and a vote or a merge needs the
`head` that the user saw (`D304`). A verb carries no `confirmed`, and the dialog's answer holds only
for the owner that the user saw. `Facts::people_read` false with no people is an unknown owner, which
asks. `Config` goes out for a refusal only when the refusal changes. The older task-source family stays for the copies in step. Answered
by `crates/kubiq-host/src/tasksrc/projects/`.

### 19. Canvas — a live page beside a conversation

`Canvas(agent_id, canvas_id, CanvasRequest)` and `CanvasEvent` (`crates/kubiq-proto/src/canvas.rs`), answered by
`crates/kubiq-host/src/canvas/`. Only the window that drives the conversation can ask. It gets the document only between
`Watch` and `Leave`. The card arrives in the stream, as `ConvUpdate::Canvas`. What the page says is untrusted data (`D295`).

### 20. API — a project's HTTP requests

`Api(ApiRequest)` and `ApiEvent` (`crates/kubiq-proto/src/api.rs`, the model re-exported from
`kubiq-http`). Rooted as Runbook is: a workspace's id reads that workspace's files, and the sources,
values and secrets are the project's. A send ends with exactly one `Done`. `NeedsOrigin` and
`NeedsConfirm` are failures that the window answers by sending the same `SendSpec` again. Answered
by `crates/kubiq-host/src/api/`, never by a drone. The rows are in `_docs/tech/transport-contract.md`.

## The records

Thirty-five records travel inside payloads; the transport contract lists every field. The
distinctions worth remembering:

- **The record is what the store holds; the snapshot is what crosses the bus.** `ProjectRecord` is
  written down; `ProjectSnapshot` flattens it and adds `health`, `open_panes`, `workarea` and
  `ephemeral` — facts only the half owning the filesystem can state, and which must never be
  written down and believed at the next boot.
- **`WorkspaceInfo` carries no handle** to a process, a writer or a pseudo-terminal. A record that
  crosses the bus must survive serialisation.
- **`Scope`'s and `SettingsLayer::Ui`'s `value` is opaque** — a string the host writes down and
  hands back and never parses, on the discipline that keeps terminal bytes uninterpreted.
- **`PermissionKind` and `ConfigCategory` are display hints.** They decide how a control *reads*
  and never what an `option_id` means.

## The ids — `crates/kubiq-proto/src/ids.rs`

Fifteen kinds, each a `#[serde(transparent)]` newtype over a `Ulid`, all minted by the
`ulid_id!` macro so none grows its own surface: `generate()`, `created_at()`, `as_ulid()`,
`Display` (the bare 26 characters), a named `Debug`, `FromStr`. **There is no `new()` and no
`Default`** — an id that was not minted is a nil id that looks real.

| Id | Minted by | Note |
|---|---|---|
| `PaneId` | host | One pane, and the byte stream it is |
| `SessionId` | interface | Kubiq's session: panes plus a folder |
| `WorkspaceId` | host | Also `work::AgentId`, an alias — one thing until a workspace outlives its pane |
| `TaskId`, `StepId`, `CommentId` | host | Written down, so they survive a restart |
| `ProjectId` | host | Stable across rename, recolour and a move on disk |
| `SearchId`, `NavId`, `ConnectId`, `CloneId`, `RepoQueryId`, `SuggestId` | interface | Stale-answer discipline: a reply naming an id nobody holds is discarded |
| `DbSessionId`, `DbQueryId`, `DbProbeId` | interface | One per table or SQL tab, per run (also what Stop cancels by), per Test — same discipline |
| `BrowserReqId` | host | One per `kubiq-browser` call; the first reply naming it wins |
| `DbConnId` | host | Minted on the first save; stable across a rename |
| `ConnectionId`, `OauthAppId`, `AiProviderId` | host | Exist only once something is written — an abandoned flow leaves no id |

**Why newtypes**: a pane id and a session id are both 128 bits, and nothing but care would stop
one being passed where the other belongs — the compiler does it here instead.

**Why ULID, not UUID**: it sorts by creation time, prints as 26 case-insensitive characters with
no hyphens (a readable directory name), and carries its own timestamp. All of them come from **one
process-wide monotonic generator** (`static IDS: Mutex<ulid::Generator>`) — two ids minted by a
bare `Ulid::new()` in the same millisecond sort arbitrarily, and sorting by creation time is most
of why a ULID is worth having. Contention is nil: every call site is on a control path, never on
the byte stream.

`OauthAppId::derived(seed)` is the one exception to minting — FNV-1a over provider+origin, spelled
out rather than taken from `std::hash` whose output is not promised stable between compiler
releases, because the host re-reads the settings file on every question and a minted fill would
answer a different id each time.

`gpui::WindowId` is the framework's and is not one of these. Neither is `bus::ClientId` nor
`app::hosts::HostId` — those never serialise.

## The log sink — `crates/kubiq-proto/src/log.rs`

One process-wide ring the whole application writes to and every console reads. **Collection goes
through `tracing` and nothing else**: no registration, no sink to thread through a signature, so a
crate that has never heard of Kubiq is collected on the same terms as Kubiq's own modules.

`install()` puts two layers behind one `EnvFilter`: the ring, and a plain writer on standard error
so a terminal run reports without a console — which is a headless `--serve` run's only report. A
second call is a no-op by design.

- **`CAPACITY` is 5 000**, and the count of what fell off the front is kept and reported: *a
  console that silently loses its beginning is a console that lies.*
- **`DEFAULT_FILTER`** when `RUST_LOG` says nothing:
  `kubiq=debug,kubiq_app=debug,kubiq_host=debug,kubiq_proto=debug,kubiq_db=debug,agent_manager=debug,gpui_terminal=debug,warn`.
- **`Subsystem` is derived from the emitting module's target, not declared.** `Subsystem::ALL` has
  **nine**: `Ui`, `Coordinator`, `Pty`, `Harness`, `Mcp`, `Search`, `Db`, `Web`, `External`. The mapping is
  `Subsystem::of` — more specific prefixes first, because `kubiq_host::pty` is also `kubiq_host`,
  and the bare `kubiq` arm is last because every crate here starts with it. `kubiq_proto::bus` maps
  to `Coordinator`. Nothing falls through: an unrecognised target is `External`.
- **`LogLevel` is ordered** (`Trace` < `Debug` < `Info` < `Warn` < `Error`), so the console's
  filter is a **floor** rather than a set. `Filter { subsystem: Option<Subsystem>, min_level }`.
- **Records travel one way** — a producer writes and never reads, the console reads and writes
  nothing a producer can see, and nothing in a record is a pane's state, a path or a descriptor.
  That is what makes a sink shared by both halves something other than a way around the bus
  (`D24`). Its cost: diagnostics die with the process, and a detached coordinator does not carry
  them across for free.

Adding a subsystem is an arm in `Subsystem::of`, an entry in `ALL`, a `label()`, and a row in
`_docs/features/logs.md`.
