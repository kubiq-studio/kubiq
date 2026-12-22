# chart

Numbers over names, over time, or as parts of a whole.

- `type` (required): bar, line, area, scatter or donut.
- `x` (required): a list of labels or numbers. A scatter chart needs numbers.
- `series` (required): an object from a name to a list of numbers, one for each `x`. At most 6 series. A donut has one series and at most 6 parts.
- `unit`: `"%"`, `"$"`, `"ms"` and so on. It goes on every number.
- `title`, `x_label`, `y_label`: short texts.
- `stacked`: true for bar or area, where the series are parts of a sum.

## Example

```json
{"type": "bar", "unit": "ms", "x": ["Cold", "Warm"],
 "series": {"Before": [840, 310], "After": [420, 95]}}
```

## Rules

- **Never invent data.** Draw only numbers that you measured, read or got from the user.
- If a number is an estimate, say so in the title.
- Use bar to compare names, line for a change over time, scatter for the relation of two numbers, and donut for a few parts of a whole.
- Give all series the same unit. Draw two charts for two units.
- For one or two numbers, write a sentence and no chart.
