# CPU temperature module

`AMDFamily17.bin` is an unchanged, signed module from
[PawnIO.Modules 0.2.12](https://github.com/namazso/PawnIO.Modules/releases/tag/0.2.12)
(Copyright (C) 2025 namazso). `AMDFamily17.p` is its source. Both are under the LGPL, version 2.1 or
later: see `COPYING`. The rest of what's needed to build it is in that project.

It runs inside the PawnIO driver, which isn't included. DisplayPush only uses it to read the
temperature (`src/cputemp.rs`).
