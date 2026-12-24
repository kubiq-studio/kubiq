---
id: inbox-data-connectors
title: Proposal — data connectors, the engine and auth layers behind storage and database explorers
kind: proposal
status: proposal
summary: One architecture for every external data source Kubiq browses — object stores and file servers (S3, SFTP) and databases of any data model (relational, document). Engines stay leaf crates with no Kubiq dependency — `kubiq-db` grows a document model and a driver registry, and a new `kubiq-store` holds the object-store model and its drivers. A driver declares itself with a `DriverSpec` (id, data model, capabilities, form fields, auth kinds), so the contract, the host and the interface carry a driver id and a parameter map instead of a closed enum. Credentials never reach a driver from a store — the host resolves a `CredentialRef` — a sealed secret, an SSH profile, or a Kubiq connection plus a resource — into a short-lived `Credential` value. A new `Entra` connector provider gives one Microsoft sign-in that the host redeems for a token per Azure resource. The host registers drivers through a `data_drivers` registry in `Contributions`, so an edition adds a driver with no new message and no interface code. The interface half is `inbox-data-explorers`.
read_when: you are adding a storage or database driver, changing `kubiq-db` or `kubiq-store`, changing how a data connection gets its credential, adding a connector provider for Azure, or deciding where a data source's code goes
updated: 2026-12-24
depends_on: [feat-workbench-db, feat-connectors, feat-drone, tech-transport, tech-architecture, inbox-editions]
---

# Proposal — data connectors

> **Implementation status, 2026-12-24: partially implemented.** Storage drivers, document databases and Entra are built. The generic driver model for database engines is not.
> This block was checked against the code. Where the text below states another status, this block is correct.
>
> **Done**
>
> - `crates/kubiq-store` holds the object-store model, `DriverSpec` and the S3, Azure Blob and SFTP drivers (`spec.rs`, `driver/`).
> - The host registers storage drivers through `Contributions::data_drivers` (`crates/kubiq-host/src/data/registry.rs`, `Registry`).
> - `crates/kubiq-host/src/data/cred.rs` resolves a `CredentialRef` into a `Credential`, including ambient, SSH and connection credentials.
> - MongoDB, Cosmos DB and Databricks are database engines in DB mode (`crates/kubiq-db/src/driver/`).
> - The Entra provider has browser, device and CLI flows, and `token_for` redeems a token per resource (`connectors/refresh.rs`).
> - An Azure DevOps connection can sign in through an Entra connection (`connectors/flow.rs`).
>
> **Missing**
>
> - A driver registry for database engines. `DbKind` stays a closed enum and `kubiq-db` `connect` is a `match`, so an edition cannot add an engine.
> - Database connections in the generic shape of a driver id and a parameter map.
> - One credential resolver for database engines. DB mode keeps its own sealed store (`crates/kubiq-host/src/db/secrets.rs`).
>
> **Built in a different shape**
>
> - The `Db*` messages were not renamed. Object storage has its own `Store*` family (`D277`).
> - S3 and Azure Blob are REST calls over `ureq`, not the `object_store` crate (`D278`).
> - SFTP is Kubiq's own client over `ssh -s sftp`, not `russh-sftp` (`D279`).
> - Cosmos DB uses its native API (`D283`). Databricks shows its catalogs at the database level.

This proposal is the **connector half**: engines, drivers, credentials, the host service and the
wire. It says nothing about screens. The **usage half** — the Storage mode, the document views in
DB mode and the agents' MCP tools — is [`inbox-data-explorers`](./data-explorers-proposal.md). The
split is deliberate. An agent, an MCP server or a later web interface uses the same connector half
with no interface code.

## Implementation status

The tree implements most of this proposal. Sections 1 to 11 are the design as proposed, and the
decisions below replace the parts that differ. The feature documents own the facts now, and the
backlog owns the gaps.

- **No rename.** DB mode keeps the `Db*` family. Object storage is a new `Store*` family (`D277`).
- **No `object_store` crate.** S3 and Azure Blob are REST over blocking `ureq` (`D278`).
- **SFTP** is a blocking SFTP v3 client over `ssh -s sftp`, built from an SSH profile (`D279`).
- **Databricks** is `DbKind::Databricks` in DB mode (`D280`).
- **Entra** is a connector provider with the tenant as its instance, `token_for` and an Azure CLI
  flow (`D281`).
