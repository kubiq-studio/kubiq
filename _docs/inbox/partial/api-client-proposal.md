---
id: inbox-api-client
title: Proposal — an API client for a project's REST APIs, with environments, captures, OpenAPI and agent access
kind: proposal
status: proposal
summary: An API lens in the Explore workbench, in the manner of Bruno, Insomnia and Postman. A project has a list of API sources, as it has knowledge-base sources, and each one is a request collection, an OpenAPI definition or both. Collections are OpenCollection YAML files, so a Bruno collection opens in place. A request holds many named examples, a click on a response value makes a capture that fills a variable, and secrets are sealed on the machine and bound to the origins they may reach. The host sends every request. Agents use two MCP servers under an access level that a person sets for each environment. Importers read Postman, Insomnia, Bruno, OpenAPI, HAR, curl and .http files. A definition can be generated from a collection or by an agent from the code. An `http` runbook cell is the next phase.
read_when: you are building the API client, adding an HTTP request format or an importer, reading or generating an OpenAPI definition, deciding what an agent may call, or adding an HTTP cell to runbooks
updated: 2026-12-24
depends_on: [wip-kb, feat-workbench-db, feat-workbench-runbooks, feat-connectors, inbox-unified-explorer, inbox-qa-checks, inbox-password-manager, tech-architecture, tech-transport]
---

# Proposal — an API client

> **Implementation status, 2026-12-24: partially implemented.** Phase 1a is built. Captures, agent access, imports, OpenAPI, runbook cells and checks are not built.
> This block was checked against the code. Where the text below states another status, this block is correct.
>
> **Done**
>
> - The engine `crates/kubiq-http` reads and edits OpenCollection files, resolves variables, masks secrets and sends requests (`read.rs`, `edit.rs`, `resolve.rs`, `mask.rs`, `client.rs`).
> - The host service `crates/kubiq-host/src/api/` holds sources, sealed secrets bound to origins, protected environments, the send and the masked history (`send.rs`, `secrets.rs`, `history.rs`).
> - The `Api` and `ApiEvent` messages are in `crates/kubiq-proto/src/api.rs`.
> - The interface has the API lens, the request tab, environment forms and the settings section (`crates/kubiq/src/ui/api/`).
> - The user can save a response as an example, copy a request as curl and paste a curl command (`ApiRequest::Curl`, `kubiq_http::curl::parse`).
>
> **Missing**
>
> - Captures: there is no Use as variable action, no Captures tab and no Send Login first (`G626`).
> - Agent access: `crates/kubiq-host/src/mcp/` has no API server and no per-environment level.
> - Importers for Postman, OpenAPI, `.bru`, Insomnia, HAR and `.http`, and the exports to Postman and OpenAPI.
> - OpenAPI: no Reference facet, no sync with a diff, no response validation and no generated definition.
> - Send all for the examples of a request.
> - OAuth 2, AWS signature, digest and connection bearer authentication.
> - The `http` runbook cell and `http` checks.
> - API requests in a project that a drone serves (`G629`).
>
> **Built in a different shape**
>
> - A request tab has its own buffer and does not share one with an IDE tab (`G627`).
> - Assertions and scripts stay in the file. Kubiq shows a note and does not run them.

## 1. The short version

Kubiq gets an **API** lens. A person opens a request, chooses an environment and an example, sends it,
and clicks a value in the response to keep it as a variable. An agent does the same through MCP, inside
the limits that the person set for each environment.

Five choices carry the design:

| Choice | Reason |
|---|---|
| The file format is **OpenCollection YAML**, Bruno's default format | Requests are files in git. A Bruno collection needs no import. The format already has examples, captures, assertions and secret variables (§4) |
| A project has a list of **API sources**, in the shape of the KB sources | One project has several APIs and several definitions (§3) |
| The **host** sends every request | The interface never assumes a local machine. A request from a drone's project leaves from the drone (§8) |
| Access is **per environment, per machine**, and off by default | An agent can be free on `dev`, ask on `staging` and see nothing of `prod` (§9) |
| One HTTP engine for the client, the QA checks and the runbook cell | The [QA checks proposal](../backlog/qa-checks-proposal.md) needs the same request, environment, secret and capture model (§12) |

Most of the parts exist. The new work is the engine crate, the request tab and the importers.

