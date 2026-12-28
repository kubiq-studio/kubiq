---
id: feat-connectors
title: Connectors
kind: feature
status: draft
summary: Named authenticated identities at GitHub, GitLab, Gitea, Azure DevOps, Atlassian, Google Workspace, Microsoft Entra ID and Trello — cloud or self-hosted, several per provider — created by completing a flow, with the token in the OS keychain and an untrusted certificate resolved by pinning one confirmed fingerprint to the instance.
read_when: you are changing how Kubiq authenticates against an external service, where those tokens live, or how a browser-based login reaches the application
updated: 2026-12-28
verified: 2026-12-22
code_anchors: [crates/kubiq-proto/src/connectors.rs, crates/kubiq-proto/src/messages.rs, crates/kubiq-proto/src/settings.rs, crates/kubiq-host/src/connectors/mod.rs, crates/kubiq-host/src/connectors/flow.rs, crates/kubiq-host/src/connectors/tls.rs, crates/kubiq-host/src/connectors/providers.rs, crates/kubiq-host/src/connectors/store.rs, crates/kubiq-host/src/connectors/refresh.rs, crates/kubiq/src/state/connect.rs, crates/kubiq/src/app/connect.rs, crates/kubiq/src/ui/connect.rs, crates/kubiq/tests/providers.rs, crates/kubiq-host/src/connectors/app.rs, crates/kubiq-host/src/connectors/az.rs, crates/kubiq-host/src/connectors/own.rs, crates/kubiq/src/ext/connector.rs, crates/kubiq-host/src/repos/lend.rs, crates/kubiq-proto/src/ids.rs, crates/kubiq-host/src/settings.rs, crates/kubiq/src/ui/settings.rs, crates/kubiq/src/state/settings.rs, crates/kubiq/src/app/settings.rs]
depends_on: [tech-transport, tech-agent-manager, feat-workbench]
review_cycle: quarterly
---

# Connectors

## Purpose

A **connection** is an authenticated identity at an external service. It is what lets Kubiq hold a
GitHub token, a GitLab identity on a company's own install, an Azure DevOps scope or a Google
Workspace grant — the missing piece every capability that reaches a service is blocked on.

It is deliberately only that piece. A connection is an identity, not a binding: it does not name a
project, a repository or a board, and nothing here fetches one. Cloning a project is the consumer
that reads one — it takes a connection id, lists that identity's repositories and clones the chosen
one — and it belongs to [`workbench.md`](./workbench.md) rather than to this document. GitHub,
GitLab and Gitea answer it; the other providers have no repository listing behind them. The second
consumer is a project provider, which reads and writes work items and pull requests. It belongs to
[`workbench-tasks.md`](./workbench-tasks.md).
The deliverable is a valid token and
the identity it belongs to.

The shape is the account family's, one layer out. An account is one authentication a *harness* runs
as; a connection is one authentication a *service* runs as. Both are many named identities, both
come into being by completing a flow rather than by an `Add` message, and both are described on the
wire by a record that carries no material.

## Behaviour

**The Connectors settings section is experimental.** It is in the nav only while Settings ›
Experimental › *Enable experimental settings* is on (`Tier::Experimental`, off by default). Off
hides the section only: existing connections stay on the host, and a consumer that picks one
(the clone modal, a project provider) still lists them.

**The *Connections* tab lists one row for each connection.** A row shows the name, the provider, the
address and the way in. It shows who is signed in and what the last check could reach. It has one
verb: **Check again**, or **Reconnect** when the sign-in is refused. It also renames the connection and
disconnects it, and a disconnect asks first.

**Add connection is a page with two steps.**

1. A card for each provider, with what Kubiq uses it for.
2. One form with only what this provider and this way in need.

**Connect** is always enabled. A press marks each row that needs an answer, and a refusal stays beside
its row. A way in that cannot work is disabled, with the reason under it. The name has a suggestion. A
form with typed text asks before the user leaves it. A picked provider alone does not ask.

