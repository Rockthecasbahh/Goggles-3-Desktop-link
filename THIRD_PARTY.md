# Third-Party Projects, Licenses & Attributions

This repository is licensed under **GNU AGPL-3.0-or-later** (`LICENSE`) and builds on open-source community projects and licensed assets. Authorship and licenses are preserved below.

| Project / Asset | Author | License | Role | Pinned Ref / Version |
|---|---|---|---|---|
| [shramko-goggles-link](https://github.com/AndriiShramko/shramko-goggles-link) | Andrii Shramko | AGPL-3.0-or-later | Base desktop link architecture, DUML & EP implementation | Upstream base |
| [goggles-bridge](https://github.com/Ammaar-Alam/goggles-bridge) | Ammaar-Alam | GPL-3.0 | USB transport & H.264 Annex-B framing foundation | `b307f4d` |
| [toolya](https://github.com/grom-labs/toolya) | grom-labs | AGPL-3.0 | DJI Goggles 3 DUML ADB-enable plan | `62ad6ab` |
| [natartos](https://github.com/grom-labs/natartos) & Eyepiece PR #5 | grom-labs & zuim | AGPL-3.0 | On-goggles `/vendor/natartos` mods, `eyepiece_bridge`, EP protocol | `f51ba1d` |
| `goggles_splash_proxy` (`scripts/goggles_splash_proxy.c`) | Goggles Link contributors | AGPL-3.0-or-later | On-goggles USB-aware Reconnecting / Disconnected splash proxy (`aarch64`) | In-tree source |
| [dji-goggles3-pc-display](https://github.com/suhocki/dji-goggles3-pc-display) | suhocki | MIT | VC8000D H.264 encoder parameter reference (no code bundled) | — |
| [dji_protocol](https://github.com/samuelsadok/dji_protocol) | samuelsadok | Reference only | DJI DUML protocol documentation (no code bundled) | — |
| [Virtual-Display-Driver](https://github.com/VirtualDrivers/Virtual-Display-Driver) (`MttVDD`) | VirtualDrivers | MIT | Signed Windows Indirect Display Driver (`1920×1080 @ 100 Hz` Extend Screen) | `25.7.23` |
| [nefcon](https://github.com/nefarius/nefcon) (`nefconw.exe`) | Nefarius Software Solutions | MIT | Windows root-enumerated device installer for `MttVDD` | `v1.14.0` |
| `packaging/fonts/DIN-*.ttf` (Barlow) | Jeremy Tribby | SIL OFL 1.1 | Splash screen typography (`scripts/generate-splashes.py`) | Bundled |
| `packaging/backgrounds/bg*.jpg` | Kiril Dobrev, Roberto Lee Cortes (Lenzatic), LAL23, Yunuscan Zeybek | Pixabay Content License | Embedded HUD slideshow & splash backgrounds (credited in-app) | Bundled |

## External Tools Invoked as Separate Processes
- **FFmpeg** (`ffmpeg.exe` / bundled Linux `ffmpeg`): Invoked via subprocess for desktop capture and H.264 encoding (mere aggregation under the GPL).
- **Android Platform Tools** (`adb.exe` / `adb`): Invoked via subprocess for `adb push`, `adb shell`, and `adb forward`.
- **GStreamer / PipeWire** (`gst-launch-1.0` on Linux Wayland) & **Xorg dummy driver** (`Xorg` / `dummy_drv.so` on Linux X11 fallback): Invoked via subprocess on Linux.

Not affiliated with, or endorsed by, DJI.