| Need | What the tree has |
|---|---|
| A source list for each project | `kb.toml` and `KbSource` (`kubiq-proto/src/kb.rs`) |
| A lens, an explorer section, a tab with facets | `LensSpec`, `RootKind`, `FacetSpec` (`crates/kubiq/src/ext/`, `state/node.rs`) |
| A file that is also a runnable thing | The query file and its Query facet (`D270`) |
| Sealed secrets | `db/secrets.rs` and `data/secrets.rs` (`D201`) |
| Agent access for each connection, and a confirm before a write | `kubiq-sql-read`, `kubiq-sql-write`, the armed dialog (`D202`, `D262`) |
| Protection from a committed file that steals a credential | `D291` |
| A blocking HTTP client | `ureq` 3, in `kubiq-db` and `kubiq-store` |

**Non-goals for the first phases:** gRPC, WebSocket, server-sent events, load tests, mock servers, a
cloud workspace, and JavaScript in requests.

## 2. Words

| Word | Meaning |
|---|---|
| API source | One entry of the project's API list: a collection, a definition, or both |
| Collection | A folder of OpenCollection files: requests, folders, environments |
| Definition | An OpenAPI document |
| Request | One HTTP call, one file |
| Example | A named set of parameters, headers and body for a request, with an optional saved response |
| Environment | A named set of variables: `dev`, `staging`, `prod` |
| Capture | A rule on a request that puts a response value into a variable |
| Send | One execution of a request. "Run" stays for tests and runbooks |

## 3. API sources

The list is `apis.toml` in the project's data directory. It follows the storage mode of the project
(`D173`), so a team can commit it.

```toml
version = 1

[[source]]
id = "01K…"
name = "Orders"
collection = { kind = "folder", path = "api/orders" }
definition = { kind = "file", path = "openapi/orders.yaml" }

[[source]]
id = "01K…"
name = "Billing (vendor)"
collection = { kind = "internal" }
definition = { kind = "url", url = "https://billing.example.com/openapi.json" }
```

- **A collection** is a `folder` (in the project or elsewhere) or `internal`. An internal collection
  is under the data directory, so Kubiq writes nothing in the project's own tree without a choice (`D30`).
- **A definition** is a `file`, a `kb` document (source id and path) or a `url`. The host keeps a
  copy of a URL definition under `local/`, with its `ETag`.
- A `git` collection reuses the KB clone worker. It comes later, because a vendor's collection is
  usually a KB git source already.
- Kubiq offers sources that it finds: a folder with `opencollection.yml` or `bruno.json`, and a file
  with a top-level `openapi` or `swagger` key. It adds none without a click.

The project settings get an **APIs** section, drawn as the Knowledge base section is.

## 4. The format

**OpenCollection is an open specification from Bruno's authors.** Bruno writes it by default from
version 3.1. The older `.bru` format is deprecated, with support until January 2028. The published
types (`@opencollection/types` 0.16.1, MIT) cover the requirement with no Kubiq key in a request file:

| Requirement | OpenCollection |
|---|---|
| Several payloads and parameter sets for one call | `examples[]`, each with `request` (url, method, headers, params, body) and `response` |
| Fill a variable from a response | `runtime.actions[]` of type `set-variable`, phase `after-response`, with a selector and a target scope |
| Environments that share values | `environments/*.yml`, with `extends` |
| A secret with no value in the file | `{ secret: true, name: … }` |
| Checks on the answer | `runtime.assertions[]` |
| Our own additions | `extensions` at the collection root only |

```yaml
info: { name: Login, type: http, seq: 1 }
http:
  method: POST
  url: "{{base_url}}/login"
  body: { type: json, data: '{ "user": "{{user}}", "password": "{{password}}" }' }
runtime:
  actions:
    - type: set-variable
      phase: after-response
      selector: { method: jsonq, expression: res.body.access_token }
      variable: { name: token, scope: environment }
examples:
  - name: admin
    request: { body: { type: json, data: '{ "user": "admin", "password": "{{admin_password}}" }' } }
  - name: wrong password
    request: { body: { type: json, data: '{ "user": "admin", "password": "nope" }' } }
    response: { status: 401 }
```

Rules for the file:

- **Kubiq keeps what it does not understand.** A key it does not know, a script or a gRPC item stays
  in the file. An edit rewrites only the block it changes, so comments and order survive.
- **Kubiq says what it does not run.** A request with a script shows the row "This request has a
  script. Kubiq does not run it."
