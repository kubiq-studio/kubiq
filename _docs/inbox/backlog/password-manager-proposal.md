---
id: inbox-password-manager
title: Proposal — resolve and save credentials through a password manager
kind: proposal
status: proposal
summary: Kubiq holds credential references on accounts and secrets in one host keychain store, and resolves an account reference only from an environment variable. This proposes a typed `SecretRef` (env, keychain, 1Password, command), a `SecretResolver` in agent-manager called at the one existing resolution point, 1Password through the `op` CLI and Bitwarden and the rest through a command provider, an optional password-manager engine for the host's `SecretStore`, a reference editor on the account page, and messages that carry references only.
read_when: you are adding a credential source, touching `Account` key fields, the host secret store, or asking how Kubiq reads a key from 1Password or Bitwarden
updated: 2026-12-11
depends_on: [tech-agent-manager, tech-transport, feat-connectors]
---

# Proposal — resolve and save credentials through a password manager

## 1. What the tree does today

**Account references.** An `Account` (`crates/agent-manager/src/account.rs`) holds the *name* of an
environment variable in `api_key_env` and `auth_token_env`, a `base_url`, and a `helper` command.
No field holds a value. At launch, each harness's `provision` calls `shared::account_env`
(`harness/shared.rs`). That function does `std::env::var(name)` in the host process and puts the
value in `Launch.env`, in memory only. This is the one point where a reference becomes a value.

- `helper` reaches only Claude, as `apiKeyHelper` in its `settings.json`. The harness runs it.
- No screen edits `api_key_env`, `auth_token_env`, `base_url` or `helper`. An API-key account is a
  hand-edited TOML file.
- Harness logins (OAuth) stay in the account's harness home and are never captured (`D193`, `D194`).

**Host secrets.** The host keeps every secret it owns in one `SecretStore`, `OsSecretStore`, under
`<root>/keychain` (`crates/kubiq-host/src/connectors/store.rs`). Eight namespaces share it:
connector tokens, OAuth client secrets, AI provider keys, SSH secrets, the DB sealing key, wiki
passwords, MCP grants and runbook secrets. `Store::with_secrets` accepts any store. The
`keyring-store` engine exists in agent-manager and is off in the app build.

**Wire.** A value crosses the bus only as `Secret` (`D65`). `AccountInfo` carries `id` and
`logged_in` only.

**Gaps a password manager touches.**

- An API key must sit in the host's environment before Kubiq starts.
- MCP header values in the catalogue are literal strings.
- A remote host's bearer token lives in window memory and is asked again on reconnect.
- Drone tokens sit in `HostSettings` in plaintext.
- G413: `os.rs` passes macOS secrets on the `security` argv.

## 2. Goals and non-goals

Goals:

1. An account, an MCP header and a remote host can point at a secret in 1Password, Bitwarden, the OS
   keychain or any tool that prints a secret.
2. The user picks that secret from a screen, not from TOML.
3. The user can save a new secret into the password manager from Kubiq.
4. Disk and the bus hold references only. A value exists in host memory, at launch, and nowhere else.

Non-goals:

- Kubiq does not become a password manager UI. It lists items to pick one and it writes one item.
- Harness OAuth logins stay in harness homes. Kubiq does not move them into a vault (`D194`).
- No secret is synced or shared between machines by Kubiq.

## 3. Providers — what each one offers

| Provider | Surface | Unlock | Read | Write | Inject into a child | Reference |
|---|---|---|---|---|---|---|
| OS keychain | `keyring` crate (already a dependency) | OS login | yes | yes | no | service + user |
| 1Password | `op` CLI | desktop app, biometric | `op read` | `op item create` with a JSON template on stdin | `op run` | `op://vault/item/field` |
| Bitwarden vault | `bw` CLI | `BW_SESSION` after unlock | `bw get` | `bw create item` | no | item id |
| Bitwarden Secrets Manager | `bws` CLI or the `bitwarden` crate (beta) | machine access token | yes | yes | `bws run` | secret id |
| Vault, Doppler, Infisical, KeePassXC, Proton Pass | own CLIs | own | `… get` prints the value | some | `… run` | free text |