**The last step says what the account can reach**, one line for each kind of thing. It can also start a
project provider on the new connection, in the project on screen. **Reconnect** opens the same form
with the values of the connection and an empty credential.

**Microsoft Entra ID is an identity that data connections redeem**. One sign-in gives a
token for any Azure resource the user consented to, such as storage, Databricks or Cosmos DB. The connection
stores a refresh token and nothing for one resource. A consumer asks for a token with a resource
(`https://storage.azure.com`, `https://cosmos.azure.com`, or the Databricks application id) and the host redeems the refresh
token for `<resource>/.default`. The instance field of an Entra connection is the **tenant**
(`InstanceNeed::Tenant`): empty means `organizations`, and a GUID, a domain or `common` are also
valid. A URL is refused, because it would put a second host into the endpoint. A tenant needs no
client id. Entra offers three flows: `Oauth` (browser), `Device` and `Cli`. There is no `Token` flow,
because a pasted Entra token lasts one hour and serves one resource.

**`Cli` signs in through the Azure CLI** (`D281`). The connection stores no token. Each redeem runs
`az account get-access-token`, and the CLI keeps the credential. A signed-out CLI reads as not
signed in. A resource that needs consent returns the consent URL to the caller, and the interface
opens it. The authority host is fixed to `login.microsoftonline.com`.

**A `Cli` connection can own its sign-in** (`Connection::own_cli`, `D308`). The CLI then keeps the
credential in a folder of that connection, `<config root>/connectors/azure-cli/<connection id>`, and
each run gets the folder in `AZURE_CONFIG_DIR`. Two such connections hold two identities at once,
and the user's own `az` sign-in is not touched. An edition makes these connections and opens their
sign-in in a terminal. The base makes none, but it lists, renames, checks and deletes them, and
every consumer of an Entra connection redeems them with no change of its own. Deleting the
connection deletes the folder. **Reconnect** refuses such a connection, because that flow would sign
it in as the user's own `az`. `Cli` with no folder of its own stays the user's own sign-in.

**`az` runs there as in the user's terminal.** The host asks the user's login, interactive shell for
its environment. It looks for `az` on that `PATH`, then where any program is looked for, and runs it
with those variables. A proxy, a certificate bundle and the `AZURE_*` options of a shell file
therefore apply in a window that a desktop launcher started. `AZURE_CONFIG_DIR` is the exception: it
is always the connection's own folder.

**An Azure DevOps connection can sign in through an Entra connection** (`AuthKind::Entra`, `D290`).
The flow is offered for Azure DevOps Services only. A server on premises keeps the token flow. The
user picks an existing Entra connection, or "New Entra connection…" turns the page to the Entra
provider. No browser opens. The host redeems a token for the Azure DevOps resource
(`499b84ac-1321-427f-aa17-267ca6975798`, `AZURE_DEVOPS_RESOURCE`) through that connection, and the
Azure DevOps profile service names the account. The record names the Entra connection in `via` and
Kubiq stores no token for it. Every use asks the Entra connection again, so a task sync, a
repository listing and a clone work unchanged. The connection's status is the Entra connection's
status. The legacy browser flow and the token flow stay on offer beside it.

**The form calls this way in "Microsoft connection or Azure CLI"**, because a `Cli` connection is an
Entra connection too. Each picker of an Entra connection adds "Azure CLI" to the name of such a one.

**A form that needs an Entra connection offers the flows that make one.** The Azure DevOps form shows
an edition's Entra flows in **Sign in with**. After that sign-in, `connect_with` opens the Azure DevOps
form again, with the new connection picked and the address kept. The storage and database connection
forms have a button for each such flow, which opens it in Settings › Connectors. They do not come
back by themselves. The base has no such flow, so it draws no button.

