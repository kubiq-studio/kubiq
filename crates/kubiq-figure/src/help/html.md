# html

One page of HTML and CSS, drawn as a still picture 720 wide. It costs the most tokens. Use it only for a layout that
no other format can show.

## Example

```html
<style>
  .row { display: grid; grid-template-columns: repeat(2, 1fr); gap: 12px }
  .card { background: var(--surface); border: 1px solid var(--border); border-radius: 8px; padding: 12px }
  .big { font-size: 24px; font-weight: 700; color: var(--accent) }
</style>
<div class="row">
  <div class="card">Builds<div class="big">128</div></div>
  <div class="card">Failures<div class="big">3</div></div>
</div>
```

## Rules

- Take the colours from the theme: `--bg`, `--surface`, `--border`, `--text`, `--muted`, `--accent`, `--accent-soft`,
  `--success`, `--warning`, `--danger`, and `--c1` to `--c8` for series. The ground can be light or dark.
- Use flex, grid, tables, borders, gradients and shadows. The fonts are `sans-serif`, `serif` and `monospace`.
- Nothing runs and nothing loads. Scripts, event handlers, addresses, `@import`, `<link>`, `<iframe>`, `<svg>` and
  form controls are refused. An image is a `data:` PNG or JPEG.
- Write each CSS rule by itself. A rule inside another rule is refused.
- The limits are 64 KB, 2000 elements and a height of 4200. What is wider than 720 is cut.
