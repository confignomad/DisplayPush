# DisplayPush user guide

- [The screen](#the-screen)
- [Keep the screen running](#keep-the-screen-running)
- [Design your own theme](#design-your-own-theme)
- [Share a theme](#share-a-theme)
- [Graphics card readings](#graphics-card-readings)
- [CPU temperature](#cpu-temperature-optional)
- [Check the screen from a terminal](#check-the-screen-from-a-terminal)

## The screen

These buttons are on **Home**:

| Button | What it does |
|---|---|
| Show on screen | Shows the theme and keeps its readings live |
| Stop | Blanks the screen and releases the COM port. It stays off until you turn it on again |
| Pause | Freezes the readings. A video keeps playing |
| Show once | Sends the theme once and leaves it there |

DisplayPush remembers your settings and the chosen theme. They're saved with your own themes in
`%APPDATA%\DisplayPush` (`settings.txt`, `themes.json` and the `images` folder). To start fresh, close the app and
delete that folder.

To see which COM port the screen uses or test the connection, open **Settings** and look under
**Connected screen**.

## Keep the screen running

Closing the window doesn't stop the screen. DisplayPush moves to the tray by the clock and keeps
sending live readings.

- **Open the window again:** click the DisplayPush icon in the tray, or start DisplayPush again.
  Windows may keep the icon behind the **^** arrow; drag it next to the clock to always see it.
- **Quit:** right-click the icon and pick **Quit**. The screen switches off, so it can't show
  old readings as if they were live. It needs 10 to 15 seconds to start the next time.
- **Quit when the window closes instead:** open **Settings** and click **Quit** under **When I
  close the window**.

### Sleep and shutdown

When the PC sleeps or shuts down, or you quit DisplayPush, the screen switches off. It would otherwise
keep showing old readings, and its USB connection gets stuck if it's on while the PC sleeps. After
sleep, your theme comes back by itself. The screen needs 10 to 15 seconds to start.

**If the screen is stuck:** when DisplayPush says so, the screen needs to lose power for a moment. Unplug it
for 10 seconds. If it's connected inside the PC, shut down, switch off the power supply at the back,
wait 30 seconds and start again.

### Start with Windows

Open **Settings** and click **Start DisplayPush** under **When Windows starts**. After you sign in,
DisplayPush opens in the tray without its window, and your theme comes on if the screen was on when
you last used the app. No administrator rights are needed. It also shows in Task Manager under
**Startup apps**, and switching it off there works too.

Windows starts the `.exe` you turned this on from. If you move it, open it once from its new place
and the setting follows.

Quit DisplayPush before you build it again. Windows can't replace the program while it's running.

## Design your own theme

1. Open **Theme Editor** to change the theme you're using, or click **Edit** on **Home**. A built-in
   theme opens as your own copy. For an empty one, click **+ New theme**.
2. Click **+ Add item** and pick text, a reading, the time or date, a ring, a bar, dial ticks or an
   image. **Clear all** starts from an empty screen.
3. Click an item in the preview or the list to select it. Drag it to move it, and pull its corner
   to resize it. Near the middle it snaps into place; untick **Snap to center** to turn that off.
4. Use the controls to change what the item shows, its exact position, size and opacity.
   **Bring up** and **Send down** change which item is on top.
5. Click **Save**. The theme is selected; click **Show on screen** on **Home** to show it.

| Keys | What they do |
|---|---|
| Arrow keys | Move the selected item one pixel |
| Delete | Delete it |
| Ctrl+D | Duplicate it |
| Ctrl+Z, Ctrl+Y | Undo, redo |

Parts of an item outside the circle don't show on the screen.

DisplayPush asks before it closes or replaces a theme with unsaved changes.

### Fonts, color and alignment

- **Font:** pick one from the list, which shows the fonts installed in Windows. DisplayPush reads them
  from there and doesn't copy them. If you uninstall one, its items use the standard font.
- **Your own font files:** choose **Add font files…** and pick `.ttf` or `.otf` files (up to 30 MB
  each). For a font with a **Bold** switch, pick its regular and bold files together.
- **Color:** click an item, then the color box in its **Color** row. Only that item changes, so a
  clock and a CPU reading can be different. The list next to the box has more choices:
  - **Theme color** follows the box at the top of the editor, which is shared by all such items.
  - **Own color** is just for this item. Use the picker, or type or paste a code such as `#FF8A3D`.
  - **Fade** goes from one color to another along a ring or bar.
  - **Follow the value** changes a reading, ring or bar between three colors at the limits you set,
    such as yellow from 60% and red from 85%.
- **Palettes** recolors the whole theme in one click. Colors that follow a value stay as they are.
- **Align:** what stays put when the text gets longer. With **Left**, `5%` and `100%` start at the
  same spot.

DisplayPush copies the font files you add to `%APPDATA%\DisplayPush\fonts`. To remove one, quit the app and
delete its file there. Exported themes hold only a font's name, because most font licenses don't
allow sharing the file. On a PC without that font, the standard one is used until it's added.

### Background

Open the **Background** tab to pick a color. Tick **Fade to** for a second one, from top to bottom or
from the center out.

To use a picture:

1. In the editor, open the **Background** tab.
2. Click **Choose picture…** and pick a PNG or JPG (up to 100 MB and 120 megapixels), or drop one
   on the window.
3. Drag the picture in the preview to move it. Use **Zoom**, **Rotate** and **Darken** to fit it.
   Darken makes the readings easier to see. **Reset** undoes all the placing.

DisplayPush keeps its own copy, at most 2048 pixels on the longer side, so you can move or delete
the original. The copy leaves out the photo's location and camera details. See-through parts of a
PNG show the theme's background color.

To use a video or GIF:

1. In the **Background** tab, click **Choose video or GIF…** and pick an MP4, MOV or GIF, or drop
   one on the editor.
2. Set **Start** and **Length** (up to 15 seconds). The preview plays that part. Large files are
   fine: DisplayPush shrinks the part to fit the screen, which has room for about 1 MB of video.
   Shorter parts look sharper.
3. Click **Use this part**.
4. Drag, **Zoom**, **Rotate** and **Darken** work the same as for a picture. Click **Save**.

The first time a video is shown, DisplayPush prepares it and stores it on the screen, which takes
5 to 20 seconds. The screen then loops it by itself at 30 pictures a second, and only the readings
are sent.

There's no sound. DisplayPush keeps only the part you chose, so you can move or delete the original.
Windows does the reading: if it says it can't read a video, it needs a codec your PC doesn't have.
iPhones often record in HEVC; set **Camera > Formats** to **Most Compatible** for H.264, or convert
the file first.

## Share a theme

- **Export:** in **Themes**, click **Export** on any theme and choose where to save it. The
  `.displaypush` file holds the theme with its pictures and video.
- **Import:** click **Import…** in **Themes**, or drop a `.displaypush` file on the window.
  You see a preview first. If you already have a theme with that name, you choose whether to keep
  both or replace yours.

A file that is damaged, too big or unsafe is refused, and the app says why. The format is described
in [panel-format.md](panel-format.md).

Themes saved by earlier versions are converted once, the first time a newer version starts. The old
list stays next to the new one, with `.backup` on its name.

## Graphics card readings

In the editor, click **+ Add item** and pick **GPU usage**, **GPU memory** or **GPU temperature**. Rings and bars can
show them too. They come straight from Windows, the same sources Task Manager uses, so they need no
other program. GPU memory is the share of the card's own memory in use.

With more than one graphics card, DisplayPush uses the one with the most memory. **Settings** shows
which. A reading your card doesn't share shows `--`.

## CPU temperature (optional)

Windows doesn't share the CPU's temperature, and reading it takes a driver. There are two ways. Without
either one, it shows `--` and everything else works.

### In the background (AMD Ryzen)

Nothing has to stay open.

1. Install the [PawnIO](https://pawnio.eu/) driver.
2. In DisplayPush, open **Settings** and click **Set up** next to **CPU temperature**.
3. Click **Set up** again, then **Yes** when Windows asks.

**What it installs:** a small Windows service, "DisplayPush CPU temperature", in
`C:\Program Files\DisplayPush`. It starts with Windows and runs with the system account's rights, because
PawnIO only accepts those. It reads one sensor, shares one number, and takes no input from other
programs. DisplayPush itself runs without administrator rights.

**To remove it:** open the same window and click **Remove**. Do this before you uninstall PawnIO.

### With HWiNFO (AMD and Intel)

HWiNFO is a separate program that has to stay open. Having it open isn't enough: it only shares a
value after the steps below.

To turn the temperature on (the same steps are in the app, under **How to set it up**):

1. Install [HWiNFO 64](https://www.hwinfo.com/download/) and start it with **Sensors-only** ticked.
   If it's open already, click **Sensors**.
2. Open the sensor settings and go to the **HWiNFO Gadget** tab.
3. Tick **Enable reporting to Gadget**.
4. Scroll down the list, past the core rows, and click the CPU temperature: **CPU (Tctl/Tdie)** on
   AMD, **CPU Package** on Intel. Pick the temperature, not the power.
5. Tick **Report value in Gadget** for that one entry, then click **OK**. The box is gray until you
   click a row.

Keep HWiNFO running; you can minimize it. About 15 seconds after it closes, the temperature goes
back to `--`, so you never see an old reading. For °F, click **°F** in **Settings**, or
on a temperature item in the Theme Editor. It applies to all themes.

## Check the screen from a terminal

Run these from the project folder:

| Command | What to expect |
|---|---|
| `cargo run --release -- --probe` | `RESULT: OK` with the COM port. The picture doesn't change. |
| `cargo run --release -- --test-red` | The whole screen turns red. |
| `cargo run --release -- --test-pattern` | Red and green on top, blue and yellow below, white bar from the center to the top. |
| `cargo run --release -- --test-image "C:\path\to\photo.jpg"` | Your PNG or JPG fills the screen, cropped to a centered square. |
| `cargo run --release -- --speed-test` | Prints update speeds for about a minute, then shows five colored squares. Results: [speed-test.md](speed-test.md). |

To run the full cycle on a connected screen (about 20 seconds):
```powershell
cargo test --release drives -- --ignored --nocapture
```

To check live readings over a picture (90 seconds):
```powershell
cargo test --release photo -- --ignored --nocapture
```

To check videos: storing, switching themes, Stop and restart (about a minute):
```powershell
cargo test --release plays_video -- --ignored --nocapture
```

To check that a GIF loops without stopping (10 minutes):
```powershell
cargo test --release gif_for -- --ignored --nocapture
```

To check that it stays connected while idle (10 minutes):
```powershell
cargo test --release idle -- --ignored --nocapture
```