- **P5 is done in the base.** MongoDB runs on the official sync driver (`D282`). Cosmos DB uses its
  native NoSQL REST API, not its MongoDB API (`D283`). Both are `DbKind`s in DB mode, with the
  `DbDoc*` messages, `DocCaps::of(kind)` (`D285`) and the document MCP tools. A cross-partition
  Cosmos DB query is not merged (`D284`).
- **Azure DevOps** signs in through an Entra connection, beside the legacy flow (`D290`).
- **Open items:** the Storage mode gaps in [`inbox-data-explorers`](./data-explorers-proposal.md).

## 1. What the tree does today

- **DB mode** ([`feat-workbench-db`](../../features/workbench-db.md)) browses four SQL engines:
  PostgreSQL, MySQL/MariaDB, SQLite and SQL Server. The engine is `crates/kubiq-db`, a leaf crate.
  Its default half is the model and pure logic. Its `drivers` feature adds the driver crates, and
  only the host enables it.
- `kubiq-db` is **relational only**. `DbKind` is a closed enum of four (`conn.rs:46`).
  `ConnectionConfig` is a flat host/port/user/password struct (`conn.rs:128`). `connect()` is a
  hard `match` (`driver/mod.rs:297`). The read-only guard, table paging, row edits, Explain and
  the DBML export all build or parse SQL.
- `DbKind` and `ConnectionConfig` are **in the contract**. A new engine edits the message set.
- **No storage explorer exists.** Nothing in the tree speaks S3, SFTP or any object store.
- **Connectors** ([`feat-connectors`](../../features/connectors.md)) are named identities at a
  provider. Azure is present only as `AzureDevops`. Its OAuth is the legacy
  `app.vssps.visualstudio.com` flow with fixed `vso.*` scopes (`connectors/providers.rs:102`).
  `connectors::refresh::access_token` returns the stored token only. It cannot get a token for
  another resource.
- **SSH profiles** ([`feat-drone`](../../features/drone.md)) hold host, user and auth. The secret is
  in the connector store's `ssh` namespace. Kubiq runs the system `ssh` and gives it the password
  through `SSH_ASKPASS`. No SSH library is compiled in, except libssh2 inside `git2`.
- **Sealed DB passwords** (D201) use AES-256-GCM under a per-install key in the OS keychain. The
  AAD is `kubiq-db:v1:<project>:<connection>`. Only the DB store uses it.
- **Editions** ([`inbox-editions`](./editions-proposal.md)) reach the host through registries in
  `Contributions`. No registry exists for data drivers.

## 2. Goals and non-goals

Goals:

1. One driver model for every data source. A driver is a value the host registers, not an enum
   arm in three crates.
2. Two data shapes beside the relational one: **object storage** (buckets, prefixes, objects,
   files) and **documents** (databases, collections, JSON documents).
3. A credential never enters a driver from a store. The host resolves it and hands over a value.
4. **The standard Kubiq connection is the only Azure sign-in.** One Entra connection serves every
   Azure resource a driver needs.
5. An edition adds a driver with no new message, no new panel kind and no interface code.

Non-goals:

- Sync, mount or a virtual filesystem. The explorer browses, it does not mirror.
- A query builder for document databases. The user writes the query.
- Bulk transfer tooling (resumable multi-gigabyte uploads, parallel sync). One object at a time.
- Credential material in a tracked file. That rule from D201 does not change.

## 3. The layers

Four layers sit under the usage layer (`inbox-data-explorers`: interface panels, MCP servers for agents and the web interface). The usage layer reaches them through data messages or an in-process call.

| Layer | Name | Holds |
|---|---|---|
| 4 | wire | `kubiq-proto`, the `Data*` family: driver id and params, generic operations |
| 3 | service | `kubiq-host::data`: sessions, jobs, the read-only gate, the driver registry |
| 2 | credentials | `kubiq-host::data::cred`: `CredentialRef` to `Credential` (keychain, SSH, `connectors::token_for`) |
| 1 | engines | `kubiq-db` (relational and document) and `kubiq-store` (object), both leaf crates |

Each layer names only the layer under it. Layer 1 names no Kubiq crate. Layer 2 is the only code
that reads a secret. Layer 3 is the only code that applies the read-only rule. Layer 4 carries no
driver-specific type.

