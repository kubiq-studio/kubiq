# Make it look finished

## Structure

* Copy the structure of a tool that people know. Navigation left, the main thing centre, details of the
  selection right, logs and output bottom.
* One primary button in a view. The rest are default, `borderless` or `IconButton`.
* Put filters and actions in one `Toolbar` above the thing that they change. Search is first and takes
  the free width. The primary action is last.
* Put destructive actions apart, with `variant="danger"`, behind `ui.confirm`.

## Density

* A table row carries one fact in each column. Give each column but one a `width`. The name column
  has no width and takes the rest.
* Numbers go right (`align: "end"`) and use the `number` kind. Ids and names of machines use `mono`.
* Show a trend beside a number: a `spark` column, or `spark` on `Stat`.
* Use `caption` for units and explanations, `h3` or a `Panel` title for sections.

## Tone

| Tone | Means |
|---|---|
| `success` | Works, done |
| `warning` | Needs a look soon |
| `danger` | Broken, or destroys something |
| `info` | In progress |
| `accent` | Selected or primary |
| `muted` | Off, old, not important |
| `chart-1` to `chart-4` | Series with no meaning of good or bad |

Colour never carries the meaning alone: a red dot has the word "Failed" beside it. If everything is
healthy the screen is almost without colour, so that the one problem is easy to see.

## Words

* Name things as the tool does: "Pods", not "Workload instances".
* Buttons say what they do: "Delete pod", not "OK".
* An empty state says why it is empty and what to do next.
* Short labels survive small windows and translation. Cut the words before you cut the text size.

## Look for these in every picture

* Cut text with no way to read the whole: put it in the details panel too.
* A panel with nothing in it at start: select something by default, or show an `Empty`.
* A chart with one point, or an axis whose labels touch.
* A control that touches the edge, or a row that leaves its panel at 1100 px.
* Text that is hard to read in the other theme. Always look at both.
* Data that contradicts itself: a count in the status line that differs from the list. People see it
  at once and stop trusting the screen.