**An Azure DevOps connection needs the URL of the organization**, such as
`https://dev.azure.com/contoso`, or of a server collection. Azure DevOps has no address that serves
every organization, so each of its three flows fails with `BadInstance` when the instance is no URL.
The host asks `<instance>/_apis/connectionData` who the token belongs to. It sends a pasted token as
basic auth with an empty user, because Azure DevOps answers 401 to such a token as a bearer. It sends
a token of the browser flow or of the Entra flow as a bearer. A connection without an organization,
from an earlier version, still signs in through the profile service, and reaches no work item.

**The browser flow of Azure DevOps is on offer and blocked.** Microsoft registers no new application for
it. `ProviderId::blocked` answers the reason, and the interface shows it.

**The contract says what each provider asks for.** `ProviderId::uses` names what Kubiq does with the
connection. `address` gives the label and the example of the address field, and Google Workspace and
Trello have none. `asks_where` is true for GitHub and GitLab, which exist in the cloud and on a
server. `ways_in` lists the flows for an address. `token_words` says what a token needs, and
`token_page` gives the page that makes one. The interface holds no text of its own for one provider.

**`CheckReach` tries what a connection can reach.** A check of the status says only that a token has
not expired. `CheckReach` makes one read for each kind of thing that Kubiq uses, such as issues or
pull requests, and gives one line for each. A provider with no project provider behind it answers
the sign-in line only.

**A token goes to its own host only** (`D305`). A clone gives the token of a connection to a URL with
the same scheme, host and port as the connection's instance, or with the cloud host of its provider.
A clone from a connection at another host is refused with a message. A pasted https URL is cloned
with no connection, and an ssh URL uses the user's own keys. A clone that uses a token follows no
redirect, and no request of a connector or a project provider follows one. The error then says to
check the server URL.

**Deleting an Entra connection leaves its Azure DevOps connections in place, signed out.** The
Disconnect question counts the Azure DevOps connections that sign in through it. Such a connection
then reads `Missing`, its row says that its Entra connection was deleted, and every token request
answers none.

**Several connections per provider is the ordinary case.** Nothing in the record is unique per
provider: two GitHub connections differ only by id, and every consumer takes a connection id rather
than a provider name. One is the degenerate case, not the design.

**Eight providers, and the picker offers all of them.** GitHub, GitLab, Gitea, Azure DevOps, Atlassian,
Google Workspace, Microsoft Entra ID and Trello are what the connections screen offers, and a user cannot add to them. Forgejo
connects as `gitea` against its own instance, because it is a fork with the same API surface and the
same base path.

**A space can use a connection that the user selects for it.** The host adds the credential and sends the
request only to the API of the connection ([spaces](./workbench-spaces.md)). A connection with the sign-in of
a command line tool is refused. The API of GitLab in the cloud is `https://gitlab.com/api/v4`, as
for a self-hosted instance, which gets `/api/v4` appended.

**A Trello identity is a key and a token.** `ProviderId::all()` answers what the picker draws,
`ProviderId::every()` answers what a table keyed by provider must cover, and the two lists hold the
same rows. Two things about Trello are unlike every other row (`D183`): the flow is `Token` only, because Trello's token comes off an
authorize page the user copies from rather than a callback; and the secret is a **pair**, an API key
and a token, stored joined by a colon in the same single secret slot every other connection uses and
split by the Trello client at read time. The `Authorization` header it renders is
`OAuth oauth_consumer_key="…", oauth_token="…"` rather than a bearer.

**Self-hosted is what the provider table is shaped around.** Three consequences the interface draws:

- **An instance is a base URL, not a host name.** An on-premises install can live under a path — a
  GitLab behind `example.com/gitlab`, an Azure DevOps Server collection at
  `server/tfs/DefaultCollection` — so what the user typed is stored and the API base is appended to
  it. Nothing reconstructs a URL from a host name.
- **A browser flow against a self-hosted instance authenticates as a registration**, because an
  OAuth application on that install is registered *on that install*, by whoever administers it.
  There is no built-in id to fall back to.