## 4. Layer 1 — engines

### 4.1 The driver spec

Every driver publishes one `DriverSpec`. It lives in the model half, so the interface can read it.

```rust
pub struct DriverSpec {
    pub id: DriverId,              // "kubiq.postgres", "kubiq.s3", "kubiq.mongodb"
    pub label: String,             // "Amazon S3"
    pub model: DataModel,          // Relational | Document | Object
    pub caps: Caps,                // bitflags: Write, Explain, Cancel, Range, Presign, …
    pub fields: Vec<FieldSpec>,    // what the connection form asks for
    pub auth: Vec<AuthKind>,       // which CredentialRef kinds it accepts
    pub dialect: Option<Dialect>,  // Relational only: the sqlparser dialect for the guard
}

pub struct FieldSpec { pub key: String, pub label: String, pub kind: FieldKind,
                       pub required: bool, pub default: Option<String>, pub help: Option<String> }
pub enum FieldKind { Text, Port, Path, Bool, Choice(Vec<String>), Url }
```

A connection is a driver id, a map of field values and a credential reference:

`DataConnection` holds these fields:

| Field | Type |
|---|---|
| `id` | `DataConnId` |
| `name` | `String` |
| `driver` | `DriverId` |
| `params` | `BTreeMap<String, String>` |
| `cred` | `CredentialRef` |
| `read_only` | `bool` |
| `tunnel` | `Option<SshProfileId>` |

`DbKind` and `ConnectionConfig` stay inside `kubiq-db` as the four SQL drivers' own parsing of
`params`. They leave the contract. A `db.toml` written today loads through a one-way migration:
`kind = "postgres"` becomes `driver = "kubiq.postgres"`, and the named fields move into `params`.

### 4.2 `kubiq-db` — relational and document

The relational trait `Connection` keeps its methods. Two changes:

- `ObjectKind` gains `Catalog`. A three-level namespace (catalog → schema → table) is a driver
  answer, not a new tree. Drivers with no catalog never return one.
- `connect()` becomes a lookup in a `DriverTable` built from registered factories. The four SQL
  drivers register themselves. The hard `match` goes.

A second trait serves document stores:

```rust
pub trait DocConnection: Send {
    fn ping(&mut self) -> Result<()>;
    fn databases(&mut self) -> Result<Vec<String>>;
    fn collections(&mut self, db: &str) -> Result<Vec<CollectionInfo>>;  // name, count estimate, kind
    fn indexes(&mut self, c: &CollRef) -> Result<Vec<IndexInfo>>;
    fn find(&mut self, c: &CollRef, q: &DocQuery, page: Page) -> Result<DocPage>;
    fn aggregate(&mut self, c: &CollRef, pipeline: &Json, page: Page) -> Result<DocPage>;
    fn sample_schema(&mut self, c: &CollRef, n: u32) -> Result<Vec<FieldStat>>; // inferred columns
    fn apply(&mut self, c: &CollRef, edits: &[DocEdit]) -> Result<ApplyReport>;   // insert/replace/delete by _id
    fn cancel_handle(&self) -> Option<Arc<dyn CancelHandle>>;
}
```

A document is `serde_json::Value` with extended-JSON for types JSON lacks (ObjectId, dates,
decimals, binary). `sample_schema` gives the grid a column set, so the existing table view can
draw a collection. The document view in `inbox-data-explorers`
draws the rest.

The base driver is **MongoDB**, through the official `mongodb` crate, behind the feature
`driver-mongodb`.

### 4.3 `kubiq-store` — object storage (new leaf crate)

Same shape as `kubiq-db`: a default half with the model and no I/O, and a `drivers` feature with
the driver crates. Only the host enables `drivers`.

