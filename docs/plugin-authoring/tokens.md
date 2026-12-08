# Theme tokens

A UI plugin styles itself with the user's theme through tokens. In CSS a token
`surface.panel` is the custom property `--kk-surface-panel`; panels get them applied to
their document by `connectPanel()`, inline modules inherit them from the page. They change
live when the user switches theme, so never copy their values.

```css
main {
  background: var(--kk-surface-panel, Canvas);
  color: var(--kk-text-primary, CanvasText);
  font: var(--kk-font-size-base, 13px) var(--kk-font-ui, sans-serif);
  border-radius: var(--kk-radius-medium, 6px);
}
.muted { color: var(--kk-text-muted, GrayText); }
```

Give a fallback (system colors such as `Canvas` and `CanvasText` work in both
appearances). Avoid literal colors, radii, font sizes and shadows; respect
`prefers-reduced-motion` and use the `motion.*` tokens. The token list for this SDK
version follows (`name`, `group`, `type`).
