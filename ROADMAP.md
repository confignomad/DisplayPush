# Roadmap

**Goal:** an independent, modern, MIT-licensed Windows app for designing your own panels
(images, animation, video, live PC stats) and showing them on a 480×480 round USB screen.

**How we work:** one milestone at a time. A milestone is finished only when it passes on the
real screen, is easy to use without instructions, and Ron says OK. After each one, update this file with its status, the test results
and Ron's decisions. New ideas go under "Later" instead of being built straight away.

**Name:** DisplayPush, chosen by Ron on December 12, 2026 (first called DisplayDeck). Checked
that day: free on crates.io, npm, PyPI and NuGet, with no GitHub account and no active product
by that name. The USPTO trademark database hasn't been searched; do that before publishing.

## M0: Clean base (nearly done)

- [x] Themes, live stats, brightness and controls work on the real screen
- [x] Original app's name, values, fonts and theme files removed
- [x] Settings and themes are saved (automated tests pass)
- [x] Settings and themes survive a restart, checked by hand
- [x] A real CPU temperature
- [x] The picture returns after the PC sleeps and wakes (Ron, December 12, 2026)
- [x] Name chosen, and the app renamed
- [x] The screen sits idle for 10 minutes without a false disconnect

**Done when:** every box above is ticked.

## M1: Speed test (done)

Results and recommendation: [docs/speed-test.md](docs/speed-test.md). In short: full pictures run at
3 a second, 240×240 areas at 14 and 160×160 areas at 31.

Ron's decisions, December 12, 2026:

- Live stats: send only the parts that change, built during M2.
- M4 (GIF): build it. Send only what changes, and skip frames evenly when needed.
- M5 (video): no live full-screen video. First find out whether the screen can play stored
  video. If it can't, Ron chooses between a small video window and dropping M5.

Still to check:

- [x] Partial updates land in the right place with the right colors (Ron checked the five squares)
- [x] The screen plays video from its own storage, about 30 pictures a second, with live
      readings on top (tested on the real screen, December 12, 2026)

Find out what the screen can do before building on it.

- Fastest reliable full-frame rate.
- Whether partial updates work on this screen, and how fast at several sizes. The command is documented for a
  similar 800×480 screen in usausa/turing-smart-screen (MIT).
- Whether the screen can play video stored on it. Don't guess undocumented commands; say what
  USB capture is needed.

**Done when:** a short report gives real frame rates and a recommendation, and Ron has picked the approach for M4 and M5.

## M2: Images and panel files (done, December 12, 2026)

Part 1, pictures with live stats:

- [x] PNG and JPG backgrounds with zoom, position, rotate and darken (automated tests pass)
- [x] Only the parts that change are sent: 87 of 88 updates in a 90-second test on the real screen
- [x] Ron loads a photo, places it, saves it, and it's still there after a restart

Part 2, panel files ([format](docs/panel-format.md)):