```rust
pub trait ObjectStore: Send {
    fn ping(&mut self) -> Result<()>;
    fn roots(&mut self) -> Result<Vec<Root>>;                          // buckets, containers, or "/" for SFTP
    fn list(&mut self, root: &str, prefix: &str, cursor: Option<Cursor>) -> Result<Listing>;
    fn stat(&mut self, at: &ObjRef) -> Result<ObjMeta>;                  // size, mtime, etag, content type, tags
    fn read(&mut self, at: &ObjRef, range: Option<Range<u64>>, sink: &mut dyn Write) -> Result<u64>;
    fn write(&mut self, at: &ObjRef, src: &mut dyn Read, len: Option<u64>, meta: &PutMeta) -> Result<()>;
    fn delete(&mut self, at: &ObjRef) -> Result<()>;
    fn copy(&mut self, from: &ObjRef, to: &ObjRef) -> Result<()>;      // server-side where the driver can
    fn mkdir(&mut self, at: &ObjRef) -> Result<()>;                      // a real directory, or a zero-byte marker
    fn presign(&mut self, at: &ObjRef, ttl: Duration) -> Result<Option<String>>;
}
```

A listing is a page of `Entry { name, kind: Dir | Object | Link, size, mtime }` plus a cursor. A
flat object store shows a delimiter-split prefix as a `Dir`. The trait is blocking, like
`kubiq-db`. An async SDK runs on one Tokio runtime owned by the driver module, the way
`sqlx-postgres` and `tiberius` run today.

Base drivers:

| Driver | Crate | Notes |
|---|---|---|
| `kubiq.s3` | `object_store` (Apache Arrow) with its `aws` feature | Any S3-compatible endpoint: AWS, MinIO, R2, Ceph. Region, endpoint and path-style are fields. |
| `kubiq.sftp` | `russh-sftp` over the system `ssh -s sftp` | Reuses the SSH profile: see §5.3. |

`object_store` also has `azure` and `gcp` features. That is why it is the choice for S3: a second
cloud is a feature flag, not a second SDK.

## 5. Layer 2 — credentials

### 5.1 The reference and the value

```rust
pub enum CredentialRef {
    None,                                              // SQLite, a public bucket
    Sealed,                                            // a secret sealed for this connection (D201, widened)
    SshProfile(SshProfileId),                          // SFTP, and the tunnel of any driver
    Connection { id: ConnectionId, resource: String }, // a Kubiq connection plus the resource it is for
    Ambient(AmbientKind),                              // the SDK's default chain: AWS profile, env, IMDS
}

pub enum Credential {                                  // built by the host, given to the driver, never stored
    None,
    Secret(SecretBytes),                               // password, access key pair, connection string, SAS
    Bearer { token: SecretBytes, expires: Instant },
    SshTransport(Box<dyn ReadWrite + Send>),           // an authenticated `ssh -s sftp` pipe
    Ambient,
}
```

The driver factory receives a `Credential`, never a store handle. A bearer credential carries its
expiry. Before the expiry the session asks layer 2 for a fresh value through a callback, so a
long session survives a token rotation.

`Sealed` widens D201's scheme. The AAD becomes `kubiq-data:v1:<project>:<connection>`. The
existing `kubiq-db:v1:` blobs still open, and each is re-sealed under the new prefix on its next
write. One sealed blob can hold several named parts, for an access key id plus a secret.

### 5.2 The Entra provider — the standard Kubiq connection for Azure

A new connector provider, `ProviderId::Entra`, labelled **Microsoft (Entra ID)**:

- Instance: the tenant (`organizations`, `common`, or a tenant id or domain). The default is
  `organizations`. Sovereign clouds change the authority host, and that is a field too.
- Flows: `Oauth` (authorization code with PKCE on the loopback redirect), `Device` (device code)
  and `Probe` (the Azure CLI's `az account get-access-token`, for a machine that is already signed
  in). The first two request `offline_access` and the Graph `User.Read` scope only.
- Registration: Kubiq's public client id through `option_env!`, like the others, or a named
  `OauthApp` for a tenant that blocks unknown apps.

A new host function serves every consumer:

`pub fn token_for(settings, store, conn: &Connection, resource: &str) -> Result<AccessToken>`

For Entra, `token_for` redeems the stored refresh token at the v2 token endpoint with
`scope = <resource>/.default`. Entra issues refresh tokens that redeem for any resource the user
consented to, so one sign-in serves storage, databases and Azure DevOps. Tokens are cached in
memory by `(connection, resource)`. Only the refresh token is kept in the keychain. The existing
per-connection `Flights` gate stops two refreshes at once. A consent error
(`AADSTS65001`) comes back as `NeedsConsent { url }`, and the interface opens it.

For every other provider, `token_for` ignores the resource and calls today's `access_token`.