- An example that omits a field takes the field of the request. Bruno saves an example as a
  complete request, so both forms are read.
- Kubiq pins the specification version it writes. The specification is at 0.x, so a change is
  possible. That is the main risk of this choice.

**Rejected: a Kubiq format in TOML.** It gives full control. It also makes one more format that no
other tool opens, and nested JSON bodies are hard to read in TOML.

## 5. Variables, environments and secrets

### 5.1 Resolution

`{{name}}` works in the URL, parameters, headers, auth fields and bodies. The first match wins:

1. The example
2. Values captured with scope `runtime` or `request`
3. The selected environment, with its captured values first
4. The folder, then the collection
5. Built-in values: `{{$uuid}}`, `{{$timestamp}}`, `{{$isoTimestamp}}`, `{{kubiq.workspace}}`, `{{kubiq.branch}}`

- A person selects one environment **name** for the project, in the lens header. Each collection uses
  its environment of that name. A collection without one says so and offers to create it.
- A variable shows as a chip: green when it has a value, red when it has none. The tooltip gives the
  value and where it came from. A secret shows `•••`.
- A send with an unresolved variable is refused before the network. The message names the variable
  and **the request that captures it**, with the action *Send Login first*.

### 5.2 Three homes for a value

| Home | Where | For |
|---|---|---|
| Shared | The environment file | `base_url`, page sizes |
| This machine | `local/api-values.toml` | My own port, my test user |
| Secret | `local/api-secrets.toml`, sealed as `D201` seals a password, associated data `kubiq-api:v1:<project>:<source>:<environment>:<name>` | Passwords, keys |

- A secret is typed and never read back. The window gets `saved` or `not saved`.
- If the keychain is unusable, the host holds the value for the run only, as DB mode does.
- When [`SecretRef`](../backlog/password-manager-proposal.md) lands, a secret can point at 1Password or
  another provider. The field is the same.

### 5.3 A secret goes only where a person allowed it

An environment file is a project file. An agent or a pull request can change `base_url` to another
host, and the next send would give that host the password. `D291` closed the same hole for Azure
tokens. The rule here:

- **Each secret is bound to origins** (scheme, host and port), on this machine. The first send to a new
  origin asks the person: "Send `password` to `https://staging.example.com`?" The answer is kept.
- The check runs on the final request, after substitution. A captured secret is bound to the origin
  that issued it, and asks for any other.
- A redirect to another origin drops the secret headers and cookies. A body that holds a secret is
  not sent again to another origin.
- An agent can never answer this question.

### 5.4 Masking

The host masks every secret value, and its Base64 and URL-encoded forms, in the history, the log, the
bus tape and each MCP answer. The person's own window shows the response as it arrived, because the
person must be able to read it.

## 6. Capture in place

This is the login case, in three clicks:

1. Send *Login*. The response opens as a JSON tree.
2. Point at `access_token` and press **Use as variable**, or right-click any value, header or cookie.
3. A small popover opens, filled in. Press Enter.

```text
┌ Use as variable ─────────────────────────────┐
│ Name    [ token            ]                 │
│ From    res.body.access_token                │
│ Keep in (•) dev environment  ( ) this session│
│ [x] Secret   [x] On every send               │
│                          Cancel   [ Save ]   │
└──────────────────────────────────────────────┘
```

- **On every send** writes the `set-variable` action to the request file. Without it, the value is
  set once and the file does not change.
- **Secret** is on when the value looks like a credential: a JWT, a long random string, or a name such
  as `token`, `password` or `key`. It declares the variable `secret: true` in the environment, so
  the file states it and needs no Kubiq key.
- Captured values live in host memory, keyed by source and environment. They are never written to
  the environment file. They end when the host stops. A login is cheap to repeat, and a token on
  disk is a risk.
- The request's **Captures** tab lists the rules. Each has its last result: filled, or "no value at
  `access_token` in the last response".
- A capture runs only on a 2xx answer. If it finds nothing there, the host clears the old value.
- **After a 401**, the response bar offers *Send Login and retry*, if the request uses a captured
  variable. It is one press and never automatic in phase 1.

## 7. The interface

The API lens is opt-in for each project, as DB is. The explorer gets an **APIs** section
(`RootKind::Apis`). A request also shows in the IDE lens as its file. Both open the same item tab,
which has a **Request** facet and a **Content** facet (the YAML), over one buffer.