- [x] Export and import, with a preview and no silent overwriting (automated tests pass)
- [x] Damaged, unsafe, too-new and huge files are refused with a reason (automated tests pass)
- [x] Themes saved by earlier versions are converted once, with a backup (tested on a copy of Ron's)
- [x] Ron exported a theme, deleted it, imported it again, and it came back the same


- PNG (with transparency) and JPG backgrounds with crop, zoom, position and rotate
- Live stats drawn on top of the image, sending only the parts that change
- A `.displaypush` file: a ZIP with versioned, documented JSON plus images. Fonts are embedded
  only if their license allows it; otherwise the font's name plus a fallback.
- Import by file picker or drag and drop, with a preview. Never silently overwrite.
- Treat imported files as untrusted: size limits, reject paths outside the theme folder, run
  nothing from them.
- Convert themes saved by earlier versions once, with a backup

**Done when:**

- A photo can be loaded, positioned, given live stats on top and saved, and the same panel is
  on the screen after a restart.
- A theme can be exported, deleted and imported again, and comes back the same.
- A damaged, unsupported or huge file gives a clear message and doesn't crash the app.

## M3: Layout editor (all parts built, waiting for Ron's last tests)

Part 1, move and resize:

- [x] Items: text, readings, time and date, ring, bar, ticks and image (automated tests pass)
- [x] Add, drag, resize, layer, duplicate, delete, snap to center, undo and redo (tested with
      simulated mouse and keys)
- [x] Earlier themes are converted with a backup, and look the same to within 1 step in 255
- [x] Deleting a theme asks first
- [x] Ron moved and resized items, and the result showed on the screen
- [ ] Ron builds a panel from an empty canvas, and the screen matches the preview

Keeps running in the tray (added by Ron on December 12, 2026):

- [x] Closing the window hides it, and the screen keeps updating (tested on the real screen)
- [x] Opens from the tray or by starting the app again; only one copy runs
- [x] About 1% of one processor core while hidden
- [x] Ron confirmed it: the screen stays live, and Quit closes the app

Part 2, style each item (done):

- [x] Font per item, with the user's own TTF and OTF files
- [x] Bold where the font has it, a color per item, and alignment
- [x] Exported themes hold only the font's name
- [x] Fonts installed in Windows, used in place. The seven built-in fonts were removed by Ron on
      December 12, 2026
- [x] Ron confirmed the fonts look right on the screen

Part 3, gradients, palettes and value colors (done):

- [x] Backgrounds, rings and bars can fade between two colors
- [x] Colors that follow a value, with limits the user sets
- [x] Eight palettes that recolor a whole theme
- [x] Typed color codes, and fonts installed in Windows
- [x] Ron confirmed it

Easier to use (asked for by Ron on December 12, 2026; done):

- [x] A color box on every item
- [x] Asks before unsaved theme changes are lost, also when quitting
- [x] One main button, **Show on screen**, and the screen turns on by itself next time
- [x] Theme Editor opens the current theme, with an **Edit** button on Home
- [x] Themes page (was Theme Shop) marks the theme in use
- [x] Temperature setup steps inside the app
- [x] Device Manager moved into Settings, as **Connected screen**
- [x] Ron confirmed it


- Items: text, clock and date, CPU %, RAM, CPU temperature, ring gauge, bar and image.
  Animation and video items follow in M4 and M5.
- Add, drag, resize, layer, duplicate and delete items on a round canvas
- Snap to center, undo and redo
- Color picker with hex entry and opacity
- Windows fonts and your own TTF/OTF files
- Font size, weight, color and alignment for each item
- Once the basics work: gradients, palettes, and colors that follow a value
  (such as red when the CPU is hot)

**Done when:** a panel can be built from a blank canvas without editing a file, and the screen
matches the preview.

## M4: GIF (built, waiting for Ron's test)

A GIF becomes a short video, so it plays from the screen's own storage like M5.

- [x] Keeps its timing (automated test)
- [x] Loops for 10 minutes on the real screen without stopping (December 12, 2026)
- [ ] Ron tries one of his own


- Original timing and looping, at the rate agreed in M1
- Works as a background, with live stats on top

**Done when:** a GIF loops for 10 minutes with correct timing, or skips frames evenly at the
agreed rate, without freezing or disconnecting.

## M5: MP4 video (done, December 12, 2026)

- [x] Choose a file, pick the part that loops, place it and save (automated tests pass)
- [x] Plays on the real screen with live readings on top; a 15-second clip is stored once
- [x] Still works after switching themes, Stop and restarting the app
- [x] Damaged and unsupported files give a clear message
- [x] Exported themes include the video
- [x] Ron confirmed the test clip looked right
- [x] Ron added one of his own videos, and it works well (December 12, 2026)
- [x] Memory stays level while the preview plays


- H.264, decoded with Windows Media Foundation. No audio, no bundled FFmpeg.
- Trim and loop, with live stats on top
- No live full-screen playback (decided in M1). The video is stored on the screen, which plays it
  by itself. There's room for about 1.1 MB, so it's for short loops.

**Done when:** an H.264 MP4 can be trimmed and looped at the rate agreed in M1, and a damaged or
unsupported file gives a clear message.

## Graphics card readings (asked for by Ron on December 12, 2026)

- [x] GPU usage, memory and temperature from Windows, without HWiNFO or administrator rights
- [x] They match NVIDIA's own tool on Ron's PC
- [x] The temperature steps say what's missing when HWiNFO is open but not sharing
- [ ] Ron adds one to a theme and sees it on the screen

## CPU temperature without HWiNFO (asked for by Ron on December 12, 2026)

- [x] PawnIO reads the temperature on Ron's PC (separate test)
- [x] Background service, with Set up and Remove buttons. HWiNFO still works instead
- [x] Ron set it up, and the temperature shows with HWiNFO closed (December 12, 2026)
- [x] It comes back after a restart, and after sleep
- [ ] Remove takes it all away

## M6: Version 1.0 (no new features)

- [x] Start with Windows, quietly in the tray (December 12, 2026; tested by starting it the way
      Windows does)
- [x] Ron turns it on and restarts the PC
- [x] The screen switches off for sleep, shutdown and Quit, and comes back after sleep (tested on the
      real screen with Windows' sleep message)
- [x] Ron confirmed it with a real sleep (December 12, 2026)
- [x] Ron confirmed it with a real restart (December 12, 2026)
- [x] GitHub builds and tests the .exe, and makes a Release from a version tag
- Installer
- [x] User guide ([docs/user-guide.md](docs/user-guide.md)) and third-party notices
- 24-hour run
- Recovers from sleep and unplugging
- Bug fixes

**Done when:** it installs on a clean PC, runs for 24 hours, and recovers from sleep and from
being unplugged.

## Not in 1.0

Other screen sizes, Mac and Linux, audio, WebM, online theme sharing, plugins, and importing
theme files from other apps.

## Later

- Ideas collected along the way. None yet.

## Always

- MIT license. Check each new dependency's license at its source. No GPL or AGPL, and no code
  copied from GPL projects.
- Never show made-up readings. Show `--` when a value isn't available.
- Easy to find and use, not only working: go through each new screen as a first-time user would.
- Keep the window responsive: decode media and talk to USB in the background.
