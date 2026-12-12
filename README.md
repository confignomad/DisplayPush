# DisplayPush

Shows live PC stats on a small round USB screen, in themes you can design yourself.

Works with Turzx 2.1" round USB screens. Not affiliated with or endorsed by the maker.

![DisplayPush home page](assets/home.png)

## What it does

- Shows CPU usage, RAM usage, CPU temperature and a clock, updated about once a second
- 30 built-in themes, plus a layout editor: add, drag, resize and layer text, readings, clocks,
  rings, bars and images
- Your own PNG or JPG picture behind the readings
- Share themes as `.displaypush` files, with a preview before anything is imported
- Sends only the parts of the picture that change
- Sets the screen's brightness, and rotates or flips the picture
- Reconnects by itself if the screen drops off
- Shows `--` when a reading isn't available

## Requirements

- Windows 10 or 11
- A 480×480 round screen that shows up in Device Manager under **Ports (COM & LPT)** with
  hardware ID `USB\VID_1D6B&PID_0121` (awake) or `USB\VID_1A86&PID_CA21` (asleep)
- [Rust](https://rustup.rs), to build it

## Build and run

1. Close any other program that uses the screen. Only one can hold the COM port.
2. Build and start the app from this folder:
   ```powershell
   cargo run --release
   ```
3. On **Home**, click **Start**. The theme appears on the screen within a few seconds.

| Button | What it does |
|---|---|
| Start | Keeps the screen updated |
| Upload | Sends the theme once and leaves it there |
| Pause | Freezes the picture |
| Stop | Blanks the screen and releases the COM port |

DisplayPush remembers your settings and the chosen theme. They're saved with your own themes in
`%APPDATA%\DisplayPush` (`settings.txt`, `themes.json` and the `images` folder). To start fresh, close the app and
delete that folder.

## Keep the screen running

Closing the window doesn't stop the screen. DisplayPush moves to the tray by the clock and keeps
sending live readings.

- **Open the window again:** click the DisplayPush icon in the tray, or start DisplayPush again.
  Windows may keep the icon behind the **^** arrow; drag it next to the clock to always see it.
- **Quit:** right-click the icon and pick **Quit**. The screen goes black, so it can't show old
  readings as if they were live.
- **Quit when the window closes instead:** open **Settings** and click **Quit** under **When I
  close the window**.

Quit DisplayPush before you build it again. Windows can't replace the program while it's running.

## Design your own theme

1. Open **Theme Editor** for a new theme. To change one of yours, click **Edit** on it in
   **Theme Shop**. To start from a built-in theme, click **Copy**.
2. Click **+ Add item** and pick text, a reading, the time or date, a ring, a bar, dial ticks or an
   image. **Clear all** starts from an empty screen.
3. Click an item in the preview or the list to select it. Drag it to move it, and pull its corner
   to resize it. Near the middle it snaps into place; untick **Snap to center** to turn that off.
4. Use the controls to change what the item shows, its exact position, size and opacity.
   **Bring up** and **Send down** change which item is on top.
5. Click **Save**. The theme is selected; click **Start** on **Home** to show it.

| Keys | What they do |
|---|---|
| Arrow keys | Move the selected item one pixel |
| Delete | Delete it |
| Ctrl+D | Duplicate it |
| Ctrl+Z, Ctrl+Y | Undo, redo |

Parts of an item outside the circle don't show on the screen.

### Fonts, color and alignment

- **Font:** pick one from the list. Barlow, Bebas Neue, Chakra Petch, DSEG7 Classic, IBM Plex Mono,
  Rajdhani and Share Tech Mono come with the app. DSEG7 looks like a digital clock and is best for
  numbers.
- **Your own font:** choose **Add font files…** and pick `.ttf` or `.otf` files (up to 30 MB each). For a font with a **Bold** switch, pick its regular and bold files together. Windows
  keeps its fonts in `C:\Windows\Fonts`.
- **Color:** each item can have its own. **Theme color** makes it follow the theme again.
- **Align:** what stays put when the text gets longer. With **Left**, `5%` and `100%` start at the
  same spot.

DisplayPush copies added fonts to `%APPDATA%\DisplayPush\fonts`. To remove one, quit the app and
delete its file there. Exported themes hold only a font's name, because most font licenses don't
allow sharing the file. On a PC without that font, the standard one is used until it's added.

### Background picture

1. In the editor, open the **Background** tab.
2. Click **Choose picture…** and pick a PNG or JPG (up to 100 MB and 120 megapixels), or drop one
   on the window.
3. Drag the picture in the preview to move it. Use **Zoom**, **Rotate** and **Darken** to fit it.
   Darken makes the readings easier to see. **Reset** undoes all the placing.

DisplayPush keeps its own copy, at most 2048 pixels on the longer side, so you can move or delete
the original. The copy leaves out the photo's location and camera details. See-through parts of a
PNG show the theme's background color.

## Share a theme

- **Export:** in **Theme Shop**, click **Export** on any theme and choose where to save it. The
  `.displaypush` file holds the theme and its pictures.
- **Import:** click **Import…** in **Theme Shop**, or drop a `.displaypush` file on the window.
  You see a preview first. If you already have a theme with that name, you choose whether to keep
  both or replace yours.

A file that is damaged, too big or unsafe is refused, and the app says why. The format is described
in [docs/panel-format.md](docs/panel-format.md).

Themes saved by earlier versions are converted once, the first time a newer version starts. The old
list stays next to the new one, with `.backup` on its name.

## CPU temperature (optional, needs HWiNFO)

DisplayPush works without HWiNFO. Only the CPU temperature needs it, and shows `--` without it.

To turn the temperature on:

1. Install [HWiNFO 64](https://www.hwinfo.com/download/) and start it with **Sensors-only** ticked.
2. Open the sensor settings and go to the **HWiNFO Gadget** tab.
3. Tick **Enable reporting to Gadget**.
4. Select the CPU temperature: **CPU (Tctl/Tdie)** on AMD, **CPU Package** on Intel.
5. Tick **Report value in Gadget** for that one entry, then click **OK**.

Keep HWiNFO running; you can minimize it. About 15 seconds after it closes, the temperature goes
back to `--`, so you never see an old reading. For °F, click **°F** in **Settings**, or
on a temperature item in the Theme Editor. It applies to all themes.

### Why DisplayPush doesn't read the temperature itself

Windows has no dependable CPU temperature for apps to read. Getting it from the processor takes a
low-level driver and administrator rights, and we chose not to write one:

- **Safety:** a bug in a driver can crash the whole PC or open a security hole. That's too much
  risk for one number.
- **Fewer permissions:** DisplayPush runs as a normal app, without administrator rights.
- **Fewer false alarms:** hardware drivers like this can set off antivirus warnings.
- **It's already been done well:** HWiNFO supports a wide range of processors and is kept up to
  date.

HWiNFO is a separate program with its own license. It isn't included with DisplayPush, and the two
projects aren't affiliated. The free version is for non-commercial use only; see
[HWiNFO's site](https://www.hwinfo.com/licenses/) for commercial use.

## Check the screen from a terminal

Run these from this folder:

| Command | What to expect |
|---|---|
| `cargo run --release -- --probe` | `RESULT: OK` with the COM port. The picture doesn't change. |
| `cargo run --release -- --test-red` | The whole screen turns red. |
| `cargo run --release -- --test-pattern` | Red and green on top, blue and yellow below, white bar from the center to the top. |
| `cargo run --release -- --test-image "C:\path\to\photo.jpg"` | Your PNG or JPG fills the screen, cropped to a centered square. |
| `cargo run --release -- --speed-test` | Prints update speeds for about a minute, then shows five colored squares. Results: [docs/speed-test.md](docs/speed-test.md). |

To run the full cycle on a connected screen (about 20 seconds):
```powershell
cargo test --release drives -- --ignored --nocapture
```

To check live readings over a picture (90 seconds):
```powershell
cargo test --release photo -- --ignored --nocapture
```

To check that it stays connected while idle (10 minutes):
```powershell
cargo test --release idle -- --ignored --nocapture
```

## Known limits

- The screen doesn't start by itself: click **Start** each time you open the app.
- Waking a sleeping screen is built in but hasn't been tested much.

Ideas for later: start with Windows, rotate through themes, burn-in
protection, GPU readings, weather.

## Credits

- Concept and design by Ron Staples
- Vibe programming by Claude AI
- The screen's command bytes come from
  [usausa/turing-smart-screen](https://github.com/usausa/turing-smart-screen)
  (MIT, © 2021 machi_pon)

## Font licenses

The included fonts use the SIL Open Font License 1.1, not MIT. Their licenses and sources are in
[`assets/fonts`](assets/fonts/README.md), and on the **About** page in the app.

## License

[MIT](LICENSE) — free to use, modify and distribute, with attribution and no
warranty.

The libraries DisplayPush uses keep their own licenses. Two to know about: `serialport` is
MPL-2.0, and the fonts that come with `egui` are under the Ubuntu Font License (Ubuntu),
the SIL Open Font License (Noto Emoji) and MIT-style licenses (Hack, emoji-icon-font).
