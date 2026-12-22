# archify

An Archify document, as a JSON object. It gives full control of a diagram, and it needs a position for each component.

- `schema_version`, `diagram_type`, `meta.title` and `meta.output` (required). `output` is a file name that ends in `.html`, and a figure does not use it. `diagram_type` is architecture, workflow, sequence, dataflow or lifecycle.
- The other fields depend on the type. The server `kubiq-archify` has the schema and a guide: `archify_schema` and `archify_guide`.
- `sources` on a node: `[{"path": "src/lib.rs"}]`. The first file is the one that a click on the node opens.

## Example

```json
{"schema_version": 1, "diagram_type": "sequence",
 "meta": {"title": "A cached report", "output": "report.html", "viewBox": [480, 480], "column_fit": "spread"},
 "participants": [
  {"id": "web", "type": "frontend", "label": "Web"},
  {"id": "api", "type": "backend", "label": "API"},
  {"id": "cache", "type": "database", "label": "Redis"}],
 "messages": [
  {"id": "m1", "from": "web", "to": "api", "y": 180, "label": "GET /report", "variant": "emphasis"},
  {"id": "m2", "from": "api", "to": "cache", "y": 210, "label": "get"},
  {"id": "m3", "from": "cache", "to": "api", "y": 240, "label": "hit", "variant": "return"},
  {"id": "m4", "from": "api", "to": "web", "y": 270, "label": "200 JSON", "variant": "return"}]}
```

## Rules

- Use the format graph first. It computes the positions.
- Use archify for a sequence, workflow, dataflow or lifecycle diagram, or to show an `.archify` file.
- The card shows the title of the figure, and not the title of the document.
