# blocks

Cards, tables, columns and lists, from A2UI display components. Kubiq gives the colours, the fonts and the space.

- `components` (required): a flat list. Each one has an `id` and a `component`. One id is `root`, and the figure starts there.
- `dataModel`: the values that a `{"path": "/a/place"}` reads.

| Component | Fields |
|---|---|
| Text | `text`: Markdown, or a `path`. `variant`: body or caption |
| Icon | `name`: check, close, error, warning, info, star, folder, person, search, settings and more |
| Row, Column | `children`, `justify`, `align` |
| List | `children`, `direction`: vertical or horizontal, `align` |
| Card | `child`: one id |
| Divider | `axis`: horizontal or vertical |

- `children` is a list of ids. To repeat one component for each row of a list, write `{"path": "/rows", "componentId": "row"}`. A path with no `/` at its start is a field of that row.
- `weight` on a child of a Row is its share of the width. Give each cell of a table a weight, and give the cells of one column the same weight.

## Example

```json
{"components": [
  {"id": "root", "component": "Card", "child": "table"},
  {"id": "table", "component": "Column", "children": ["head", "line", "rows"]},
  {"id": "head", "component": "Row", "children": ["h1", "h2", "h3"]},
  {"id": "h1", "component": "Text", "variant": "caption", "text": "Check", "weight": 2},
  {"id": "h2", "component": "Text", "variant": "caption", "text": "Time", "weight": 1},
  {"id": "h3", "component": "Text", "variant": "caption", "text": "Result", "weight": 1},
  {"id": "line", "component": "Divider"},
  {"id": "rows", "component": "List", "children": {"path": "/checks", "componentId": "row"}},
  {"id": "row", "component": "Row", "align": "center", "children": ["name", "time", "result"]},
  {"id": "name", "component": "Text", "text": {"path": "name"}, "weight": 2},
  {"id": "time", "component": "Text", "text": {"path": "time"}, "weight": 1},
  {"id": "result", "component": "Icon", "name": {"path": "icon"}, "weight": 1}],
 "dataModel": {"checks": [
  {"name": "Unit tests", "time": "41 s", "icon": "check"},
  {"name": "Clippy", "time": "18 s", "icon": "check"},
  {"name": "Binary size", "time": "3 s", "icon": "warning"}]}}
```

## Rules

- Display components only. A button, a field, a tab, an image and a function call give an error.
- A link in a text does not open.
- The card shows the title of the figure. Do not repeat it.
- Do not repeat a table that a few lines of Markdown can say. Use blocks for cards, for columns beside each other and for icons.
- The user can copy and save the source, but not a picture.
