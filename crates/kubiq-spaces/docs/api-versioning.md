# API versions

The API of a space uses semantic versions (`MAJOR.MINOR.PATCH`). This note says how the API changes
without a break of existing spaces.

## What has a version

| Contract | Version | Reader |
|---|---|---|
| The API: `kubiq`, `kubiq/a2ui`, `kubiq/jsx-runtime`, `window.space`, `page.css`, `kubiq/nsh`, `kubiq/nsh/kit`, the meaning of the powers | Semver, one number for all | `space.api` in the manifest |
| The manifest and the package | A whole number, `manifest = 1` | The host, first |
| `__host`, `proto.rs` | None, they are private | Kubiq only |

## Lines

A **line** is a set of compatible versions: `0.1.x`, `0.2.x`, then `1.x`. `sdk/v0/` holds the current
line: the types, the code, `api.json` and `released.json` (the public surface of the last release).
The newest version is in `sdk/v0/api.json`. The changes are in `sdk/CHANGELOG.md`.

The 0.x lines share the folder, because each later one only added names. `api::lines()` leaves out each name
whose `@since` is later than the line. A 0.x change that breaks a name needs a copy of the folder first.
`v1/` starts as a copy of `v0/`. Then `v0` gets fixes only. A native function never changes its meaning.

## What a space asks for

`api = "0.1"` means this version or a later compatible one, as `^0.1` in npm. It takes two numbers only.

| The space asks | The host has | Result |
|---|---|---|
| `1.2` | 1.5.0 | Runs with 1.5.0 |
| `1.5` | 1.2.0 | Refused: update Kubiq |
| `0.1` | 0.2.0 and no 0.1 | Refused: update the space |
| Nothing, from a folder | Any | Runs with the newest line, with a console line |
| Nothing, at `pack` or from a package | Any | Refused |

The host picks the line when it reads the manifest, before the card and before any code. The version check
comes before the check of unknown keys. A script reads the full version from `space.api`.

## Which number goes up

| Change | Version |
|---|---|
| A fix that makes the code do what the contract says | Patch |
| A new export, component, event, optional property or optional manifest key | Minor |
| A new value that the script gives or gets | Minor. A script must accept unknown values that it gets |
| A removed or changed name, property, value, type or meaning | Major |
| An optional property that becomes required, or a changed visible default | Major |
| A tighter limit or a stricter permission | Major. A security fix is a patch with a changelog entry |

Before 1.0.0 the minor number takes the place of the major one. A space cannot ask for a patch. So raise the
minor number for an addition that a space must be able to ask for.

## How a name goes away

1. A minor version adds the new way and marks the old one `@deprecated since 1.3, use x`.
2. The old way works to the end of the line. It writes one console line at its first use.
3. The next line removes it. The changelog gives the before and after.

Each name that is new after 0.1 has `@since`. No tag means 0.1.

## The check

```bash
node _tools/api-check.mjs              # each line
node _tools/api-check.mjs --release    # also write released.json when nothing is wrong
node --test _tools/api-check.test.mjs  # its own tests
```

The tool compares the declarations and `page.css` with `released.json`. It fails in these cases:

- `api.json` is lower than the changes need, or lower than the last release.
- `CHANGELOG.md` has no text for the version, or does not name a break.
- A new name has no `@since`.
- The folder and the major number differ.
- A line that has a successor gets more than a patch.

The tool cannot see a change of meaning, default, unit, limit, permission, manifest key or look.
A person judges those.

## A release

1. Change the code and the declarations. Add `@since`.
2. Set `api.json` and write the section in `CHANGELOG.md`.
3. Run the check, then run it with `--release`.
4. When the first two numbers change in 0.x, add a `Line` for the old number to `api::lines()`.

For a new line, copy `sdk/v0/` to `sdk/v1/`, set `1.0.0`, and add one `Line`. Also change the paths in
`showcases/tsconfig.json` and `_tools/check-guide.mjs`.
