# Brand

`icon.svg` is the source of truth. Regenerate the app icon and the README image with:

```sh
cargo xtask icon   # writes AppIcon.icns and icon-512.png
```

## Mark

A database: three stacked glass discs, the symbol everyone already knows. The middle disc is lit in the accent gradient. That's the data you're looking at, and it's what makes the mark ours. The tile is opaque deep ink with a soft light rim, so it reads the same on light and dark docks, and the shape stays legible down to 16 px.

## Palette

| Role | Color |
|---|---|
| Ink (tile base) | `#0B0D20` → `#151938` → `#2A2F6B` |
| Accent gradient | `#4FE3C1` teal → `#5AA9FF` blue → `#9B7BFF` violet |
| Glass | white at 7–20% |

The accent gradient is the brand. In the app, the solid accent is the middle blue `#5AA9FF`. Use it only where state matters (selection, focus, the Run action).
