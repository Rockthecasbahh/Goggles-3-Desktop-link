# Goggles 3 Desktop Link (`goggles-link`)

Mirror or extend a **Windows** or **Linux** desktop into **DJI Goggles 3** over USB‑C, with head tracking — packaged as a standalone Rust application with zero external prerequisites required from the user.

```text
PC (Windows or Linux) ──► USB-C (DUML) ──► Enable temporary ADB root
                                       └─► Push natartos receiver ──► Capture + H.264 ──► TCP (port 42420) ──► Goggles 3
                                       ◄── Head Pose & Frame Stats ◄── Opentrack UDP (port 4242)
```

---

## What Runs on the DJI Goggles 3

The goggles‑side receiver is **identical on Windows and Linux**. It is the unmodified **[natartos PR #5](https://github.com/grom-labs/natartos) (`aarch64` Android 28)** build, embedded directly inside the `goggles-link` executable via `include_bytes!()` and deployed automatically over `adb`:

1. **Temporary Service (ADB) Mode via DUML**
   - `goggles-link` sends a short DUML handshake and enable command (`cmd_id 0x64` over bulk interface `MI_04`) to switch the goggles into temporary ADB root mode.
   - This root is **in-memory / temporary** and clears completely when the goggles are powered off or rebooted.
2. **SELinux Permissive Patch (Runtime Only)**
   - Uses `busybox devmem` on `/dev/mem` to clear `selinux_state.enforcing` (via known firmware offsets or an automatic `/proc/iomem` heuristic scan).
   - **Never writes to `/system`** (only `/vendor/natartos/` and `/data/local/tmp`), avoiding bricking risk. If an unknown firmware cannot be matched cleanly, the app aborts safely without modifying anything.
3. **Embedded On-Goggles Receiver Files** (pushed to `/vendor/natartos/`)
   - `natartos_loader.so` — `LD_PRELOAD` mod loader injected into `dji_glasses`
   - `hook_overlay.so` & `hook_menu.so` — display overlay and goggles menu hooks
   - `mod_zuim_eyepiece.so` — Eyepiece H.264 video decoder & head-pose reporter
   - `eyepiece_bridge` — local TCP bridge inside the goggles listening on `127.0.0.1:42420` (forwarded to the PC over `adb forward tcp:42420`)
   - `inject.sh` — `dji_glasses` respawn wrapper with crash guard
4. **Hardware-Decoder Video Stream (VC8000D)**
   - Fixed `1920×1080` H.264 Annex‑B stream (up to `100 fps` on GPU, `60 fps` on CPU software fallback) with Access Unit Delimiters (`AUD`), 1 reference frame, no B‑frames, forced periodic IDRs, and CBR low-latency rate control.

---

## Goggles Compatibility

| Model | Device ID | Status |
|---|---|---|
| **DJI Goggles 3** | `ZV902` | Supported — validated end‑to‑end on firmware `01.00.0800` (auto‑scans SELinux on other firmwares). |
| DJI Goggles Integra | `ZV901` | Detected, unsupported (receiver is Goggles‑3‑specific). |
| DJI Goggles 2 | `ZV900` | Detected, unsupported (receiver is Goggles‑3‑specific). |

---

## Windows Install & Usage Guide

The Windows build is a **single standalone installer (`GogglesLink-Setup.exe`)** with zero additional downloads or manual driver tools required.

### What `GogglesLink-Setup.exe` Bundles
- `goggles-link.exe` — static `libusb-1.0` compiled in + embedded `natartos` receiver + native `egui` GUI
- `lib\ffmpeg.exe` — DXGI Desktop Duplication (`ddagrab`) + `gdigrab`, with `h264_nvenc`, `h264_amf`, `h264_qsv`, and `libx264`
- `lib\adb.exe` (+ `AdbWinApi.dll`, `AdbWinUsbApi.dll`)
- `drivers\vdd\` — signed **Virtual Display Driver (`MttVDD` 25.7.23)** configured for `1920×1080 @ 100 Hz` (installed disabled so no ghost monitor appears until you choose Extend Mode)
- Automatic **Microsoft in-box WinUSB binding** via Win32 SetupAPI when connecting to the goggles (`MI_04` for DUML and `MI_02` for ADB) + `%USERPROFILE%\.android\adb_usb.ini` registration (`0x2CA3`)

### Install & Run (Windows)
1. Download **`GogglesLink-Setup.exe`** from [Releases](https://github.com/Rockthecasbahh/Goggles-3-Desktop-link/releases) and run it (Administrator prompt installs the app and bundled 100 Hz Virtual Display Driver).
2. Power on your **DJI Goggles 3** and connect them to a **USB‑C data port** on your PC.
3. Launch **Goggles Link** from the Start Menu or Desktop:
   - Confirm the top USB status line shows **`● USB: DJI Goggles 3 detected`**.
   - Choose **Mirror Screen** (pick any connected monitor) or **Extend Display (100 Hz Virtual)**.
   - Optionally check **Forward head tracking to Opentrack (UDP 4242)**.
   - Click **▶ Connect to DJI Goggles 3**.
   - On first connection, accept the Windows UAC prompt to bind Microsoft's in-box WinUSB driver to the goggles (and once for `MttVDD` when toggling Extend Mode).

### Windows CLI & Diagnostics
```powershell
goggles-link.exe --selfcheck         # Check ffmpeg, adb, monitors, Virtual Display Driver, and USB
goggles-link.exe --cli               # Terminal mode (Mirror primary monitor)
goggles-link.exe --cli --extend      # Terminal mode with 1920x1080 @ 100 Hz virtual extended monitor
goggles-link.exe --cli --monitor 1   # Mirror secondary monitor
goggles-link.exe --cli --headtrack   # Forward head pose to Opentrack on UDP 4242
```
GUI logs are written to `%LOCALAPPDATA%\Goggles Link\goggles-link.log` (and `%LOCALAPPDATA%\Goggles Link\goggles-link-bind.log` for USB driver binding).

---

## Linux Install & Usage Guide

The Linux release (`GogglesLink-x86_64.AppImage` or `GogglesLink-linux-x86_64.tar.gz`) bundles a minimal `ffmpeg`, `adb`, `gst-launch-1.0` (+ PipeWire plugins), and headless `Xorg` (`dummy_drv.so`) inside the package.

### 1. One‑Time `udev` Rule (Non‑Root USB Access)
```sh
sudo cp udev/99-dji-goggles.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger
```
*(If using the AppImage without cloning the repo, create `/etc/udev/rules.d/99-dji-goggles.rules` allowing `ATTRS{idVendor}=="2ca3"` and `ATTRS{idVendor}=="18d1"` with `MODE="0666"`, `GROUP="plugdev"`.)*

### 2. Run (Linux)
Download `GogglesLink-x86_64.AppImage` (mark executable with `chmod +x`) or extract `GogglesLink-linux-x86_64.tar.gz`:
```sh
./GogglesLink-x86_64.AppImage        # GUI window (press ▶ Start)
./goggles-link --cli                 # Terminal mode
./goggles-link --selfcheck           # Verify ffmpeg, adb, receiver, and USB
```
- **Wayland**: Uses `xdg-desktop-portal` ScreenCast + PipeWire (`gst-launch-1.0` + `ffmpeg`). Tick *"Remember"* on the desktop share prompt.
- **X11**: Uses `x11grab` directly (or `kmsgrab` fallback).
- **100 Hz Virtual Display (FPV Simulators)**:
  ```sh
  ./goggles-link --cli --virtual-display
  DISPLAY=:12 ./your-simulator         # Run fullscreen on the 1920x1080 @ 100 Hz virtual display
  ```

### Linux CLI Options
```text
--cli                run in the terminal instead of the window
--selfcheck          check prerequisites and exit
--source test        stream a synthetic test pattern instead of the desktop
--encoder <e>        nvenc | qsv | vaapi | libx264 (else auto)
--capture <c>        x11grab | kmsgrab
--fps <n>            0 = automatic (100 GPU / 60 CPU)
--headtrack          forward the goggles' pose to opentrack (UDP 4242)
--display <d>        X11 display to capture (default: $DISPLAY)
--virtual-display    start a 1920x1080 @ 100 Hz headless display (FPV)
--mbit <n>           video bitrate in Mbit/s (default 40)
```

---

## Building from Source

### Windows
Requires **Rust 1.79+** (`x86_64-pc-windows-msvc`), MSVC Build Tools, and **Inno Setup 6** (to build `GogglesLink-Setup.exe`):
```powershell
cargo test
.\scripts\package-windows.ps1
```
Outputs: `dist\goggles-link-windows\` and `dist\GogglesLink-Setup.exe`.

### Linux
*(Note: the active `main` branch targets Windows directly; see the Linux packaging scripts under `scripts/` and `.github/workflows/` if building from the Linux branch/release tag.)*

---

## Safety

Enabling service (ADB) mode activates a **temporary root** on the goggles that clears on reboot. The receiver is written only to `/vendor/natartos/` and `/data` — never `/system`. This may void/risk the DJI warranty and may affect a linked DJI account; you accept that risk by running it.

---

## Licensing & Attribution

**AGPL‑3.0‑or‑later**. This builds on and ports from:
- [shramko-goggles-link](https://github.com/AndriiShramko/shramko-goggles-link) (AGPL‑3.0)
- [grom-labs/toolya](https://github.com/grom-labs/toolya) (AGPL‑3.0) — DUML ADB‑enable plan, `natartos` install flow
- [grom-labs/natartos](https://github.com/grom-labs/natartos) PR #5 (AGPL‑3.0) — on‑goggles receiver
- [Ammaar-Alam/goggles-bridge](https://github.com/Ammaar-Alam/goggles-bridge) (GPL‑3.0) — USB transport & Annex‑B handling
- [VirtualDrivers/Virtual-Display-Driver](https://github.com/VirtualDrivers/Virtual-Display-Driver) — signed Windows `MttVDD` Indirect Display Driver

See `LICENSE`, `NOTICE`, and `THIRD_PARTY.md`. `ffmpeg` is invoked as a separate process (mere aggregation under the GPL). Not affiliated with DJI.
