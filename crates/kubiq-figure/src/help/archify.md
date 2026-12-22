# archify

An Archify document, as a JSON object with `schema_version`, `diagram_type` and `meta`. It gives full control of a diagram, and it needs a position for each component.

## Rules

- Use the format graph first. It computes the positions.
- Use archify for a sequence, workflow, dataflow or lifecycle diagram, or to show an `.archify` file.
- The server `kubiq-archify` has the schema and a guide: `archify_schema` and `archify_guide`.