Facts that shape the design:

- 1Password publishes no Rust SDK. The `op` CLI with the desktop app integration gives biometric
  unlock, read, write and `op://` references. That is the route.
- Bitwarden has no stable reference syntax and no desktop unlock for a CLI. `bw serve` is an
  unauthenticated localhost API, so Kubiq does not use it.
- Every provider except the keychain has a "print the secret" command. Claude's `apiKeyHelper`,
  git credential helpers and Docker credential helpers all use that pattern.

## 4. Design

### 4.1 `SecretRef` — one reference type

A reference is a tagged string. It is stored in TOML as a plain string and parsed on read.

| Form | Example | Meaning |
|---|---|---|
| `env:` | `env:ANTHROPIC_API_KEY` | The host's environment. Today's behaviour. |
| `keychain:` | `keychain:kubiq/anthropic-work` | The host's own `SecretStore`. |
| `op://` | `op://Dev/Anthropic/credential` | 1Password, verbatim `op` syntax. |
| `cmd:` | `cmd:bitwarden/<item-id>` | A command provider named in settings, with one argument. |

A bare string with no tag is `env:`, so every existing `accounts.toml` stays valid.

`Account` gains `api_key_ref` and `auth_token_ref` as `Option<SecretRef>`. The old `*_env` fields
stay readable and map to `env:`. A save writes the `*_ref` form.

### 4.2 `SecretResolver` — in agent-manager

```rust
pub trait SecretResolver: Send + Sync {
    fn resolve(&self, r: &SecretRef) -> Result<SecretString, ResolveError>;
}
```

- `provision` takes a `&dyn SecretResolver`. `shared::account_env` calls it in place of
  `std::env::var`. This is the only change inside the harness code.
- agent-manager ships `EnvResolver`, which keeps `--no-default-features` building (`just core`).
- The host builds a `ChainResolver` that dispatches on the tag: `env:` to the environment,
  `keychain:` to its `SecretStore`, `op://` to the 1Password provider, `cmd:` to the command
  provider.
- Resolution runs on a host worker thread with a timeout. A biometric prompt can block, and the
  coordinator's reader must never wait on it.
- No resolved value is cached. The provider's own unlock window (1Password: 10 minutes) is the
  cache.

### 4.3 Providers in the host

```rust
pub trait SecretProvider: Send + Sync {
    fn id(&self) -> &str;
    fn caps(&self) -> Caps;                 // READ | WRITE | LIST
    fn status(&self) -> ProviderStatus;     // Ready | Locked | Missing(reason)
    fn resolve(&self, r: &SecretRef) -> Result<SecretString>;
    fn list(&self, query: &str) -> Result<Vec<ItemMeta>>;          // names and refs only
    fn store(&self, name: &str, v: SecretString) -> Result<SecretRef>;
}
```

Ship order:

1. **Keychain.** It is the existing `SecretStore`, put behind the trait. Read, write, no list.
2. **1Password.** It shells out to `op`. `list` uses `op item list --format json` and
   `op item get --format json` to give the fields of one item. `store` uses `op item create` with the
   JSON template on stdin. `status` uses `op whoami`.
3. **Command provider.** Settings name one or more providers:

   ```toml
   [[secret_providers]]
   id = "bitwarden"
   get = ["bw", "get", "password", "{ref}"]
   set = []          # empty: read only
   list = []
   ```

   `get` prints the secret on stdout. This covers `bw`, `bws`, Vault, Doppler, Infisical and
   KeePassXC without native code for each one.

A native Bitwarden provider (the `bitwarden` crate for Secrets Manager) comes only when a user asks
for one.

### 4.4 The host store on a password manager

The host's `SecretStore` stays `OsSecretStore` by default. A setting may point the store's namespaces
at the 1Password provider (`[secrets] store = "1password"`, with a vault name). Then a connector
token, an AI provider key or an SSH passphrase is written to and read from that vault. The keys keep
their current names as item titles. This is phase 3. It needs a migration step that copies the
existing entries, and it obeys `D86`: the record and the key are written together.

