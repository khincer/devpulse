# Devpulse visual style

## Reference

The supplied Agent usage screenshot is a single 1280 × 733 raster. It shows a near-black canvas, four equal summary cards, then two rows of data regions with fine rules. Only the pictured state was measured. Font identity, motion, hover, and narrow-screen behavior cannot be inferred from the image.

| Element | Observed in the screenshot |
| --- | --- |
| Canvas and cards | Canvas `#000000`; card fill approximately `#0c0c0c`; selected range control approximately `#242424`. |
| Summary row | Starts around x=28, y=65; cards about 296 × 132 px with 15 px gutters and about 12 px rounding. |
| Type hierarchy | Compact labels around 13 px, figures around 32 px, and subdued helper text around 13 px. Estimates from the raster. |
| Data accents | Gray bars and a gray heatmap; saturated blue highlights a series; rust separates a category. Color is used for information rather than decoration. |
| Section rules | Thin neutral dividers extend beside labels; generous space separates the chart regions from the metric row. |

## Devpulse adaptation

- **Surfaces:** near-black workspace `#080808`, panel `#101010`, low surface `#0c0c0c`, selected surface `#242424`. Use fine `#303030` separators; use `#686868` to outline controls. No gradients or elevation effects.
- **Text:** Segoe UI with system fallback. Use `#f2f2f2` for primary text, `#a3a3a3` for supporting text, and tabular figures for counts. Keep monospace for paths, code, and Git references rather than section labels.
- **Actions:** blue `#8fc4ff` with dark ink `#081321` and a distinct focus outline. Warnings use `#f5bca6` and clear text. No controls or states rely on color alone.
- **Rhythm:** compact navigation and section headings; four metric cells on typical Windows widths, two on narrow widths. Keep existing tap targets, responsive stacking, and keyboard behavior. The snapshot history uses neutral bars: blue with a triangle below marks the one being viewed, and a dot above marks the latest.
- **Scope:** apply only the visual language to existing Devpulse data. Do not import the screenshot's numbers, provider names, charts, or controls.
- **Motion:** two CSS cues in Overview. Snapshot details fade in for 160 ms when a history bar is clicked, and the delivery card is highlighted for 1.2 s when an observed run changes state. A refresh never animates the history. With reduced motion, the fade is removed and the highlight is held without a transition.

## Verification

Measured contrast: primary text on panels 17.00:1, muted text on selected surfaces 6.15:1, primary control label on blue 10.23:1, blue focus outline on selection 8.51:1, and control border on panel 3.41:1. Chromium with test data verified keyboard navigation through all six workspace views and no page overflow from 320 to 1536 px.
