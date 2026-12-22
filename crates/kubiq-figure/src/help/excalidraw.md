# excalidraw

An Excalidraw scene: free boxes, text and arrows at positions that you choose. Use graph first. It computes the positions.

- `elements` (required): the list of shapes, from the back to the front.
- `appState.viewBackgroundColor`: the ground. It is white if you do not give it.

Each element has a `type`, an `id`, `x` and `y`. The colours are `strokeColor` and `backgroundColor`, and `strokeWidth`, `strokeStyle` (solid, dashed or dotted), `opacity` (0 to 100) and `angle` (radians) also apply.

- `rectangle`, `ellipse` and `diamond` need `width` and `height`. `"roundness": {"type": 3}` gives round corners.
- `text` needs `text`. Give also `fontSize`, `width`, `height`, `textAlign` and `verticalAlign`.
- `line` and `arrow` need `points`, a list of `[dx, dy]` from `x` and `y`. An arrow points to its last point.

## Example

```json
{"type": "excalidraw", "version": 2, "elements": [
  {"type": "rectangle", "id": "box", "x": 0, "y": 0, "width": 180, "height": 70, "strokeColor": "#1971c2", "backgroundColor": "#d0ebff", "roundness": {"type": 3}},
  {"type": "text", "id": "box-text", "containerId": "box", "x": 0, "y": 22, "width": 180, "height": 25, "fontSize": 18, "textAlign": "center", "verticalAlign": "middle", "text": "Interface"},
  {"type": "ellipse", "id": "bus", "x": 320, "y": 0, "width": 160, "height": 70, "strokeColor": "#2f9e44", "backgroundColor": "#d3f9d8"},
  {"type": "text", "id": "bus-text", "containerId": "bus", "x": 320, "y": 22, "width": 160, "height": 25, "fontSize": 18, "textAlign": "center", "verticalAlign": "middle", "text": "Bus"},
  {"type": "arrow", "id": "sends", "x": 188, "y": 35, "width": 124, "height": 0, "points": [[0, 0], [124, 0]], "strokeColor": "#495057"},
  {"type": "text", "id": "sends-text", "x": 212, "y": 8, "width": 76, "height": 20, "fontSize": 14, "textAlign": "center", "text": "messages"}]}
```

## Rules

- Text does not wrap and does not turn. Break a long line with `\n`.
- A text in a shape is an element of its own, with the `containerId` of the shape. A `label` in a shape is not drawn.
- The picture has its own ground in both themes, so choose colours for that ground.
- An embedded image shows as an empty box.
