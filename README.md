# DisplayPush

Shows live PC stats on a small round USB screen, in themes you can design yourself.

Works with Turzx 2.1" round USB screens. Not affiliated with or endorsed by the maker.

![DisplayPush home page](assets/home.png)

## What it does

- Shows CPU usage, RAM usage, CPU temperature and a clock, updated about once a second
- 30 built-in themes, plus an editor for your own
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

## Use your own picture

1. Open **Theme Editor**. To change a theme you already made, click **Edit** on it in
   **Theme Shop**.
2. Click **Choose picture…** and pick a PNG or JPG (up to 100 MB and 120 megapixels).
3. Drag the picture in the preview to move it. Use **Zoom**, **Rotate** and **Darken** to fit it.
   Darken makes the readings easier to see. **Reset** undoes all the placing.
4. Click **Save**. The theme is selected; click **Start** on **Home** to show it.

DisplayPush keeps its own copy, at most 2048 pixels on the longer side, so you can move or delete
the original. The copy leaves out the photo's location and camera details. See-through parts of a
PNG show the theme's background color.

## Share a theme

- **Export:** in **Theme Shop**, click **Export** on any theme and choose where to save it. The
  `.displaypush` file holds the theme and its picture.
- **Import:** click **Import…** in **Theme Shop**, or drop a `.displaypush` file on the window.
  You see a preview first. If you already have a theme with that name, you choose whether to keep
  both or replace yours.

A file that is damaged, too big or unsafe is refused, and the app says why. The format is described
in [docs/panel-format.md](docs/panel-format.md).

Themes saved by earlier versions are converted once, the first time this version starts. The old
list stays next to the new one as `themes.txt.backup`.

## CPU temperature

Windows has no dependable CPU temperature, so DisplayPush reads it from
[HWiNFO](https://www.hwinfo.com) while HWiNFO is running:

1. Start HWiNFO with **Sensors-only** ticked.
2. Open the sensor settings and go to the **HWiNFO Gadget** tab.
3. Tick **Enable reporting to Gadget**.
4. Select the CPU temperature: **CPU (Tctl/Tdie)** on AMD, **CPU Package** on Intel.
5. Tick **Report value in Gadget** for that one entry, then click **OK**.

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

## License

[MIT](LICENSE) — free to use, modify and distribute, with attribution and no
warranty.

The libraries DisplayPush uses keep their own licenses. Two to know about: `serialport` is
MPL-2.0, and the fonts that come with `egui` are under the Ubuntu Font License (Ubuntu),
the SIL Open Font License (Noto Emoji) and MIT-style licenses (Hack, emoji-icon-font).