### 4.5 Messages

New messages in `crates/kubiq-proto/src/messages.rs`. They carry references and item names, never a
value, except `SaveSecret`, which carries a `Secret`.

| Message | Direction | Content |
|---|---|---|
| `ListSecretProviders` / `SecretProviders` | UI → host / host → UI | id, caps, status |
| `BrowseSecrets` / `SecretItems` | UI → host / host → UI | provider, query / item names, fields, refs |
| `TestSecretRef` / `SecretRefTested` | UI → host / host → UI | ref / ok or the error text, never the value |
| `SaveSecret` / `SecretSaved` | UI → host / host → UI | provider, name, `Secret` / the new ref |
| `SetAccountRefs` | UI → host | account id, `api_key_ref`, `auth_token_ref`, `base_url` |

`AccountInfo` gains the reference strings so the account page can draw them.

### 4.6 Screens

- **Account page** (`ui/settings.rs`, `account_block`). It gets a key row: the reference, a picker
  button, a **Test** button and a **Save new key…** button. The picker is a modal: provider tabs,
  a search field and a list of items and fields. **Save new key…** is a write-only field modelled on
  the AI provider form. It sends `SaveSecret` and then stores the returned reference.
- **Harness and agent screens** stay unchanged. They already pick an account.
- **MCP catalogue.** A header value may be a reference. Same picker.
- **Remote hosts.** A saved host may keep its token as a reference. The window asks the host to
  resolve it on reconnect, in place of a prompt.

## 5. Security rules

1. A secret never goes on an argv. Writes go through stdin or a template. G413 is fixed in the same
   change, because the keychain provider sits on that code.
2. A provider CLI runs with `env_clear()` and an allowlist. `OP_SERVICE_ACCOUNT_TOKEN`, `BW_SESSION`
   and `BWS_ACCESS_TOKEN` never reach a harness child.
3. A harness child gets only the variables its account names. An injected key is readable by the
   agent and its tools. That is the existing model, and the screen says so.
4. Provider binaries are found by absolute path, set in settings or searched once on a fixed list.
   A project's `PATH` is not trusted.
5. Logs and the bus tape show the reference, never the value. Provider stderr is redacted before it
   reaches an error message.
6. No value goes to disk, a temp file, the clipboard or a pane. `op inject` is not used.
7. Values are `SecretString` and drop with `zeroize`.
8. A drone with no provider refuses `SaveSecret` and reports `Missing`, as it does for `Set*` today.
9. A confined run needs no grant to the password manager. The host resolves before the sandbox
   starts.

## 6. `op run` — why not the default

`op run -- <harness>` keeps the value out of the host process. But Kubiq would then spawn `op`
inside the pseudo-terminal, `op` masks the harness's output, and every launch path (confined, remote,
ACP) must learn the wrapper. Host-side resolution gives the same result on disk and on the bus with
one change in one function. `op run` stays a possible later option for one account, not the base
path.

## 7. Phases

| Phase | Content | Crates |
|---|---|---|
| 1 | `SecretRef`, `SecretResolver`, `EnvResolver`, `account_env` on the resolver, `*_ref` fields, keychain provider, G413 fix | agent-manager, kubiq-host |
| 2 | 1Password and command providers, the messages of §4.5, the account key row and picker | kubiq-proto, kubiq-host, kubiq |
| 3 | MCP header refs, remote-host token refs, host store on 1Password with migration | all |
| 4 | Native Bitwarden Secrets Manager, `op run` per account, if asked | agent-manager, kubiq-host |

Phase 1 changes no screen and no message, so it can land first and alone. Phase 2 is the first
change the user sees.

## 8. Decisions for the user

1. **Bitwarden.** Command provider first (this proposal), or a native `bws` provider in phase 2.
2. **Host store on 1Password (§4.4).** Keep it in scope, or drop it and use 1Password only for
   references.
3. **Codex and others.** Use only host-side resolution, or also write a helper command into harness
   config where the harness supports one, as Claude's `apiKeyHelper` does today.
