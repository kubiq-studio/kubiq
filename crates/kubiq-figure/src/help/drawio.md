# drawio

A draw.io diagram, as XML text. Use it to show a `.drawio` file, or for a drawing that the user will edit in draw.io. For a new diagram, use graph first. It computes the positions.

- Write one `mxGraphModel` with a `root`, or a whole `mxfile`. A figure shows the first page. The compressed form works.
- The first two cells are always `0` and `1`. Each other cell has `parent="1"`.
- A shape has `vertex="1"` and an `mxGeometry` with `x`, `y`, `width` and `height`.
- An edge has `edge="1"`, and `source` and `target` are ids of shapes.
- `style` is a list of `key=value;`: `rounded`, `ellipse`, `rhombus`, `fillColor`, `strokeColor`, `fontSize`, `dashed`, `endArrow` and so on.

## Example

```xml
<mxGraphModel><root>
  <mxCell id="0"/>
  <mxCell id="1" parent="0"/>
  <mxCell id="ui" value="Interface" style="rounded=1;fillColor=#dae8fc;strokeColor=#6c8ebf;" vertex="1" parent="1">
    <mxGeometry x="0" y="0" width="140" height="60" as="geometry"/>
  </mxCell>
  <mxCell id="host" value="Host" style="rounded=1;fillColor=#d5e8d4;strokeColor=#82b366;" vertex="1" parent="1">
    <mxGeometry x="260" y="0" width="140" height="60" as="geometry"/>
  </mxCell>
  <mxCell id="sends" value="messages" style="endArrow=block;html=1;" edge="1" parent="1" source="ui" target="host">
    <mxGeometry relative="1" as="geometry"/>
  </mxCell>
</root></mxGraphModel>
```

## Rules

- Text does not wrap. Break a long line with `&#10;`, or make the shape wider.
- A shape from a library that Kubiq does not know shows as a dashed box with its label.
- The picture has its own ground in both themes, so choose colours for that ground.
- An embedded image shows as an empty box, and a link to a file or to an address loads nothing.