```text
APIS                  [dev ▾]  +  ⇩ │ Create order                          [Request] [Content]
▾ Orders                            │ [POST ▾] {{base_url}}/orders/{{store}}        [ Send ⌘⏎ ]
  ▾ Auth                            │ Example: (default) (two items) (empty cart) (+)
     POST Login            ● token  │ Params · Headers 2 · Body · Auth · Captures 1 · Docs
  ▾ Orders                          │ { "items": [ { "sku": "A-1", "qty": 2 } ] }
     GET  List orders               ├───────────────────────────────────────────────────────────
     POST Create order              │ 201 Created · 84 ms · 1.2 KB          Save as example  ⋯
  ▸ Environments                    │ Body · Headers · Cookies · Sent · History
  ▸ Definition  3.1    2 changes    │ ▾ {} 
▸ Billing (vendor)                  │     id: "ord_812"                  ← Use as variable
```

- **Examples are pills under the URL.** A press selects one and the fields show its values. A changed
  field shows a dot. `+` copies the current fields into a new example. **Send all** sends each
  example in order and shows one table: example, status, time, saved status.
- **Save as example** keeps the response beside the request. The host replaces secrets with
  `{{name}}` before it writes.
- **Sent** shows the request as it left, masked. This answers "what did it really send?".
- **Copy as curl** and **Paste curl** are in the menu. A curl command pasted in the URL field fills
  the whole request.
- A large body is cut for display at 5 MB, with *Save to file*. An image draws as an image.
- An environment named or marked **protected** draws its picker in the danger colour. A person's send of
  a method that changes data there asks first.

New theme tokens: one for each method (GET, POST, PUT, PATCH, DELETE), each in both palettes. The status
classes reuse the existing success, warning and danger tokens.

## 8. Architecture

| Piece | Where | Content |
|---|---|---|
| Engine | `crates/kubiq-http`, a new leaf crate | Default half, no I/O: model, OpenCollection read and write, resolution, captures, importers, exporters, the OpenAPI reader and generator. Feature `client`: the HTTP client |
| Wire | `kubiq-proto/src/api.rs` | `Api` and `ApiEvent`, one pair by project and source, as `Runbook` and `RunbookEvent` |
| Host | `kubiq-host/src/api/` | Source list, values, secrets, grants, history, one worker thread for each send |
| MCP | `kubiq-host/src/mcp/api/` | Two servers and the confirm path |
| Interface | `state/api/`, `app/api/`, `ui/api/` | The lens, the section, the request facet, the definition facet |

**A send, in order.** The window sends the source, request path, example, environment and buffer
revision. The host resolves the variables, checks the origins and the protected rule, sends, runs the
captures, masks, writes the history and answers. An unsaved buffer travels with the message, so a
person can send without a save. The window never holds a secret or a captured secret, except inside
the response that it draws.

| Direction | Messages inside the pair |
|---|---|
| UI to host | `Sources`, `SetSources`, `Tree`, `Send`, `Cancel`, `Variables`, `SetValue`, `SetSecret`, `AllowOrigin`, `SetGrant`, `PreviewImport`, `Import`, `Export`, `Definition`, `History` |
| Host to UI | `SourcesListed`, `TreeListed`, `SendStarted`, `Response`, `NeedsOrigin`, `NeedsConfirm`, `VariablesChanged`, `ImportPreview`, `DefinitionListed`, `HistoryListed`, `Failed` |

File reads, saves, renames and deletes in a project folder use the file family that exists.

**The HTTP client.** Phase 1 uses `ureq` 3 behind a small `Transport` trait. It has cookies, multipart,
proxies, client certificates, a timeout for each stage and redirect control. It has three limits:

- It speaks HTTP/1.1. `httpVersion: 2` in a file is reported as not honoured.
- It cannot stop a blocked read. *Cancel* releases the tab at once, and the thread ends at its timeout.
- Its configuration takes no custom certificate verifier. Kubiq's pinned certificate needs a
  `Connector` from its `unversioned` API, or a pinned root. Phase 1 supports a custom CA file and
  a "do not verify" switch for each environment, which is refused on a protected one.

HTTP/2 or gRPC would replace the client behind the trait with `hyper`. That adds `tokio` to the path,
so it waits for a need.

**Remote hosts and drones.** The host that serves the project sends the request. That is correct for an
API that only that machine can reach. The drone's relay answers with the same worker behind a
`CAP_API` capability, as it does for runbooks. A drone without a keychain holds secrets for the run only.