- **Azure DevOps Server is never offered a browser flow at all.** Entra ID covers Azure DevOps
  *Services*; the on-premises product authenticates with a token. The interface reads which flows
  are offered from the provider table rather than special-casing a provider.

**An application registration is named, and several may exist for one install.** A registration is
what Kubiq authenticates *as*: a name, a provider, the base URL it is registered at, the client id
the provider issued, and optionally a client secret. It is keyed by its own id and by nothing else,
because a company registers one application per team and a provider-and-instance pair no longer
names a single one. The name and the URL are the user's to change; the id is what a connection and a
stored client secret reference, so both survive a rename and a move to another install.

**The callback URL is shown rather than described.** A registration is only usable if the provider
was told which address to return to, and that address is not something a user can guess. The
registration surface prints it, exactly as the host binds it, with a control that copies it.

**A stored client secret stays until the user clears it.** The page says that one is stored and never
shows it. An empty secret field keeps it, so a rename changes the name only. **Clear secret** asks, and
then deletes the secret. A typed secret replaces the stored one on **Save**.

**Check asks the provider about the application**, with the values in the form, saved or not. It gives one
line for each browser flow of the provider. For **Browser login** the host sends a code that does not
exist: a provider that refuses the code accepts the client. For **Device code** it starts a flow and
abandons it. Microsoft Entra ID gets the **Device code** line only. The stored secret is used only while the
provider, the URL and the client id are the stored ones. A changed field hides the last answer.

**The connect flow picks an application rather than asking twice where an install lives.** A
registration already knows its own instance, so choosing one sets the instance and the client id
together and neither can disagree with the other. A **Default** entry is offered only where the host
says this build ships a registered application for that provider — never guessed at, because a
browser sent to an authorization URL with no client id fails at the provider rather than in Kubiq.
Typing a base URL by hand stays on offer beside the registrations, since a pasted token needs no
application at all and a self-hosted install must stay reachable without one registered.

**Deleting a registration leaves the connections made under it alone.** Each connection holds the
client id it was made with, so it keeps working; what goes is the registration, its client secret,
and the possibility of connecting under it again. A token that needs the client secret for its
refresh works until it expires. That is so for a **Browser login** through a GitHub App, whose token
lasts 8 hours.

**A personal access token is a first-class flow, not a fallback.** It is the only one that needs no
registered application, no client id, no callback and no round trip beyond one validation call — and
for the self-hosted half of the table it is the only flow that works without an administrator.

**Four flows, all of them in the host.** A pasted token, validated by one "who am I" call under the
instance. The device flow (**Device code**), where the interface shows a code to type and the host polls. A PKCE
authorization code returned to a loopback listener (**Browser login**), where the interface opens the browser. And a probe — an existing connection checked
against the network — which is a flow for the same reason the others are: a handshake must never
happen on the thread that carries keystrokes. The interface starts one, watches it, answers the
questions it asks and cancels it. It never sees a token or a client secret. It sees an
authorization code only when the user pastes a redirect URL, and then only in a `Secret`.

**GitHub offers both browser flows** (`D324`). **Browser login** needs a registration with a client
secret, because GitHub exchanges a code only with one (`ProviderId::needs_secret`). The form refuses the
press without one. **Device code** needs no secret. The GitHub application must have *Device Flow* enabled.

**A GitHub application is a GitHub App or an OAuth App, and they reach private repositories in
different ways.** The check of a connection tells them apart by the first letters of the token.

| Application | Token | Private repositories |
|---|---|---|
| GitHub App | `ghu_` | Only where the App is installed, with the permissions of the App. Scopes have no effect. Kubiq needs *Contents*, *Issues* and *Pull requests* |
| OAuth App | `gho_` | With the `repo` scope. An organization can hide its repositories until an owner approves the application |

For a GitHub App, the check lists the accounts where the App is installed. An App that is not installed, a
suspended installation and a missing permission are each a row that failed. A row can have a link to the page
at GitHub where a person gives the right, and the interface draws it as **Open GitHub**. The link always is on
the server of the connection. The clone dialog and the repository setting of a project provider show the same
row under the list, when a check found one since Kubiq started.

