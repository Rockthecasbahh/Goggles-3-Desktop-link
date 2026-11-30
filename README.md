# dji-goggles-link
A standalone software to Mirror a Linux desktop into DJI Goggles 3 over the USB‑C cable, with head tracking — as a single, self‑contained Rust binary that joins the whole stack. 

```
USB-C ──► goggles-link ──► detect goggles (DUML) ──► enable temporary ADB root
                              └─► deploy receiver (natartos, embedded) ──► capture + H.264 + stream
```

The goggles‑side receiver is the unmodified **natartos PR #5** build (aarch64
Android), embedded into this binary and pushed over `adb`. It runs *on the
goggles*, so it is independent of the PC's OS. Nothing on the goggles' `/system`
is touched; the temporary root clears on reboot.

---

## What it does

- **Desktop → goggles over USB‑C**, at 1920×1080, up to 100 fps.
- **Head tracking** — the goggles' pose is forwarded to
  [opentrack](https://github.com/opentrack/opentrack) (UDP) so FPV simulators
  and head‑tracked games follow your head.
- **Automatic setup** — detects the goggles over DUML, switches on a *temporary*
  service (ADB) mode, installs the receiver, and starts the stream. No DJI
  software on the PC, no drivers, no elevation.
- **Hardware encoding** — NVIDIA NVENC, Intel/AMD VA‑API, or a software
  (x264) fallback, chosen automatically.
- **Wayland or X11** — captures a Wayland desktop through the
  xdg‑desktop‑portal ScreenCast interface, or an X11 desktop with `x11grab`.
- **A 100 Hz virtual display** for FPV simulators (see below).
- A small **status window** (Start / Stop), or a terminal mode with `--cli`.

---

## Goggles compatibility

| Model | Device id | Status |
|---|---|---|
| **DJI Goggles 3** | `ZV902` | ✅ Supported — validated end‑to‑end on firmware `01.00.0800`. |
| DJI Goggles Integra | `ZV901` | ⚠️ Detected, but not supported by this build (receiver is Goggles‑3‑specific). |
| DJI Goggles 2 | `ZV900` | ⚠️ Detected, but not supported by this build (receiver is Goggles‑3‑specific). |

**Firmware.** Validated on `01.00.0800`. Other Goggles 3 firmware generally
works too: if the exact SELinux address for a firmware isn't in the known table,
goggles‑link searches for it automatically. If it can't switch SELinux to
permissive, it reports *"this goggles firmware is not supported yet"* instead of
touching anything.

The Goggles 2 / Integra path exists in the upstream project via *goggles‑bridge*
(USB transport), but this port ships only the Goggles 3 (natartos / Eyepiece)
receiver. See `NOTICE` for attribution.

---

## PC requirements

### To run the released build

| | Requirement |
|---|---|
| **OS** | Linux (X11 or Wayland). Tested on Wayland with XWayland. |
| **CPU** | Any 64‑bit x86‑64 CPU. Software encoding needs a reasonably fast CPU. |
| **GPU (recommended)** | NVIDIA (NVENC) or Intel/AMD (VA‑API) for low‑latency 100 fps. |
| **RAM** | ~100 MB for the app; more for the encoder. |
| **Port** | A USB‑C port with data lines (the goggles connect over USB‑C). |
| **Display** | X11 (`x11grab`) or Wayland + `xdg-desktop-portal` + PipeWire (preinstalled on most desktops). |
| **glibc** | ≥ 2.35 for the CI‑built release. A bundle built on a rolling distro needs that distro's glibc (≥ 2.44). |
| **Access** | A udev rule so a normal user can open the goggles (see below). |

No other software is required: the release bundles `ffmpeg`, `adb`,
`gst-launch-1.0` (+ plugins) and `Xorg` (+ the dummy driver) under `lib/`.

### To build from source

- Linux, **Rust 1.79+**, `libusb-1.0` (dev headers).
- For packaging: `ffmpeg` build deps (`libx264-dev`, `libva-dev`, `libdrm-dev`,
  `libxcb1-dev` + shm/shape/xfixes), `adb`, GStreamer tools, Xorg + the dummy
  driver. See `scripts/package.sh` and the CI workflow.

---

## Install & first run

### 1. One‑time udev setup (non‑root access to the goggles)

```sh
sudo cp udev/99-dji-goggles.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger
```

### 2. Run

Either download a release (tarball or AppImage) or build locally.

Plug the goggles in, switch them on, and press **Start** (the app waits for them
automatically). On Wayland, a one‑time "share your screen" consent appears — tick
*remember* so it won't ask again.

### Self‑check

```sh
./goggles-link --selfcheck     # verify ffmpeg, adb, receiver, USB — no streaming
./goggles-link --cli --source test --frames 300   # synthetic test pattern
```

---

## Usage

```
--cli                run in the terminal instead of the window
--selfcheck          check prerequisites and exit
--source test        stream a synthetic pattern instead of the desktop
--encoder <e>        force nvenc | qsv | vaapi | libx264 (else auto)
--capture <c>        force x11grab | kmsgrab
--fps <n>            0 = automatic (100 GPU / 60 CPU)
--headtrack          forward the goggles' pose to opentrack (UDP 4242)
--display <d>        X11 display to capture (default: $DISPLAY)
--virtual-display    start a 1920×1080 @ 100 Hz headless display (FPV)
--mbit <n>           video bitrate in Mbit/s (default 40)
```

---

## Performance & the 100 Hz virtual display

The goggles' panel runs at 100 Hz, but a 60 Hz monitor caps the compositor's
capture at 60 fps. Two things happen automatically:

- **GPU encoders run at 100 fps** (frames duplicated up from the monitor's rate
  where needed); the software encoder runs at 60 fps, which is what most CPUs
  sustain.
- **`--virtual-display`** starts a headless Xorg `dummy` server at
  1920×1080 @ 100 Hz and captures it at a *real* 100 fps — the right setup for
  FPV simulators:

```sh
sudo pacman -S xorg-server xf86-video-dummy     # one-time (or use the bundled Xorg)
./goggles-link --cli --virtual-display
DISPLAY=:12 ./simulator                          # run the sim fullscreen on it
```

The encoder settings are fixed to what the goggles' VC8000D decoder requires
(no B‑frames, 1 reference frame, forced IDR, constant frame rate), so a
well‑formed stream is more important than raw bitrate.

---

## Safety

Enabling service (ADB) mode is a **temporary root** on the goggles that clears
on reboot. The receiver is written only to `/vendor/natartos/` and `/data` —
never `/system`, which can brick the device. This voids/risks the DJI warranty
and may affect a linked DJI account; you accept that risk by running it.

---

## Build from source

```sh
cargo build --release          # target/release/goggles-link
```

### Self‑contained packaging

```sh
bash scripts/package.sh        # builds dist/goggles-link/ (binary + bundled tools)
bash scripts/make-release.sh   # + tarball and AppImage, checksums
```

`package.sh` builds a **minimal ffmpeg** (only `h264_nvenc` / `h264_vaapi` /
`libx264` + `x11grab`/rawvideo, ~5 MB) instead of the full system ffmpeg, so the
folder is ~63 MB rather than ~265 MB. See `README` notes in `scripts/`.

---

## Licensing & attribution

AGPL‑3.0‑or‑later. This builds on, and ports from:

- [shramko-goggles-link](https://github.com/AndriiShramko/shramko-goggles-link) (AGPL‑3.0)
- [grom-labs/toolya](https://github.com/grom-labs/toolya) (AGPL‑3.0) — DUML ADB‑enable plan, natartos install flow
- [grom-labs/natartos](https://github.com/grom-labs/natartos) PR #5 (AGPL‑3.0) — the on‑goggles receiver
- [Ammaar-Alam/goggles-bridge](https://github.com/Ammaar-Alam/goggles-bridge) (GPL‑3.0) — USB transport structure, Annex‑B handling

See `NOTICE` and `THIRD_PARTY.md`. `ffmpeg` is invoked as a separate program
(mere aggregation under the GPL, not linked into this code). Not affiliated
with DJI.