**History** is in `local/api/history/`: the last 50 sends of each request, masked, each body cut at
256 KB. A person can clear it, or turn it off for an environment.

## 9. Agents

Two servers, on the pattern of `D202`. An agent definition names them. Neither is in a default set.

| Tool | Server | Content |
|---|---|---|
| `list_apis`, `list_requests`, `describe_request` | read | Sources, requests, examples, variables by name. A secret has `set: true`, never a value |
| `list_environments` | read | Name, access level, protected mark, shared values |
| `send_request` | read and write | A saved request, with an example or overrides, and an environment |
| `send_all_examples` | read and write | One table of results |
| `read_response` | read | A page of a kept response, or a selector into it |
| `find_operation`, `describe_operation` | read | One operation of a definition, with its schemas. This spares an agent a 2 MB file |
| `save_request`, `save_example`, `set_capture` | write | Edits by id, revision-checked, as the runbook tools do |
| `import_definition`, `propose_definition` | write | §11 |

The read server sends GET, HEAD and OPTIONS only, whatever the level of the environment. The write
server also answers the read tools. Answers are TOON. A body is cut with a count, and `read_response` pages the rest.

### 9.1 Permission for each environment

A person sets a level for each environment of each source. It is in `local/api-agents.toml`, on this
machine, never committed.

| Level | GET, HEAD, OPTIONS | Other methods |
|---|---|---|
| **None** (default) | Refused. The environment is not listed | Refused |
| **Read** | Sent | Refused |
| **Ask** | Sent | A confirm dialog shows the final request, masked. *Apply* sends it (`D262`) |
| **Full** | Sent | Sent |

- **A protected environment cannot be Full.** The highest level is Ask, and there a GET asks too.
- **The level is for the origins the person saw.** The grant keeps the origins of the environment. If
  an edit changes `base_url`, or a request names another origin, the agent's send is refused until a
  person confirms. Otherwise an agent could edit the file and reach any host.
- **An agent never widens its own access.** No tool sets a level, a secret, an allowed origin or the
  protected mark. The protected mark is machine-local for this reason.
- A method is a hint, not a proof. A `GET /reset` changes data. A person can mark a request *Changes
  data*, or mark a `POST /search` *Only reads*. The second mark widens access, so it is
  machine-local and is bound to the hash of the request.
- A confined agent gains the network reach of the host through these tools. The settings page says so
  beside the level.
- An agent's sends show in the history with its name. The captures of an agent's login fill the same
  variables, so an agent can log in and call without seeing the token.

## 10. Import and export

Import opens a preview: a tree with a check on each item, and a report. Nothing is written before
*Import*. The input is a file, a folder, a URL or the clipboard, and Kubiq detects the format.

| Format | Phase | Notes |
|---|---|---|
| OpenCollection, Bruno 3.1 and later | 1 | Opened in place, no import |
| curl command | 1 | Paste |
| Postman Collection 2.0 and 2.1, and environments | 1 | The most common export. Saved responses become examples |
| OpenAPI 3.0 and 3.1 | 1 | One request for each operation, one folder for each tag, examples from `example` and `examples` |
| Bruno `.bru` | 2 | Converted to OpenCollection |
| Insomnia v5 YAML and v4 JSON | 2 | |
| HAR | 2 | With a filter, because a browser records everything |
| `.http` and `.rest` files | 2 | JetBrains and the VS Code REST Client |
| Swagger 2.0, OpenAPI 3.2 | 2 | |
| Postman v3 YAML | Later | Postman publishes no public schema that we found |

Three rules for every importer:

- **A secret does not land in a file.** A literal password, bearer token or API key in an auth field or
  a secret-typed variable becomes a secret variable. The value goes to the sealed store, and the
  report lists each one.
- **A script is translated or reported, never run.** The common login script,
  `pm.environment.set("token", pm.response.json().token)`, becomes a capture. A simple status test
  becomes an assertion. Any other script stays in the request's docs, and the report counts it.
- **The report is honest.** It lists what was converted, changed and dropped.

Export writes curl, Postman 2.1 and OpenAPI. OpenCollection needs no export. Exports hold variable
names, never secret values.

## 11. OpenAPI

### 11.1 Read

An OpenAPI file or a definition node gets a **Reference** facet beside its Content facet:

- The operations by tag, with a filter. Each shows its parameters, body and response schemas, and
  examples.
- **Try it** opens the operation as a request. The request is in memory until a save.
- `$ref` works inside the document and to files in the same folder tree. A remote `$ref` is fetched
  only from the definition's own origin.
- A broken document still opens. Problems are listed, and the valid operations draw.

The reader is Kubiq's own, over `serde_json::Value`, into one small model. The `openapiv3` crate reads
3.0 only and `oas3` targets 3.1. `roas` reads 2.0 to 3.2, but it has few users. A strict
typed parser also rejects a file with one wrong field, and real files have them. The `jsonschema`
crate checks bodies.

### 11.2 Keep a collection in step

When a source has both halves, Kubiq matches requests to operations by `operationId`, then by method and
path. A changed definition shows "2 changes" on its row. The diff lists added, changed and removed
operations, and a person accepts each one. An update never touches a person's examples, captures or
docs. A removed operation marks its request and does not delete it.

A response can be checked against its schema: *Matches the definition*, or a list of differences.

### 11.3 Several definitions, and new ones

A project holds as many definitions as it has sources. **New definition** offers three ways:

| Way | How | Good for |
|---|---|---|
| From a collection | Deterministic, in the engine. Paths and parameters come from requests, schemas from examples and saved responses. The output is OpenAPI 3.1 | An API with no definition, described by use |
| From the code | An agent reads the routes and files a draft with `propose_definition`. It starts from a dialog that names the service folder, as project discovery starts its agent | A service whose framework exports nothing |
| From a running service | The definition is its URL, for example `/openapi.json` | FastAPI, Spring, .NET |

An agent's draft is validated, then shown as a diff. A person accepts it before Kubiq writes the file.
One agent run makes one definition for one service. A monorepo with four services gets four sources,
and *Discover APIs* lists the candidates first.

A schema inferred from examples is a guess. The generator marks a field required only when every
sample has it. It writes `x-kubiq-inferred: true` on each such schema.

## 12. Next phase — runbooks and checks

### 12.1 The `http` cell

A runbook cell runs a process today. A new cell language, `http`, runs a send through the same service.
Two forms:

````markdown
```http {#login request="Orders/Auth/Login" example=admin env={{env}} capture="TOKEN=token"}
```

```http {#health needs=login env={{env}} expect="^200"}
GET {{base_url}}/health
Authorization: Bearer {{token}}
```
````

| Runbook rule | For an `http` cell |
|---|---|
| The command hash covers what runs | The hash covers the resolved request with secrets by name. A change to the request file makes the cell stale |
| The gate | The runbook's gate decides, and the environment's level limits it. The stricter rule wins for an agent |
| `gate: readonly-auto` | GET and HEAD count as `readonly`, never on a protected environment |
| Evidence | The status line, then the response, masked, as the excerpt. The full log keeps the masked exchange |
| Exit | 0 for a status below 400, or by the assertions if the request has some. `expect=` tests the output, status line first |
| Values for later cells | `capture=` writes to `$RUNBOOK_ENV`, so a shell cell reads `$TOKEN`. A secret stays masked, so it needs a secret channel beside that plain file |

The request form points at a source by name, so a runbook and the API lens share one request. The
inline form is for a one-off call. Drawing reuses the response view. The runbook keeps its own
environment choice, because a deploy to `prod` must not follow the picker of another panel.

This needs one base change: the runbook service gives a cell to an executor by language. The shell path
becomes the first executor.

### 12.2 QA checks

The [QA checks proposal](../backlog/qa-checks-proposal.md) defines its own request, environment and capture
syntax for its `http` kind. Two formats for one request is a cost with no gain. This proposal answers its
open questions 5, 6 and 8 for HTTP:

- An `http` check **names a request and an example** of an API source, and adds assertions.
- The engine, the secrets and the environment levels are the ones here.
- The test worker runs the check and owns the results, the history and the JUnit export.

`sql` and `script` checks do not change.

## 13. Phases

Each phase is useful alone. The size is relative.

