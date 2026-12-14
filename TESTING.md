# How DisplayPush was designed and tested

DisplayPush was designed, directed and tested on real hardware by Ron Staples. The code was written by
Claude AI, working to his decisions. That's often called vibe coding, and it's fair to ask how much
care goes into software made that way. This page shows what was checked, what went wrong, and what
hasn't been tested yet.

- [In short](#in-short)
- [How the work was done](#how-the-work-was-done)
- [How it talks to the screen](#how-it-talks-to-the-screen)
- [What gets tested](#what-gets-tested)
- [Case study: the 3-second lockup](#case-study-the-3-second-lockup)
- [Case study: sleep](#case-study-sleep)
- [Safety choices](#safety-choices)
- [What hasn't been tested](#what-hasnt-been-tested)
- [Check it yourself](#check-it-yourself)

## In short

| | |
|---|---|
| Automatic tests | 80, run by GitHub on every change to the code and every release |
| Tests run by hand | 11 more, 7 of them on the real screen |
| Longest counted run | 4 hours and 5 minutes over three runs: 7,235 updates, no missed replies, no dropped connections |
| Everyday use | More than 10 hours overnight on Ron's PC, with the right time and readings in the morning |
| Worst bug so far | The screen locked up after an hour or two. [Found, explained and fixed](#case-study-the-3-second-lockup) in v0.1.1 |

## How the work was done

- **One milestone at a time.** Each had a written "done when" before it was built, and counted as done
  only after it worked on the real screen. The [roadmap](ROADMAP.md) has them all, with the boxes that
  are still open.
- **Measure first.** Before any animation or video was built, a [speed test](docs/speed-test.md) showed
  that the screen takes about 3 full pictures a second. So DisplayPush sends only the parts that
  change, and videos are stored on the screen, which plays them itself at about 30 pictures a second.
- **Easy to use, not only working.** The app's pages were tried the way a first-time user would, and
  changed when something was hard to find.
- **Never a made-up reading.** If a value isn't available, or is out of date, it shows `--`.

## How it talks to the screen

**DisplayPush doesn't install a USB driver.** The screen shows up in Windows as a serial (COM) port, and
Windows' own driver handles that. What we wrote is the part above it: finding the screen, waking it,
sending pictures and video, checking its answers, and recovering when something goes wrong.

The maker doesn't publish how the screen works, so this came from three places:

- **The basic commands** come from an MIT-licensed project,
  [usausa/turing-smart-screen](https://github.com/usausa/turing-smart-screen), written for a larger screen.
  We worked out the sizes for this one and confirmed them on it.
- **The command numbers for video and switching off** are facts described by
  [turing-smart-screen-python](https://github.com/mathoudebine/turing-smart-screen-python). It's under
  the GPL, so we used the facts and none of its code.
- **The rest was measured on the real screen,** such as its speed, how long it takes to start, and the
  moments when it doesn't listen.

After every update, DisplayPush asks the screen whether it arrived. If the screen refuses it or stops
answering, DisplayPush reconnects and sends the whole picture again.

## What gets tested

### On every change, by GitHub

The 80 automatic tests run on a clean Windows machine. A release is made only if they all pass, and the
download is built there from the source in this repository.

| Area | Examples of what's checked |
|---|---|
| Talking to the screen | Every command has the right bytes, and only the parts that changed are sent |
| Files on the screen | DisplayPush can delete only files it put there itself |
| Theme files | Damaged, unsafe and oversized files are refused with a reason. An exported theme comes back the same |
| Pictures and video | Right colors, right way up, right timing, and small enough for the screen |
| Theme editor | Move, resize, layers, undo and redo, tested with simulated mouse and keys |
| Readings | Out-of-date values are ignored, and missing ones show `--` |
| Settings | They survive a restart. Bad values fall back to safe ones, and older files are backed up before they're converted |
| Sleep and shutdown | Windows' messages reach the part that runs the screen |

### On the real screen, by hand

These need the screen, so GitHub can't run them:

- The full cycle: wake, show, update, pause, stop and switch off
- Photo themes with live readings on top
- Storing and playing videos, switching themes and reconnecting
- A GIF looping for 10 minutes
- 10 minutes idle without a false disconnect
- Running a theme for hours, which fails if the connection drops even once
- Asking the screen questions after different quiet times, to find when it doesn't listen

Ron also tested real sleep, a real restart, his own photos and videos, and the layout on the screen itself.

## Case study: the 3-second lockup

This was the hardest bug so far, and it shows how we work.

**What happened.** The morning after v0.1.0 came out, the clock on Ron's screen had stopped at 00:04. The
video still played, but the screen took no new readings. Restarting the PC didn't help, and neither did
resetting the USB connection. Only switching off the power supply did.

**What it wasn't.** Each idea was tested by itself on the real screen:

| Idea | Test | Result |
|---|---|---|
| The video's loop point | 384 questions while only the video played | All answered |
| Something in the data | 1,986 updates covering every minute of a day | All accepted |
| Another program using the port | More than 5,000 attempts to open it during updates | No effect |
| Windows' USB power saving | Power state checked more than 2,500 times | Never asleep |
| A quiet connection | Questions after 0.2 to 2 seconds of quiet | All answered |

**What gave it away.** A two-hour run of the app's own sending code recorded every message. The screen had missed 823
replies and dropped the connection 98 times, and then it locked up. DisplayPush had been reconnecting so
quickly that nobody noticed. Questions asked after 3 seconds of quiet had done worst, and our
test had stopped at 2, so we tried longer gaps:

| Quiet time before the question | Missed, with a picture | Missed, with a video |
|---|---|---|
| 1 to 2.95 seconds | None | None |
| **3.00 seconds** | **5 of 5** | **5 of 5** |
| 3.05 to 6.00 seconds | None | None |
| **6.05 seconds** | **5 of 5** | **5 of 5** |
| 9.00 seconds | None | None |

**The cause.** About every 3 seconds of quiet, the screen stops listening for a moment, less than a tenth
of a second. DisplayPush checked on the screen every 3 seconds, so it kept hitting that moment.

**The fix.** It now checks every second. The same test, before and after:

| | Checking every 3 seconds | Checking every second (v0.1.1) |
|---|---|---|
| Ran for | 2 hours 4 minutes, then locked up | 2 hours 5 minutes, then ended as planned |
| Missed replies | 823 | 0 |
| Dropped connections | 98 | 0 |

Two more hours followed, one with a still picture and one with a video, and then a night of normal use.

**What we can't prove.** We can't see inside the screen, so we don't know exactly why the missed messages
end in a lockup. We know that without them, it hasn't happened again.

**What we learned.** v0.1.0 was released before its long run. That was a mistake, and the long run is now a
test that anyone can repeat.

## Case study: sleep

The screen keeps its USB power while the PC sleeps. It went on showing old readings, and its connection
was stuck afterward. Our first fix, closing the connection before sleep, looked right but failed on the
real PC. So now DisplayPush switches the screen off completely before sleep, shutdown and Quit, and
starts it again after sleep. Ron confirmed it with a real sleep and a real restart.

## Safety choices

- **No administrator rights.** DisplayPush runs as a normal program. Only the optional CPU temperature
  needs more, and Windows asks first.
- **No driver of our own.** A bug in a driver can crash a PC. For the CPU temperature we use
  [PawnIO](https://pawnio.eu/), an open-source, signed driver that you install yourself, only if you
  want that reading.
- **A small service for that one reading.** It reads one sensor, shares one number and takes no input from
  other programs. It gives up the Windows privileges it doesn't need, and it runs from Program Files, where
  other programs can't replace it without administrator rights.
- **Shared themes aren't trusted.** Size, number of files and every value are checked before anything is
  imported, and nothing in a theme can run.
- **Nothing is sent over the internet.** DisplayPush has no code for it. Its links open in your browser.
- **Licenses checked.** Every library fits the MIT license, and there's no GPL code. See
  [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).

## What hasn't been tested

- **Other hardware.** All the real-screen tests used one 2.1" screen (`chs_5inch.dev1_rom1.89`) on one Windows 11
  PC, with an AMD processor and an NVIDIA graphics card. Windows 10, Intel processors, and AMD and Intel
  graphics cards should work but haven't been tried.
- **A full 24 hours.** The longest run so far is overnight.
- **Unplugging the cable.** The screen used for testing is connected inside the PC. An automatic test covers
  only a small part of this.
- **An outside review.** No independent developer has reviewed the code yet. If you'd like to, please do.

Found a problem, or got it working on other hardware? Please
[open an issue](https://github.com/confignomad/DisplayPush/issues) with your Windows version, your screen's
hardware ID, and what **Home** says under **Screen**.

## Check it yourself

You need [Rust](https://rustup.rs) and the source. The automatic tests don't need a screen:

```powershell
cargo test --release
```

For the long run on a real screen, quit DisplayPush first. Use the name of a theme you made yourself:

```powershell
$env:DP_THEME = "My theme"; $env:DP_MINUTES = "120"; cargo test --release for_hours -- --ignored --nocapture
```

It prints a line every minute. `0 ignored` means that the screen answered everything. The other tests for
the real screen are in the [user guide](docs/user-guide.md#check-the-screen-from-a-terminal).
