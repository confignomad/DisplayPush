# M1 speed test report

Measured December 12, 2026 on the real 2.1" screen (`chs_5inch.dev1_rom1.89`) with
`displaypush --speed-test`, run twice. The two runs agreed within a few percent.

**Status:** speeds measured. Ron agreed to the recommendation below on December 12, 2026.
He also confirmed that the five test squares, drawn only with partial updates, were in the right
places and colors. The screen can also play stored video; see the last section.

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

## Stored video: yes

Tested December 12, 2026 on the same screen with `displaypush --video-test clip.mp4`. The test
stores a clip, plays it with an overlay on top, then removes it.

| Test | Result |
|---|---|
| Store a 73 KB clip (480×480, 30 a second, H.264 Main, 2 seconds) | 1.5 s, including checks |
| Video alone | 29.8 pictures a second |
| Video with a still overlay | 29.8 pictures a second |
| Video with 40 overlay updates | 29.9 pictures a second, slowest update 21 ms |
| Storage after the test | Empty, as before |

The rates are the screen's own count. Not checked yet: how it looks to the eye, and clips near the
size limit.

Good to know:

- The clip was made with the H.264 encoder in Windows. No FFmpeg is needed.
- Others report that the folder holds about 1.2 MB, and that a bigger file is cut short without an
  error. DisplayPush allows 1.1 MB in total and checks the size after storing.
- DisplayPush only deletes files whose names start with `displaypush-`.
- The command facts come from two open pull requests (348 and 1150) of
  mathoudebine/turing-smart-screen-python, which is GPL-3.0. Only the facts were used, not the code.
