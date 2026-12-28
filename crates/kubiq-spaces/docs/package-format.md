# The space package format

A space is a folder. A package is that folder in one file, with a hash for each file.
One loader reads both, so a space behaves the same from each. The code is in `src/package.rs`,
`src/bundle.rs`, `src/manifest.rs` and `src/signing.rs`.

## The folder

```
my-space/
  space.toml          the manifest, required
  src/main.ts         the entry, or what `space.entry` names
  src/**              modules: .ts .tsx .js .mjs .jsx .json
  vendor/*.mjs        bundled libraries, one ES module each
  web/**              pages and assets of HTML surfaces
  assets/**           files that the script reads with fs.read("$bundle/…")
  tests/*.json        tests
  types/*.d.ts        types for the editor
```

Only `space.toml` has a fixed name.

## The manifest

An unknown key is an error, because a wrong permission name must not pass in silence.
The JSON Schema is `space.schema.json` (`src/manifest_edit.rs`).

```toml
manifest = 1

[space]
id = "studio.kubiq.demo"      # lower-case words with `.`, names the data folder and the grants
name = "Demo"
version = "0.1.0"
entry = "src/main.tsx"        # default src/main.ts
api = "0.4"                   # MAJOR.MINOR, see api-versioning.md
tags = ["demo"]               # optional, 12 at most. The list of spaces shows them
pane = "centre"               # optional: centre, left, right or bottom, where the space opens first
scope = "project"             # optional: project or app, from api 0.6. An app space has no $project

[libs]                        # import name -> one ES module
dagre = { path = "vendor/dagre.mjs", version = "3.1.5", license = "MIT", sha256 = "<64 hex>" }

[web]                         # what pages may reach, asked like a permission
connect = ["https://api.example.com"]
resource = ["https://cdn.example.com"]
live = false                  # from api 0.3

[permissions.http]
hosts = ["api.example.com", "*.example.org", "localhost:8080"]

[[permissions.fs]]
root = "$project/docs"        # $project, $home/… or an absolute path
write = false

[[permissions.proc]]
name = "kubectl-get"          # the name that the script calls
program = "kubectl"           # found on the PATH of the host
args = ["get", "pods|nodes"]  # one regular expression for each argument, for the whole argument
extra_args = "-[a-z]+"        # optional, for the arguments after those
max_args = 6                  # optional
timeout_ms = 10000            # optional, for proc.exec
stream = true                 # optional, also allows proc.spawn
env = ["KUBE_CONTEXT"]        # optional, 8 at most, see safe-mode.md

[permissions.kubiq]           # from api 0.2
projects = "current"          # or "all"
tasks = "read"                # optional, or "write"
agents = "read"               # optional

[limits]
memory_mb = 64                # 8 to 512
step_ms = 2000                # 50 to 30000

[settings]                    # defaults that the script reads with space.settings
refresh = 5
```

The host checks the `sha256` of a library on each load. A folder loads a library with no hash, with a
console line. `pack` refuses it. A `[web]` entry is one exact origin with no wildcard and no path.

## The package

A package is a zip file with the extension `.kubiqspace`.

- `space.toml` is the first entry. The other files follow, sorted by path.
- `SHA256SUMS` comes next. Each line is `<sha256 hex>  <path>` (two spaces), for each file but itself and
  `SIGNATURE`.
- `SIGNATURE` is the last entry of a signed package.
- Each entry is a regular file, Deflate, with a fixed date and mode `0644`. One folder gives the same bytes
  on each machine.

`pack` leaves out names that start with `.`, `node_modules`, `target` and old `*.kubiqspace` files.
`pack` refuses these:

- A symbolic link, a manifest that does not validate, or a manifest with no `space.api`.
- An import that does not resolve, a name that the API does not have, or a syntax error.
- A library with no hash or another hash.
- A folder that holds `SHA256SUMS`, `SIGNATURE` or a private key.
- With `--key`, a version that is not `MAJOR.MINOR.PATCH`.

## The signature

```
kubiq-space-signature 1
key <64 hex, the Ed25519 public key>
signature <128 hex>
```

The signed bytes are four parts: the text `kubiq space package signature 1`, the space id, the version and
the bytes of `SHA256SUMS`. Each part has its length in front, as 8 bytes, lowest first. A key file is the
line `kubiq-space-private-key 1` and the seed in hex.

A signature that is wrong is an error. It never reads as "not signed". The card shows the first 80 bits of
the sha256 of the key, or "Not signed". The signature proves that two packages have one author. It does not
say who the author is, or that a version is the newest. An older signed version than the last one that ran
asks before it starts.

## What `verify` refuses

It reads the whole package into memory and checks it before a script sees a byte.

- More than 2000 entries. A file over 16 MiB. A total over 64 MiB.
- A file over 1 MiB that unpacks to more than 200 times its packed size.
- A path that is absolute or holds `..`, `\`, a drive or an empty part.
- A folder entry, a link, a device or an encrypted entry.
- Two entries with one name, also when only the letter case differs.
- A name that `pack` leaves out.
- A missing, extra or changed file against `SHA256SUMS`.
- No `space.toml`, no `SHA256SUMS`, or a manifest that does not validate.
- A wrong `SIGNATURE`.

The host runs a package from memory and unpacks nothing to disk. A package has no watch.
`package::unpack` writes a verified copy as a folder.

## The data of a space

The data folder is `<data root>/<space id>/<source>/`. The source is a hash of the identity: the signer and
id of a signed package, the sha256 of another package, or the real path of a folder. So all versions of a
signed package share their data.

- `state.json`: the `state` store.
- `grants.json`: the saved consent answers.
- `settings.json`: values over `[settings]`.
- `files/`: the `$data` root of `fs`.
- `newest-version`: the newest signed version that ran.
