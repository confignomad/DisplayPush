# <img src="assets/icon-256.png" alt="" width="40"> DisplayPush

First draft: December 12, 2026

Shows live PC stats on a small round USB screen, in themes you design yourself: CPU, memory and
graphics card readings over your own colors, pictures or video.

![DisplayPush home page with a theme showing CPU and GPU usage and temperatures](assets/home.png)

Works with Turzx 2.1" round USB screens. Not affiliated with or endorsed by the maker.

Written in Rust with [egui](https://github.com/emilk/egui). Windows only. MIT licensed.

## What it does

**Readings**, updated about once a second:

| | Usage | Memory | Temperature |
|---|---|---|---|
| **CPU** | Yes | RAM in use | Optional, see [CPU temperature](#cpu-temperature) |
| **Graphics card** (NVIDIA, AMD or Intel) | Yes | Video memory in use | Yes, if the card shares it |

There's also a clock and the date. Temperatures show in °C or °F. A reading that isn't available shows `--`,
never a made-up or old number.

**Themes**
- 30 built-in themes to use as they are or customize
- A drag-and-drop editor for text, readings, clocks, rings, bars, dial ticks and images, with undo
- Any font installed in Windows, or your own font files
- Colors that fade, or change as a reading rises, such as green to yellow to red
- Your own picture, video (MP4, MOV) or GIF as the background
- Themes to share as a single `.displaypush` file, with a preview before anything is imported

**The screen**
- Sends only the parts of the picture that change, so updates are quick
- Plays video on the screen itself at about 30 pictures a second, with live readings on top
- Brightness, rotation and flip
- Reconnects by itself if the screen drops off
- Keeps running from the tray, and can start with Windows
- Switches off when the PC sleeps or shuts down, and comes back after sleep

![The theme editor with a GPU ring selected](assets/editor.png)

![The Themes page with custom and built-in themes](assets/themes.png)

## Requirements

- Windows 10 or 11, 64-bit
- A 480×480 round screen that shows up in Windows Device Manager under **Ports (COM & LPT)** with
  hardware ID `USB\VID_1D6B&PID_0121` (awake) or `USB\VID_1A86&PID_CA21` (asleep)
- On Windows N editions, Microsoft's free **Media Feature Pack** (Settings > Optional features)

## Download

Get `DisplayPush.exe` from the [latest release](https://github.com/confignomad/DisplayPush/releases/latest).
There's nothing to install:

1. Put it in a folder where it can stay, such as `C:\Apps\DisplayPush`.
2. Start it. Windows may say **Windows protected your PC**, because the app isn't signed yet. Choose
   **More info**, then **Run anyway**. The release page lists the file's SHA-256 if you want to check it.
3. Close other programs that use the screen. Only one can use it at a time.

## Build it yourself

You need [Rust](https://rustup.rs).

1. Close any other program that uses the screen. Only one can use it at a time.
2. Download the source, build it and start the app:
   ```powershell
   git clone https://github.com/confignomad/DisplayPush.git
   cd DisplayPush
   cargo run --release
   ```
3. On **Home**, click **Show on screen**. The theme appears within a few seconds, and the screen
   turns on by itself the next time you open DisplayPush.

The [user guide](docs/user-guide.md) covers the rest: designing themes, video backgrounds, sharing,
starting with Windows and testing the screen.

## CPU temperature

Windows doesn't share the CPU's temperature with apps. Reading it takes a driver, so it's the one
reading that needs something extra. Everything else works without it.

| | PawnIO | HWiNFO |
|---|---|---|
| Processors | AMD Ryzen | AMD and Intel |
| Has to stay open | Nothing | HWiNFO |
| What you install | The PawnIO driver, and a small DisplayPush service | HWiNFO |
| Set up | **Settings** > **Set up**, once | A few steps in HWiNFO |

The steps for both are in the app and in the [user guide](docs/user-guide.md#cpu-temperature-optional).

### Why PawnIO, and not just HWiNFO

DisplayPush started with HWiNFO, and still supports it. HWiNFO is excellent and covers far more
hardware, but it has to stay open all the time just to show one number. Its library, which could be built
into an app, needs a license from its maker, so it can't go into an MIT project. The free version of
HWiNFO is also for non-commercial use only.

[PawnIO](https://pawnio.eu/) is an open-source, signed driver made for this job. With it, nothing has to
stay open, and we didn't have to write a driver of our own, where one bug can crash a PC.

**What it means for your PC:**
- **The driver isn't included.** You install PawnIO from its own site, and only if you want this reading.
  DisplayPush includes just the small signed module that PawnIO needs for AMD processors.
- **PawnIO only accepts administrators,** so a small Windows service reads the temperature. It runs with
  system rights, reads one sensor, shares one number, and takes no input from other programs.
- **DisplayPush itself runs without administrator rights.** Windows asks for permission once, to
  add the service, and again if you remove it.

DisplayPush isn't affiliated with HWiNFO or PawnIO.

## How it was tested

[How DisplayPush was designed and tested](TESTING.md) covers the 80 automatic tests, the hours on a real screen,
the bugs we found and fixed, and what hasn't been tested yet.

## Known limits

- One video per theme, as the background, up to 15 seconds and without sound.
- The PawnIO method is for AMD Ryzen. On Intel, use HWiNFO.
- With more than one graphics card, it shows the one with the most memory.
- The `.exe` isn't code-signed, so Windows may warn about an unknown publisher. Every build
  is made by GitHub from the source here, and its run is under Actions.

Ideas for later: rotate through themes, burn-in protection, weather.

## Credits

- Concept and design by Ron Staples
- Vibe programming by Claude AI
- The screen's command bytes come from
  [usausa/turing-smart-screen](https://github.com/usausa/turing-smart-screen)
  (MIT, © 2021 machi_pon)
- The AMD temperature module comes from
  [PawnIO.Modules](https://github.com/namazso/PawnIO.Modules) by namazso (LGPL-2.1)

## License

[MIT](LICENSE) — free to use, modify and distribute, with attribution and no
warranty.

The module in [assets/pawnio](assets/pawnio) is under the LGPL-2.1, and the libraries DisplayPush uses keep their
own licenses. They're all in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).
