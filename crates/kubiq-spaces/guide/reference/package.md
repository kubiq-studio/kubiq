# The manifest, libraries and packages

A space is a folder. A package is that folder in one file, `<id>-<version>.kubiqspace`, with a hash for
every file. Both load the same way, so work in the folder and ship the package.

## The folder

```
my-space/
  space.toml          the manifest, the only fixed name
  src/main.tsx        the entry that the manifest names
  src/**              modules: .ts .tsx .js .mjs .jsx .json
  ui/**               NSH views: nsh.md
  vendor/*.mjs        bundled libraries, one ES module each
  web/**              pages and their files
  assets/**           files that the script reads with fs.read("$bundle/assets/...")
  tests/*.json        tests: testing.md
```

`space_new {name, template}` makes one that runs. The template is `a2ui`, `canvas` or `html`.

## The manifest

An unknown key is an error, so a misspelt permission cannot pass unseen. Only `manifest`, `id`, `name`,
`version` and `api` are always needed. Leave out every table that you do not use.

```toml
manifest = 1                  # the version of this file format

[space]
id = "com.example.pods"       # lower-case words joined with dots. Do not change it later
name = "Pods"
version = "0.1.0"             # the version of your space
api = "0.4"                   # the version of the Kubiq API that you wrote it for
entry = "src/main.tsx"        # default src/main.ts
description = "Pods of a cluster, with logs."
icon = "layout-dashboard"
authors = ["Example"]
license = "MIT"
tags = ["kubernetes", "logs"] # words that the list of spaces shows, 12 at most
pane = "right"                # where the space opens: centre (default), left, right or bottom
scope = "project"             # what it runs in: project (default) or app, see "Project or application"
requires = ["gpui-fast"]      # from api 0.7: only a build of Kubiq on GPUI Fast loads the space

[libs]                        # see "Libraries" below
dagre = { path = "vendor/dagre.mjs", version = "3.1.5", license = "MIT", sha256 = "<64 hex digits>" }

[limits]
memory_mb = 64                # 8 to 512
step_ms = 2000                # 50 to 30000, the processor time for one step

[ui]                          # from api 0.7
nsh = true                    # permission ui:nsh, for a view in TSX (ui.nsh): nsh.md

[settings]                    # defaults. The script reads them in space.settings
refresh = 5
```

`[permissions]` and `[web]` are in [permissions.md](permissions.md). `api` is in [versions.md](versions.md).

Raise a limit only after you measured the need. A step that takes more than 100 ms makes the interface
feel slow long before `step_ms` stops it.

`step_ms` is for one step. Over all its steps a space may use half of one processor, and ten seconds
of processor time at once before that counts. The Stats tab shows what a space uses: processor,
memory, the calls of each power, and the handlers that took most time.

## Project or application

| | `scope = "project"` (default) | `scope = "app"`, from `api = "0.6"` |
|---|---|---|
| Runs | Once for each project in which it opens | Once in the window, for all projects |
| Tab in the IDE and the Explorer | For its own project | For each project, and with no project |
| Closes | With its project | When the user closes it, or with the window |
| `$project` | The folder of the project | Nothing. A `[[permissions.fs]]` root of `$project` is an error |
| Switches of the settings | Those of the project over those of the application | Those of the application |
| `editor.link`, `editor.open` | A file of its project | A file of the project in front |

Take `"project"` for a space that works on the files of a project. Take `"app"` for a space that shows the same
in each project, for example a monitor, a clock or a list of issues. Both can use `[permissions.kubiq]`:
`projects = "current"` follows the window ([kubiq.md](kubiq.md)). A change of `scope` counts at the next load.

## Libraries

There is no npm at run time. A library is one ES module file in `vendor/`, named in `[libs]`:

1. Bundle the package to one ES module, for example
   `npx esbuild <entry> --bundle --format=esm --outfile=vendor/dagre.mjs`.
2. Add the row to `[libs]` with `path`, `version` and `license`.
3. `space_pin_libs {path}` writes the `sha256` of each row.

Then `import dagre from "dagre"` works in the script, and in a page. When you change the file, the space
refuses to load until you pin again. Do not edit the bundle by hand.

* A library must need no DOM to run in the script. Layout, parsing, dates and maths work. A library that
  draws belongs in a page.
* Parts that you bundle one by one each get a copy of what they share, and then do not recognise each other's
  objects. Take one package that holds all the parts, or vendor the shared part first and leave it out of the
  others (`--external:d3-selection` in esbuild).
* Put the licence texts of all that you bundled in `vendor/<name>.LICENSE.txt`, and ship that file.
* `space_check` lists each library: used by the script, "used only by a page", or "not imported".

## Pack, check, run

1. `space_check {path}`.
2. `space_test {path}`.
3. `space_pack {path}` writes the `.kubiqspace` package.
4. `space_run` with the path of the package. Always run the package once, not only the folder.

The same folder gives the same bytes on every machine.

`pack` leaves out names that start with a dot, `node_modules` and `target`. It refuses a symbolic link, an
import that does not resolve, a syntax error, a library with no hash or a wrong one, and a manifest with
no `api`. Everything else in the folder ships, so keep notes, keys and real customer data out of it.

| Limit of a package | |
|---|---|
| Files | 2000 |
| One file | 16 MiB |
| All files together | 64 MiB |

## Sign what you ship

A signature proves that two versions have one author. Without it, an update loses the data of the user.
`space_pack` never signs. The user signs with **Publish**: it checks and tests the space, sets the version
and writes the package into the registry of the user. A published version never changes. When the space is
ready, tell the user to publish it, and do not change a file until it is done. Outside Kubiq, sign with the command line: see "Outside Kubiq" in
[verify.md](verify.md). Use the same key for every version of every space.

* Keep the key outside every space, and keep a copy in a safe place. `pack` refuses a folder that holds it.
* **A lost key cannot be replaced.** A new key counts as a new author. Who has your key can publish
  updates in your name.
* The user sees a short form of the key on the permission card, or "Not signed". Publish the short form that
  `keygen` prints where your users can compare it. The card does not show `authors`, because anybody can
  write a name there.
* The version of a signed package is `MAJOR.MINOR.PATCH`, for example `1.4.0`. Raise it with each release.

## Data and updates

`state` and `$data` belong to the id and to the source: one folder, one key, or one package file with no
signature.

* An edit of the folder keeps its data and its permissions.
* **An update that is signed with the same key keeps its data and its permissions.** Only a new or a wider
  permission is asked. Your new version must read the `state` that the old one wrote.
* An older version than the one that ran asks the user before it starts. It then gets the data of the newer one.
* **A new version of a package with no signature starts with no data and asks for everything again.** The first
  signed version does too. Tell the user, and give them an export when the data matters.
* A folder and the package made from it do not share data.
