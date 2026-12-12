# M1 speed test report

Measured December 12, 2026 on the real 2.1" screen (`chs_5inch.dev1_rom1.89`) with
`displaypush --speed-test`, run twice. The two runs agreed within a few percent.

**Status:** speeds measured. Ron agreed to the recommendation below on December 12, 2026.
He also confirmed that the five test squares, drawn only with partial updates, were in the right
places and colors. Still open: whether the screen can play stored video.

## Speeds

| What is sent | Average time | Slowest | Updates a second |
|---|---|---|---|
| Full picture (full-frame command) | 331 ms | 336 ms | 3.0 |
| 480×480 (partial, 11 strips) | 275 ms | 282 ms | 3.6 |
| 320×320 | 123 ms | 128 ms | 8 |
| 240×240 | 69 ms | 74 ms | 14 |
| 160×160 | 32 ms | 37 ms | 31 |
| 120×120 | 18 ms | 22 ms | 56 |
| 80×80 | 9 ms | 12 ms | 106 |
| 40×40 | 3 ms | 5 ms | 320 |

These are updates the screen accepted and answered. The panel may draw fewer than it accepts;
the screen doesn't report that.

## What it means

- **Partial updates are accepted.** The screen refused none and ignored no status requests. One
  update can hold up to 64 KB, so bigger areas are sent in strips.
- **The limit is the link, about 3 MB a second.** Writing in bigger or smaller pieces made no
  difference (4 KB to 1 MB tried).
- **Full-screen video sent live isn't realistic.** Even with no waiting for replies, a full
  picture needs about 235 ms at that speed, so roughly 4 a second at best.
- **Small moving areas can be smooth**, up to about 160×160 at 30 updates a second.
- **Idle connection is stable:** 10 minutes with one picture, no false disconnects.

## Recommendation

- **Live stats:** send only the parts that change. Do this during M2, since live stats on top of
  an image need it.
- **M4, GIF:** build it. Send only what changes between frames, and skip frames evenly when an
  area is too big to keep up. Show the expected rate before the GIF is used.
- **M5, video:** don't build live full-screen playback. First find out whether the screen can
  play video stored on it. If it can't, choose between a small video window (160×160 at about
  30 a second, 240×240 at about 14) and dropping M5.

## Stored video: not known yet

The MIT source we use documents no command for it, and we don't guess commands. To find out we
need a USB capture (USBPcap with Wireshark) of the screen's original software doing this:

1. Connect to the screen.
2. Upload one short video, about 5 seconds.
3. Play it, let it loop twice, then stop it.

If the original software can't put a video on this screen, the answer is most likely no and no
capture is needed. Keep capture files out of the repo.