**GitHub answers 404 for a private repository that a sign-in cannot read.** The test of a project provider
says so, and links to the installation or to the approval.

**A browser flow can finish by a pasted redirect.** The browser returns to the loopback port of the
machine it runs on. When the host runs on another machine, nothing listens there, and the browser
shows an error page. The user copies that page's URL and pastes it, and the flow reads it exactly
as it reads a callback: the `state` is checked first, and then the code is exchanged. The loopback
listener stays bound while the flow waits, so on one machine either path finishes the flow
(`G490`). The connect page's `Waiting for the browser` step draws the link and a `Paste the redirect
URL` field with `Submit`, which sends `SubmitConnectRedirect`. The field is cleared at once, because
the URL carries the code.

**An untrusted certificate stops a flow rather than failing it.** The platform trust store is tried
first, so a certificate the machine trusts needs no setting and no prompt. One that does not
validate hands the interface the certificate's details and waits. Confirming it pins that exact
certificate to the instance's origin and resumes where the flow stopped; cancelling leaves nothing.

**Trust is pinned per instance, to one certificate**, because the certificate is a property of the
server and the user's answer is about the server. Two identities on a company's GitLab are two
connections and one machine, and asking twice teaches the user to click through. The consequence is
stated rather than hidden: a pin outlives the connection that created it, is listed rather than
collected, and is dropped by its own explicit action.

**Nothing here calls a provider on a schedule.** Status is what the stored token says about its own
expiry, so the list costs no network call and a VPN that is down does not make a connection look
broken. `Valid` means "not expired", not "will work".

**A token is refreshed when it is used.** A clone, a repository listing or a task-source call that
needs a token that expires within 60 seconds, and has a refresh token, refreshes it first. The new
token replaces the stored one. Two calls that need the same token at the same time cause one
refresh. A refresh that fails gives the old token to the call, and the connection reads `Expired`
until the user reconnects it. A refresh that the provider refuses with `invalid_grant`, or GitHub
with `bad_refresh_token`, drops the
refresh token, so the row reads `Expired` and no later call asks the provider again. A refreshed
token that the keychain does not take is kept in memory, because the provider may have replaced
the refresh token, and the next call stores it. Deleting a connection takes its record away first. Then
a thread of its own waits for a refresh in flight and deletes the token, so the refresh cannot store the
token again. When the record cannot be taken away, the token stays.

**Reconnect renews a connection and keeps its id.** `BeginConnect` names the connection in
`replaces`. Everything that uses the connection goes on with the new credential. The old credential
stays until the provider accepts the new one, so a failed flow changes nothing. The host refuses a
flow for another provider or another server. An Azure DevOps connection with no organization URL
accepts one. A project provider forgets the refusals that it learned with the old credential.

**The same store keeps the sign-in of a remote MCP server** (`D248`). The grant is filed in its own
namespace, it is refreshed the same way, and the MCP sign-in family of the transport contract
reaches it. No connection row shows it.

## Contract

The connector family in [`../tech/transport-contract.md`](../tech/transport-contract.md), which owns
the variants, their payloads and their direction. Three of them carry material, in a `Secret` whose
`Debug` redacts itself — see [D65](../tech/decisions.md).

The records — `connections`, `oauth_apps` and `trusted_certs` — ride the host settings blob, which
is persisted, versioned and round-tripped. The host owns those three fields: the interface
mirrors the whole record and writes the whole of it back, so its older copy must not be allowed to
carry away a connection a flow has just made. A registration therefore reaches the file only through
`SaveOauthApp` and `DeleteOauthApp`, the way a client secret reaches the keychain only through
`SetAppSecret` and `ClearAppSecret`, and every one of the four is answered with the settings blob
itself or with `ConnectorError`.

The callback URL is `kubiq_proto::connectors::OAUTH_REDIRECT`, and the port under it
`OAUTH_REDIRECT_PORT`. They are constants on the contract rather than a payload because both halves
need the same string for different reasons — the host binds it, the interface displays it — and a
second spelling of it would be a string that drifts from the one actually listened on.

## Implementation

`crates/kubiq-proto/src/connectors.rs` holds what both halves need: the provider enum, which flows
work where, and the records. Endpoints, embedded client ids and poll intervals are the host's alone,
in `crates/kubiq-host/src/connectors/providers.rs`.

`crates/kubiq-host/src/connectors/` is the engine. One thread per flow, and one bounded channel per
flow doing all three jobs a flow needs — asking the interface a question and blocking for the
answer, sleeping a poll interval while staying interruptible, and reporting whether anyone is still
listening. Cancelling is dropping the sender, which is why a window closing needs no code of its
own. `flow.rs` runs a request through one helper that turns a certificate refusal into a
confirmation and retries exactly once; `tls.rs` is the verifier behind it, which validates normally
first and only then consults the pin. `wait_for_callback` also reads the channel on every tick,
so an `Answer::Redirect` from `SubmitConnectRedirect` ends the wait with the same query a callback
gives.

The token lives in the harness library's `SecretStore` under `connector:<provider>`, as one
`token.json` — JSON rather than a bare string, which is what lets `credential_validity` read its
expiry unmodified. A registration's client secret lives in the same store under `connector-app`,
named by the registration's id, which is what lets two registrations on one install hold two
different secrets. The engine is chosen rather than inherited: the secure store explicitly, never
the library's plaintext default.

`connectors/store.rs` holds one namespace this family does not use. An assist provider's API key is
filed under `ai-provider`, keyed by the provider record's id — one store rather than a second one
beside it, because whether the platform has a usable keychain at all is one fact and
`Store::usable` answers it once for both families. What that key is for belongs to the assist
family; see `D86` and
[`../tech/transport-contract.md`](../tech/transport-contract.md). The secrets that a space keeps are under
`space`, one item for each, keyed by the hashes of the source of the code and of the name.

`connectors/refresh.rs` is the refresh on use. `access_token` is what a clone, a listing and a
task source call. It holds the store's `Flights` gate for the connection while it reads the token
again and refreshes it, so a second caller waits and reads the result. The refresh posts to the
provider's token endpoint as the application `connectors/app.rs` resolves, with the instance's pin.
It reads `expires_in` as a number or as a string. `Connectors::delete` holds the same gate
(`refresh::gate`) while it deletes the token, and the token a store refused waits in
`Store::unsaved`.
The MCP grants hold the same gate, keyed by resource, and `connectors/store.rs` files them under
`mcp:grant` (`grant_key`). The MCP side of that is in `crates/kubiq-host/src/mcp/auth.rs`.
A runbook's secret values are filed under `runbook` (`runbook_key`), one item per document, a JSON
object of name to value. What they are for is in
[`workbench-runbooks.md`](./workbench-runbooks.md).

`providers.rs` holds the Entra row and `tenant()`, which checks the tenant text and puts it between
the host and the path of every browser endpoint (`web_url`). `flow.rs` adds the fifth flow, `cli`,
and checks a `Cli` connection with a fresh CLI token. `refresh.rs` holds `token_for(settings,
store, connection, resource)`, the one call a data connection uses. For Entra it redeems the
refresh token for the resource, or asks `az_token` for a `Cli` connection, and caches the answer in
memory until 60 seconds before it expires (`SKEW_SECS`). For any other provider it ignores the
resource and returns `access_token`. It runs under the connection's refresh gate. `TokenError` says
`NotSignedIn`, `NeedsConsent { url }` or `Failed`. `access_token` answers an `AuthKind::Entra`
connection through `via_token`, which calls `token_for` on the Entra connection that `via` names.
`connectors::status` and `connectors::via` read the same link for the status of such a connection.
`flow.rs` adds the sixth flow, `entra`, which stores no token and checks the Azure DevOps profile
(`app.vssps.visualstudio.com/_apis/profile/profiles/me`). A probe of such a connection runs the
same check. The consumers are the object-store service (`crates/kubiq-host/src/data/cred.rs`, and the `Store*`
family of the transport contract) and the Databricks and
Cosmos DB drivers in [`workbench-db.md`](./workbench-db.md).

`connectors/az.rs` finds the Azure CLI for a connection that owns its sign-in. `discover` starts
`$SHELL -l -i`, reads its environment (`shells::ask_user_env`, ten seconds at most) and keeps it for
the process. It asks again only while `az` is not found, so a CLI installed later needs no restart.
It blocks, so a caller is a worker thread. `az_token` and an edition's terminals use the `Az` it
returns. Off unix there is no such shell, and Kubiq's own environment is used.
`connectors/own.rs` is what an edition's handler gets in `ext::Ctx::connections`. `OwnSignIns` adds a
connection that owns its sign-in, notes who signed in, gives its folder (mode 0700) and a token, and
drops the cached tokens after a new sign-in. It reaches no other connection.

`connectors/app.rs` decides which application a flow authenticates as, over four sources in order of
how specific they are: the connection's own client id, the registration the connection or the flow
names, a registration matching the provider and origin, and the id compiled into the build.
`ClientIdSource` says which answered and carries the registration where one did, so the client
secret and the client id are never resolved by two different rules. A connection whose own id is the id of
the registration it names answers as that registration, so the secret goes with it.

`crates/kubiq/src/ext/connector.rs` is the section's container (`D308`), empty in the base. An
edition's `ConnectorSpec` adds a flow to one provider's **Sign in with** on the connect page, which
asks for the address and the name. The button then calls the edition's `start` and sends no
`BeginConnect`. The page stays up with what was typed until the edition calls
`AppState::close_connect`, so a refusal costs no typing. The edition draws the rows of the
connections it `owns`, a notice over the list and over the page, and a page in place of the section
while it has one to show.

`crates/kubiq/src/ui/settings.rs` draws the section with three tabs: *Connections*, *Certificates*
and *App registrations*. `connection_row` draws one connection. `ui/connect.rs` draws the connect
page, `state/connect.rs` holds the rules of its form, and `app/connect.rs` sends the flow. The
certificate question replaces the page until the user answers it. It states what failed, shows the
facts to check, and names the instance that the answer applies to.

`flow::check_app` is **Check**, on a thread that `Connectors::check_app` starts. The interface matches the
answer by its `check` id, and keeps a hash of the values that it was about (`AppCheck`).

`flow.rs`'s `needs_organization` is the refusal of an Azure DevOps flow with no URL, and
`flow::reach` is the sign-in line of `CheckReach`. The coordinator asks the project providers first
(`tasksrc::projects::Projects::reach`), and asks `Connectors::reach` when no provider signs in with
that kind of connection. Each answers on a thread of its own. `tasksrc/github/mod.rs`'s `private_rows` and
`unread_repo` make the rows about private repositories. `ui/connect.rs`'s `with_reach_link` draws the link of a
row, and `short_list_line` draws the row under a list of repositories. `providers::own_server` is the
instance only when it is the user's own server, so a cloud organization URL does not move the
sign-in endpoints.

`mod.rs`'s `renews` says whether a flow can renew a connection, before the flow starts and again
before it writes. `flow.rs`'s `capture` writes the new token and record under the connection's refresh
gate. It tells the listener of `Connectors::on_renewed`, which is `Projects::renewed`.

`crates/kubiq-host/src/repos/lend.rs` holds the rule for a clone. `is_own_host` compares the two
addresses, and refuses an address with a control character, a backslash or two `@`. `Lent` gives the
token to `git2` once, and checks the URL again in the callback.

## Failure

- **The provider refuses a flow.** The form shows the sentence of the provider, such as "Device Flow must
  be explicitly enabled for this App". `ConnectError::Denied` is only the user's own refusal. The host
  logs each failed flow as a warning (`flow.rs`, `fail()`), and the start and the end of each flow. The
  records are under **Connectors** in the log console, and none holds a secret.
- **Browser will not open.** The stage carries the URL and the interface offers it as a link. The
  flow keeps waiting.
- **The host runs on another machine.** The callback reaches no listener. The user pastes the
  redirect URL with `SubmitConnectRedirect`, and the flow finishes from it.
- **Port 47821 busy.** The flow fails by name before the browser opens. Nothing partial, and no
  fallback port — another port is a redirect URI no provider will accept.
- **The user leaves the connect page, or closes the window.** The flow is dropped. No record, no token; one that
  arrives after the cancel is discarded rather than stored, because a connection nobody asked for is
  worse than a flow to repeat.
- **No secure credential store.** The flow fails before any browser opens. The application never
  writes a bearer token to a plaintext file.
- **A registration is saved with no name or no client id.** The host refuses it with
  `ConnectorError` and writes nothing; the form stays up with what was typed.
- **A client secret is typed for a registration that does not exist yet.** The id is the host's to
  mint, so the interface holds the secret until the written record comes back and files it against
  the registration matching the name and client id it just sent. One that matches nothing is
  dropped, since the save it belonged to was refused.
- **The instance URL is wrong, or is not the product it claims.** The one validation call fails
  before anything is stored, so a Gitea URL typed into a GitLab connection fails here rather than at
  first use.
- **An Azure DevOps connection is made with no organization URL.** The flow fails before it asks for
  anything, with a line that asks for the URL.
- **A repository of a connection is at another host than the connection.** The clone is refused, and
  the token is not sent.
- **A connection is renewed for another provider or server, or it is deleted.** The flow fails with
  `NotRenewed`, and the held connection does not change.
- **A connection is deleted while its new token is stored.** The delete wins. The new token is deleted
  too, and the flow fails with `NotRenewed`.
- **An untrusted certificate.** The flow stops and waits. Cancelling leaves nothing; trusting pins
  that certificate to the instance and resumes.
- **A pinned certificate is replaced.** Validation fails again and the dialog is raised again with
  the new certificate's details — a renewal and an interception look identical to the machine, so
  the user is asked, and the old pin is replaced only by an answer. One confirmation unblocks every
  connection to that instance.
- **A handshake fails for something other than a certificate** — a reset, a protocol mismatch, no
  route: the flow fails with nothing to confirm and nothing to pin.
- **The instance is unreachable afterwards.** Nothing changes: status is read from the stored
  token's own expiry.
- **The keychain refuses at use time.** The connection reads as having nothing stored, and the row
  offers to reconnect.
- **A refresh is refused, or the provider does not answer.** The call uses the old token. A token
  that expired fails at the provider, and the row reads `Expired`. A refusal of the refresh token
  also drops the refresh token, so the row reads `Expired` at once.
- **The Azure CLI is missing, for a connection that owns its sign-in.** The redeem fails with a line
  that says where `az` was looked for. It never falls back to the user's own sign-in.
- **The login shell does not answer in ten seconds.** Kubiq's own environment is used, and the next
  request asks the shell again.
- **The Entra connection of an Azure DevOps connection is deleted or signed out.** The Azure DevOps
  connection has no token. A deleted one reads `Missing` with a line that says so. A signed-out one
  reads the Entra connection's own status. Creating one through a signed-out Entra connection fails
  with a line that says to test or reconnect it first.

## Related docs

- [`../tech/transport-contract.md`](../tech/transport-contract.md) — the connector family, and the
  account family it is modelled on
- [`../tech/agent-manager.md`](../tech/agent-manager.md) — the boundary the token storage leans on
- [`workbench.md`](./workbench.md) — the settings dialog this section sits in

## Next steps

- Give Atlassian and Google Workspace something a connection to them is worth holding for. No
  consumer reads one.
- List the repositories of an Azure DevOps connection in the clone dialog.