| Phase | Content | Size |
|---|---|---|
| **1a. Send** | `kubiq-http`, OpenCollection, sources, the lens, the request tab, examples, environments, sealed secrets with origins, history, curl | L |
| **1b. Capture** | Use as variable, the Captures tab, *Send Login first* | S |
| **1c. Agents** | The two MCP servers, levels, the confirm dialog | M |
| **1d. First imports** | Postman 2.x, OpenAPI 3.0 and 3.1, the preview and the report | M |
| **2a. OpenAPI** | The Reference facet, sync with diff, response validation, definition from a collection | M |
| **2b. Generate** | *Discover APIs* and definitions from code by an agent | M |
| **2c. More imports** | `.bru`, Insomnia, HAR, `.http`, Swagger 2.0, OpenAPI 3.2, the exports | M |
| **2d. Auth** | OAuth 2 flows in the host, AWS signature, digest, a Kubiq connection as a bearer (with the `D291` host list) | M |
| **3. Runbooks** | The `http` cell, `capture=`, the executor seam | M |
| **4. Checks** | Assertions in the interface, `http` checks on API requests | M |
| Later | Drones, GraphQL schema help, HTTP/2, gRPC, WebSocket, git collections | — |

Phase 1 supports no auth, basic, bearer and API key. A capture covers a login that returns a token.
1a to 1d are the first release. 1b is the smallest and is the one that makes the tool pleasant, so it
goes directly after 1a.

### Tests

- The engine is pure, so round trips are tests on files: read and write an OpenCollection sample with
  no difference, and import each format from a small invented fixture.
- The client runs against a loopback server: redirects, a cross-origin redirect with a secret, a slow
  body, a large body, a bad certificate.
- The levels are one table test: level, method, protected, origin known or not.
- A test puts a secret in a URL, a header and a body, reflects it in the response, and searches the
  history, the log and the MCP answer for it.

## 14. Decisions this adds

- A request is an OpenCollection file. **Cost:** Kubiq follows a 0.x specification that others own.
- A captured value lives in host memory only. **Cost:** a login again after each restart.
- A secret is bound to origins on this machine. **Cost:** one question for each new origin.
- Agent access is per environment and per machine, and off by default. **Cost:** each teammate sets it.
- Request scripts do not run. **Cost:** a Postman collection with real logic in scripts imports in part.
- One HTTP engine serves the client, checks and runbooks. **Cost:** the checks proposal changes.

## 15. Decisions by the owner

The owner accepted these on 2026-12-22. Phase 1a is built
([API mode](../../features/workbench-api.md)). The other phases are not started.

1. **Format:** OpenCollection YAML is the native request format.
2. **Edition:** all of it is in the base. Runbooks and checks are in the base and need the engine.
3. **Protected environments:** a person's send asks first, for methods that change data.
4. **Scripts:** Kubiq does not run them. A script engine in the host is a security decision of its own,
   so it waits for a count of what imports lose.
5. **Name:** the lens is **API**.

## 16. What is not verified

- The selector syntax `jsonq` and the assertion operators. The published types name them but do not
  define them. Read the specification and Bruno's own code before phase 1b.
- The layout of an environment file, and which version Bruno writes, against a real Bruno export.
- The Insomnia v5 and Postman v3 schemas. The table in §10 rests on search results, not on files.
- The certificate path with `ureq`'s `unversioned` connectors, which have no stability promise.

Sources: [OpenCollection in Bruno](https://docs.usebruno.com/opencollection-yaml/overview),
[Bruno's change of default](https://blog.usebruno.com/making-yaml-the-default-in-bruno-v3.1),
[`@opencollection/types`](https://www.npmjs.com/package/@opencollection/types),
[Postman collection schemas](https://learning.postman.com/docs/use/use-collections/collections-schemas),
[Insomnia import and export](https://developer.konghq.com/insomnia/import-export/),
[`oas3`](https://docs.rs/crate/oas3/0.22.0), [`ureq`](https://github.com/algesten/ureq).

## Related docs

- [Knowledge base](../../wip/kb.md) — the source list this copies
- [DB mode](../../features/workbench-db.md) — sealed secrets, agent access and the confirm path
- [Runbooks](../../features/workbench-runbooks.md) — the cells, the gate and the evidence of phase 3
- [QA checks proposal](../backlog/qa-checks-proposal.md) — the `http` check that reuses this engine
- [Unified explorer proposal](./unified-explorer-proposal.md) — lenses, nodes and facets
- [Password manager proposal](../backlog/password-manager-proposal.md) — `SecretRef`
- [Decisions](../../tech/decisions.md) — `D30`, `D173`, `D201`, `D202`, `D262`, `D270`, `D291`
