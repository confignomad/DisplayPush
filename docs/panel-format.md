# The `.displaypush` file format

Version 2. One file holds one theme and its pictures.

A `.displaypush` file is an ordinary ZIP file:

| Name inside the ZIP | What it is |
|---|---|
| `panel.json` | The theme's settings. Required. |
| `picture-1.jpg`, `picture-2.png`, … | The pictures, if the theme has any. Each is stored once. |

## panel.json

```json
{
  "format": "displaypush-panel",
  "version": 2,
  "name": "My PC",
  "background": "#101820",
  "foreground": "#FFB347",
  "picture": {
    "file": "picture-1.jpg",
    "zoom": 1.2,
    "x": 0.05,
    "y": 0.0,
    "rotate": 15.0,
    "darken": 35
  },
  "items": [
    { "kind": "ticks", "x": 0.0, "y": 0.0, "size": 1.0, "opacity": 100 },
    { "kind": "ring", "source": "cpu", "x": 0.0, "y": 0.0, "size": 0.84, "opacity": 100 },
    { "kind": "value", "source": "ram", "before": "RAM ", "x": 0.0, "y": 0.19, "size": 0.065, "opacity": 78 },
    { "kind": "image", "file": "picture-2.png", "x": 0.2, "y": -0.1, "size": 0.25, "opacity": 100 }
  ]
}
```

| Field | Meaning |
|---|---|
| `format` | Always `displaypush-panel`. Required. |
| `version` | `2`. Required. DisplayPush refuses files with a higher number than it knows. |
| `name` | Shown in the app, cut to 60 characters on import. Required. |
| `background`, `foreground` | Colors as `#RRGGBB`. Required. Items are drawn in the foreground color. |
| `picture` | The background picture. Leave it out for a plain background. |
| `picture.zoom` | 0.2 to 5. At 1, the picture's shorter side fills the screen. |
| `picture.x`, `picture.y` | Distance from the center in screen widths, -2.5 to 2.5. Right and down are positive. |
| `picture.rotate` | Degrees clockwise, -180 to 180. |
| `picture.darken` | Percent, 0 to 90. |
| `items` | What to draw, bottom layer first. At most 100. |

Picture names must be `picture-` with one to three digits, or just `picture`, then `.jpg` or
`.png`. No other name is accepted.

### Items

Every item has:

| Field | Meaning |
|---|---|
| `kind` | One of the kinds below. Required. |
| `x`, `y` | The item's center, measured from the screen's center in screen widths, -0.6 to 0.6. |
| `size` | Letter height for text, otherwise the width, in screen widths. 0.02 to 1.5. Required. |
| `opacity` | Percent, 0 to 100. 100 if left out. |

| `kind` | Draws | Extra fields |
|---|---|---|
| `text` | Fixed words | `text`, up to 60 characters |
| `value` | A reading, such as `42%` | `source`; `before`, words in front, up to 60 characters |
| `time` | The time or date | `style`: `24h`, `12h` or `date` |
| `ring` | A three-quarter ring gauge | `source` |
| `bar` | A bar gauge | `source` |
| `ticks` | 60 marks around the edge | |
| `image` | A picture | `file` |

`source` is `cpu`, `ram` or `cpu_temperature`. Rings and bars are full at 100% or 100 °C.

Numbers outside their range are moved to the nearest allowed value. Fields DisplayPush doesn't
know are ignored.

## What import refuses

- Files over 50 MB, a `panel.json` over 256 KB, or a picture over 50 MB once unpacked
- More than 50 files inside the ZIP, 20 pictures or 100 items
- Kinds of items it doesn't know
- File paths that lead outside the ZIP, such as `../name` or `C:\name`
- Damaged files, and pictures that aren't a PNG or JPG of at most 120 megapixels

Import reads the file in memory. It never unpacks to disk and never runs anything from it.

## Fonts

Version 2 has no fonts: every theme uses the app's own. When themes can choose fonts, a font will
only go in the file if its license allows that. Otherwise the file will hold the font's name and a
fallback.

## Version 1

Version 1 had no `items`. Instead it had a `label` (the text under the percentage) and `show`, with
`cpu_ring`, `cpu_percent`, `cpu_temperature`, `ram`, `clock` and `ticks` as `true` or `false`. Its
picture was called `picture.jpg` or `picture.png`. DisplayPush still reads these files and turns
them into the matching items.

## themes.json

DisplayPush keeps your own themes in `%APPDATA%\DisplayPush\themes.json`. It has the same fields
for each theme, in a list called `themes`, and `"format": "displaypush-themes"`. The pictures are
in the `images` folder next to it. When a new version of the app changes the format, it converts
the list once and keeps the old one, for example as `themes.json.v1.backup`.