The Entra provider has a base user on day one: **Azure DevOps**. Microsoft retires the
`app.vssps.visualstudio.com` OAuth flow. An `AzureDevops` connection gains an "Entra" flow that
holds an Entra connection id and asks `token_for` for the Azure DevOps resource
(`499b84ac-1321-427f-aa17-267ca6975798`). The legacy flow and PATs stay for on-premises servers.

### 5.3 SSH and SFTP

SFTP does not add an SSH library. The host spawns `ssh -s sftp` with the profile's arguments
from `kubiq_proto::ssh`, the same askpass path and the same `ConfigAlias` support as a drone. The
child's stdin and stdout become the `SshTransport` that `russh-sftp`'s client speaks over. The
user's `~/.ssh/config`, agent, jump hosts and known hosts all apply unchanged.

The same profile also serves `tunnel` on any network driver, as it does for DB mode today.

## 6. Layer 3 — the host service

`crates/kubiq-host/src/db/` becomes `crates/kubiq-host/src/data/`, behind the feature `data`
(which replaces `db` in `full`). It keeps today's shape: one worker thread per open tab, one meta
session per window and connection, a job queue per session.

| File | Holds |
|---|---|
| `registry.rs` | `DriverRegistry`: `DriverId` to (`DriverSpec`, factory) |
| `cred.rs` | `CredentialRef` to `Credential`, the only code that reads a secret |
| `store.rs` | `data.toml` and `local/data-secrets.toml` (today's `db.toml`, migrated) |
| `session.rs` | one worker per tab, a model-specific job enum |
| `guard.rs` | the read-only gate, per data model |
| `jobs/` | `relational.rs` (today's `jobs.rs`), `document.rs`, `object.rs` |
| `transfer.rs` | object read and write between a bucket and a project path, with progress |
| `tunnel.rs` | unchanged |

**The read-only gate** stays in the host and fails closed, per model:

| Model | Layer 1 (parse) | Layer 2 (session) | Layer 3 (driver) |
|---|---|---|---|
| Relational | sqlparser AST, per `DriverSpec::dialect` | read-only transaction where the engine has one | the driver's own flag |
| Document | command allowlist: `find`, `count`, `distinct`, `aggregate` without `$out` or `$merge`, list and stat commands | `apply` refused | a read preference, no write concern |
| Object | `write`, `delete`, `copy`, `mkdir` refused | — | presign limited to GET |

A driver with no layer 2 says so in `Caps`. The interface shows the guard's real strength.

**Transfers** go through the host only. The interface never sees a path on the host machine,
the rule for every pane. A download writes into the project (or a path the user picked through
the existing host browse dialog). An upload reads from one. Progress is a message. A large object
opens in a viewer only when its size is under a limit, and it opens through the same `OpenFile`
path the IDE uses, on a temporary copy.

## 7. Layer 4 — the wire

The `Db*` family becomes a `Data*` family. The renames are mechanical. The new parts:

| Message | Direction | Carries |
|---|---|---|
| `DataDrivers` / `DataDriversListed` | UI → host / host → UI | every registered `DriverSpec` |
| `DataConnections`, `SaveDataConnection`, `TestDataConnection`, `DeleteDataConnection` | as today | `DataConnection` with `driver` and `params` |
| `DataTree { conn, node }` / `DataTreeListed` | as today | a node is a typed path, model-neutral |
| `DataQuery { session, run }` | UI → host | `Run::Sql(..)`, `Run::Find(..)`, `Run::Aggregate(..)` |
| `DataPage` | host → UI | `Rows(ResultSet)` or `Docs(DocPage)` |
| `DataApply { session, edits }` | UI → host | `Rows(Vec<RowEdit>)` or `Docs(Vec<DocEdit>)` |
| `StoreList`, `StoreStat`, `StoreGet`, `StorePut`, `StoreDelete`, `StoreCopy`, `StoreMkdir`, `StorePresign` | UI → host | an `ObjRef` and a project path where a file is involved |
| `StoreListed`, `StoreTransfer { id, done, total }`, `StoreDone` | host → UI | listing pages and transfer progress |
| `ConnectorToken` | — | not a message. `token_for` stays host-side, and no token crosses the bus |

The family carries no driver-specific type. A driver registered by an edition appears in
`DataDriversListed` and works with these messages. No `Message::Ext` envelope is needed.

## 8. The registry — how a driver is added

`Contributions` gains a host-side registry, always compiled:

```rust
pub data_drivers: Registry<DriverId, DataDriver>,
pub struct DataDriver { pub spec: DriverSpec, pub factory: DriverFactory }
pub enum DriverFactory {
    Relational(fn(&Params, Credential) -> Result<Box<dyn Connection>>),
    Document(fn(&Params, Credential) -> Result<Box<dyn DocConnection>>),
    Object(fn(&Params, Credential) -> Result<Box<dyn ObjectStore>>),
}
```

`Boot::default()` seeds it with `kubiq.postgres`, `kubiq.mysql`, `kubiq.sqlite`, `kubiq.mssql`,
`kubiq.mongodb`, `kubiq.s3` and `kubiq.sftp`. These are the registry's base-side users (rule:
no seam without one, `inbox-editions` §13). An edition's composition root calls `register` with
its own ids. `remove` takes a driver out of an edition. The id namespace follows D119.

A driver from an edition sits in a crate of that edition. It depends on `kubiq-db` or
`kubiq-store` for the trait and the model only, never on `kubiq-host`. A drone built without
`data` answers `Unavailable`, as it does today.

## 9. What stays in the base

By the base's rule (`inbox-editions` §9), a data source one developer browses on their own
machine is a base feature. The base holds:

- All four layers, the registry and the `Data*` family.
- The `Entra` provider and `token_for`, with Azure DevOps as their user.
- The drivers `kubiq.s3`, `kubiq.sftp` and `kubiq.mongodb`, beside the four SQL drivers.

The base document names no edition's driver. An edition's own document lists what it registers.

## 10. Phases

| # | Work | Done when |
|---|---|---|
| P1 | `DriverSpec`, `DataConnection`, the registry, `db.toml` migration. The four SQL drivers move behind the registry. `Db*` → `Data*`. | `just verify` green, DB mode unchanged for the user, old `db.toml` opens |
| P2 | `CredentialRef` / `Credential`, `data/cred.rs`, the widened seal | every SQL driver gets its password from `cred.rs` only |
| P3 | `kubiq-store`, `ObjectStore`, `kubiq.s3`, the `Store*` messages, transfers | list, get and put against MinIO in a test |
| P4 | `kubiq.sftp` over `ssh -s sftp` | list, get and put against a local `sshd` in a test |
| P5 | `DocConnection`, the document gate, `kubiq.mongodb`, `Run::Find`/`Aggregate` | the gate's allowlist test, a find against a Mongo test container |
| P6 | `ProviderId::Entra`, the three flows, `token_for`, the Azure DevOps Entra flow | a token for two resources from one sign-in, consent error surfaced |

P1 and P2 change no behaviour. P3–P6 are independent of each other after P2.

## 11. Decisions for the user

1. **Rename `Db*` to `Data*`** in P1, or keep `Db*` for the relational half and add a `Store*`
   family only. The rename costs one mechanical commit and avoids two names for one idea.
   Recommended: rename.
2. **`object_store` for S3**, or the AWS SDK. `object_store` is smaller, has S3-compatible
   endpoints, and covers Azure and GCS by feature. The AWS SDK has every S3 feature but adds a
   large dependency tree. Recommended: `object_store`.
3. **SFTP over the system `ssh`**, or a compiled-in `russh` client. The system `ssh` keeps one SSH
   behaviour in Kubiq. `russh` works where no `ssh` binary exists (some Windows hosts).
   Recommended: system `ssh`, with `russh` as a later fallback.
4. **Entra flows.** All three (`Oauth`, `Device`, `Probe`), or `Oauth` only at first.
5. **Ambient AWS credentials** (`~/.aws`, environment, instance role) in the base, or only
   explicit keys. Ambient is what a developer expects, and it never stores a secret.

## Related docs

- [`inbox-data-explorers`](./data-explorers-proposal.md) — the usage half.
- [`feat-workbench-db`](../../features/workbench-db.md) — DB mode as built.
- [`feat-connectors`](../../features/connectors.md) — connectors and the token store.
- [`feat-drone`](../../features/drone.md) — SSH profiles.
- [`inbox-editions`](./editions-proposal.md) — the base/edition rule and the registries.
- [`inbox-password-manager`](../backlog/password-manager-proposal.md) — a later `CredentialRef` source.
