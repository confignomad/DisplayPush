# The `.displaypush` file format

Version 1. One file holds one theme and its picture.

A `.displaypush` file is an ordinary ZIP file:

| Name inside the ZIP | What it is |
|---|---|
| `panel.json` | The theme's settings. Required. |
| `picture.jpg` or `picture.png` | The background picture. Only there if the theme has one. |

## panel.json

```json
{
  "format": "displaypush-panel",
  "version": 1,
  "name": "My PC",
  "background": "#101820",
  "foreground": "#FFB347",
  "label": "CPU",
  "show": {
    "cpu_ring": true,
    "cpu_percent": true,
    "cpu_temperature": true,
    "ram": false,
    "clock": true,
    "ticks": true
  },
  "picture": {
    "file": "picture.jpg",
    "zoom": 1.2,
    "x": 0.05,
    "y": 0.0,
    "rotate": 15.0,
    "darken": 35
  }
}
```

| Field | Meaning |
|---|---|
| `format` | Always `displaypush-panel`. Required. |
| `version` | `1`. Required. DisplayPush refuses files with a higher number than it knows. |
| `name` | Shown in the app, cut to 60 characters on import. Required. |
| `background`, `foreground` | Colors as `#RRGGBB`. Required. |
| `label` | The text under the percentage, cut to 60 characters on import. |
| `show` | What to draw. Anything left out is off. |
| `picture` | Leave it out for a plain background. |
| `picture.file` | `picture.jpg` or `picture.png`. No other name is accepted. |
| `picture.zoom` | 0.2 to 5. At 1, the picture's shorter side fills the screen. |
| `picture.x`, `picture.y` | Distance from the center in screen widths, -2.5 to 2.5. Right and down are positive. |
| `picture.rotate` | Degrees clockwise, -180 to 180. |
| `picture.darken` | Percent, 0 to 90. |

Numbers outside their range are moved to the nearest allowed value. Fields DisplayPush doesn't
know are ignored.

## What import refuses

- Files over 50 MB, a `panel.json` over 256 KB, or a picture over 50 MB once unpacked
- More than 50 files inside the ZIP
- File paths that lead outside the ZIP, such as `../name` or `C:\name`
- Damaged files, and pictures that aren't a PNG or JPG of at most 120 megapixels

Import reads the file in memory. It never unpacks to disk and never runs anything from it.

## Fonts

Version 1 has no fonts: every theme uses the app's own. When themes can choose fonts, a font will
only go in the file if its license allows that. Otherwise the file will hold the font's name and a
fallback.

## themes.json

DisplayPush keeps your own themes in `%APPDATA%\DisplayPush\themes.json`. It has the same fields
for each theme, in a list called `themes`, and `"format": "displaypush-themes"`. The pictures are
in the `images` folder next to it.
