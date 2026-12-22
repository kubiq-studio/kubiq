# svg

A free drawing as SVG text, for what no other format can draw.

## Example

```svg
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 80">
  <rect x="10" y="20" width="80" height="40" rx="6" fill="none" stroke="#0891b2"/>
  <text x="50" y="44" text-anchor="middle" font-size="12" fill="#0891b2">Cache</text>
</svg>
```

## Rules

- Write a `viewBox` at most 720 wide, and text of 11 or more.
- Use shapes, paths, text, gradients and local markers. Scripts, images, styles and links are refused.
- The ground can be light or dark. Use colours of middle lightness, and no black and no white.
- The limits are 64 KB and 2000 elements.
