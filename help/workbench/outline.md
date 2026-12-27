---
id: workbench-outline
title: The outline
summary: The Outline panel — the functions, types or headings of the open file, and jumping to one.
keywords: [outline, symbols, headings, table of contents, functions, definitions, navigate]
context: [panel.kubiq.outline]
order: 70
status: current
related: [workbench-editor, workbench-panels, workbench-bookmarks]
---

The Outline panel lists the definitions in the file you have open, in the order they appear: the
functions, types and constants of a source file, or the headings of a Markdown file. Click a row and
the [editor](workbench-editor) jumps to that line. It opens in the left region and follows the active
tab.

## The parts

| Part | What it does |
|---|---|
| Filter field | Keeps the rows whose name has your text. `m:` keeps only methods, `k:` only constants, and `@Service` only what has that annotation |
| **Az** | Sorts by name in place of file order |
| **Group by kind** | Puts types, constants, fields, constructors and methods under their own headers |
| **Follow cursor** | Keeps the row of the caret lit and in view |
| **Collapse all** | Folds every row. Click it again to open them |
| Path line | Where the caret is, from the outer class or heading in. Click a part to go there |
| Row | One definition: its visibility, a mark for its kind, its name, its parameters and type, and its line number on the right |
| Visibility | `+` public, `#` protected, `~` package, `−` private |
| Kind mark | `fn` function, `m` method, `new` constructor, `C` class or struct, `E` enum, `R` record, `I` interface or trait, `T` type, `mod` module, `K` constant, `f` field, `!` macro, `p` property, `▶` entry point, `H1` to `H6` heading, `{}` code block, `⊞` table |
| Kind buttons | At the bottom, one for each kind in the file. Click one to hide or show that kind |

An underlined name is static, and a name in italics is abstract. Hover over a row to see its full
signature and annotations.

The panel reads the file as you edit it and refreshes a moment after you stop typing. It understands
Rust, Python, JavaScript, TypeScript, Go, Java, C, C#, Swift and Markdown.

Open it with **⌘⇧O**, which also works with the caret in a field. Closing the panel's tab removes it,
and the same key brings it back.

## What you can do here

- Right-click a row and choose **Find occurrences** to see where the name is used.
- Move around a long file in the editor: [The editor](workbench-editor).
- Save a line you will come back to: [Bookmarks](workbench-bookmarks).
- Find a word across the project instead: [Search](workbench-search).
- Move the panel to the right or bottom: [Split and move panes](how-to-split-and-move-panes).

## When something goes wrong

- The panel says `No file open.`: open a file, and the list fills.
- No row matches your filter: click **Clear filter**.
- It says `No outline for this file type.`: the file's language is not one the outline reads.
- It says `No definitions in this file.`: the file is one of those languages but has nothing to list.
- `No definitions in this file.` for a very large file: the outline skips files over 512 KB.
- A long file shows only part of its definitions: the list stops at 2000.
