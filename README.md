# Goggles 3 Desktop Link (`goggles-link`)

Mirror or extend a **Windows** or **Linux** desktop into **DJI Goggles 3** over USB‑C, with head tracking — packaged as a standalone native Rust application (`egui` / `eframe`) with zero external prerequisites required from the user.

```text
PC (Windows or Linux) ──► USB-C (DUML) ──► Enable temporary ADB root (in-memory)
                                       └─► Push natartos receiver + goggles_splash_proxy
                                       ──► Capture + H.264 (up to 100 fps) ──► TCP :42420 ──► Goggles 3
                                       ◄── Head Pose & Frame Telemetry ◄──── Opentrack UDP :4242
```

---

## Desktop Interface & Quick Connect

| Status & One-Click Connect | Display Mode (Mirror / 100 Hz Extend) |
| :---: | :---: |
| ![Goggles Link Status Tab](docs/images/ui-status.png) | ![Goggles Link Display Tab](docs/images/ui-display.png) |

1. **Plug in & Power On:** Connect your **DJI Goggles 3** via a USB‑C data cable and power them on. Under **HEADSET USB** on the **Status** tab, confirm the headset is detected (**Goggles 3 Connected (USB-C)** or **Service Mode Ready (ADB)**).
2. **Choose Mirror or Extend Screen:** Open the **Display** tab (or click **Change ›**) to pick **Mirror Screen** (stream an existing monitor) or **Extend Screen** (spawn a virtual `1920×1080 @ 100 Hz` second monitor only while connected), and optionally enable **Head Tracking (Opentrack)**.
3. **Toggle On to Connect:** Return to **Status** and flip the **Start Goggles Link** switch (or click the floating bottom-right status badge). Goggles Link enters temporary service mode, displays the animated **CONNECTING** splash inside the goggles, and starts streaming live desktop video.

---

## What's New in the Revamp

### Glassmorphic HUD & System Tray Integration
- **Timed Scenic Slideshow Backdrop:** Full-bleed crossfading photography backdrop (4 embedded Pixabay photos with subtle bottom-right author credits).
- **Left Vertical Navigation Rail:** Clean procedural vector icons for **Status**, **Display**, **Transmission**, and **Settings** with warm-amber active highlights.
- **Responsive Frosted-Glass Cards:** Vertically stacked, wrapping cards inside a scrollable main panel (`520×380` minimum window size) plus a floating bottom-right live status card and quick action badge.
- **Minimize-to-Tray (Windows & Linux):** Minimizing the window tucks Goggles Link into the Windows notification area (`tray-icon`) or Linux `StatusNotifierItem` tray (`ksni`). Click the tray icon to restore or right-click to quit.

### In-Goggles Animated Splash Screens & Auto-Reconnect
- **Instant `CONNECTING` Splash:** As soon as the PC opens the TCP stream (`stream.rs`), Goggles Link immediately feeds an embedded `1920×1080` animated 20 fps easy-ease H.264 stream (`connecting.h264`) while desktop capture and the hardware H.264 encoder warm up.
- **USB-Aware `RECONNECTING` / `DISCONNECTED` Proxy (`goggles_splash_proxy`):** A tiny static `aarch64` loopback proxy runs on the goggles (`127.0.0.1:42421` -> `eyepiece_bridge` `127.0.0.1:42420`). If the PC stream disconnects or the USB‑C cable is unplugged mid-flight/mid-session:
  - **Cable still connected (`UDC` / `android_usb` configured):** Plays the animated orange **RECONNECTING** splash while the PC app automatically recovers via fast-path `adb forward` (without restarting `dji_glasses`).
  - **Cable unplugged:** Switches dynamically to the red **DISCONNECTED** splash, then transitions back to **RECONNECTING** and resumes live video the instant USB‑C is plugged back in.
  - **Clean exit on goggles:** Long-hold the **Back** button on the goggles at any time to exit cleanly back to the DJI menu.

| Connecting (PC Warming Up) | Reconnecting (USB‑C Connected) | Disconnected (USB‑C Unplugged) |
| :---: | :---: | :---: |
| ![Connecting Splash](packaging/splash/connecting.png) | ![Reconnecting Splash](packaging/splash/reconnecting.png) | ![Disconnected Splash](packaging/splash/disconnected.png) |

---

## What Is Injected Into the Goggles & What Remains

Goggles Link is designed to be safe and non-destructive — it **never writes to `/system`** and **never modifies firmware partitions**.

### 1. Temporary / In-Memory Only (Clears Completely on Reboot)
When you start Goggles Link, the following happen in RAM only and vanish as soon as the goggles power off or reboot:
- **Temporary ADB Root via DUML:** Sends a DUML handshake + enable command (`cmd_id 0x64` over bulk interface `MI_04`) to enable temporary USB ADB root until the goggles turn off.
- **Runtime SELinux Permissive Patch:** Uses `busybox devmem` on `/dev/mem` to clear `selinux_state.enforcing` in memory (using known firmware offsets or an automatic read-only `/proc/iomem` scan). If the firmware cannot be matched safely, Goggles Link aborts before writing anything.
- **`LD_PRELOAD` Injection (`dji_glasses`):** `inject.sh` restarts `dji_glasses` with `LD_PRELOAD=/vendor/natartos/natartos_loader.so` in its environment only. After reboot, `dji_glasses` starts completely stock.
- **Active Daemons:** `eyepiece_bridge` (`127.0.0.1:42420`) and `goggles_splash_proxy` (`127.0.0.1:42421`) run only in memory for the current power cycle.

### 2. Files Written on the Goggles (`/vendor/natartos/` & `/data/local/tmp/`)
The goggles-side receiver is the unmodified **[natartos PR #5](https://github.com/grom-labs/natartos) (`aarch64` Android 28)** build plus `goggles_splash_proxy`, embedded into `goggles-link` and pushed over `adb`:

| Path on Goggles | Purpose | Persistence After Reboot |
|---|---|---|
| `/vendor/natartos/natartos_loader.so` | `LD_PRELOAD` mod loader | Remains on `/vendor` (dormant until Goggles Link injects it) |
| `/vendor/natartos/mods/hook_overlay.so` | Display overlay hook | Remains on `/vendor` (dormant after reboot) |
| `/vendor/natartos/mods/hook_menu.so` | Goggles menu / Back-button hook | Remains on `/vendor` (dormant after reboot) |
| `/vendor/natartos/mods/mod_zuim_eyepiece.so` | Eyepiece VC8000D H.264 decoder & head-pose reporter | Remains on `/vendor` (dormant after reboot) |
| `/vendor/natartos/enabled/*.so` | Marker files enabling the 3 mods | Remains on `/vendor` (dormant after reboot) |
| `/vendor/natartos/apps/eyepiece/eyepiece_bridge` | TCP bridge (`127.0.0.1:42420`) | Remains on `/vendor` (not auto-started on boot) |
| `/vendor/natartos/inject.sh` | `dji_glasses` respawn wrapper | Remains on `/vendor` (not auto-started on boot) |
| `/data/local/tmp/goggles_splash_proxy` | USB-aware splash proxy (`127.0.0.1:42421`) | Temporary cache in `/data/local/tmp` (not auto-started on boot) |
| `/data/local/tmp/reconnecting.h264`, `disconnected.h264` | Embedded splash clips (`1920×1080`) | Temporary cache in `/data/local/tmp` |
| `/data/local/tmp/eyepiece.log`, `natartos_inject.log` | Runtime diagnostics logs | Temporary logs in `/data/local/tmp` |

> **Want to remove every pushed file from `/vendor` and `/data/local/tmp/`?** Connect over ADB and run:
> ```sh
> adb shell "mount -o remount,rw /vendor && rm -rf /vendor/natartos /data/local/tmp/goggles_splash_proxy /data/local/tmp/reconnecting.h264 /data/local/tmp/disconnected.h264 /data/local/tmp/eyepiece.* /data/local/tmp/natartos_inject.log"
> ```

### 3. Hardware-Decoder Video Format (VC8000D)
- Fixed `1920×1080` H.264 Annex‑B stream (up to `100 fps` on GPU, `60 fps` on CPU software fallback) with Access Unit Delimiters (`AUD`), 1 reference frame, no B‑frames, forced periodic IDRs, and CBR low-latency rate control.

---

## Goggles Compatibility

| Model | Device ID | Status |
|---|---|---|
| **DJI Goggles 3** | `ZV902` | **Supported** — validated end-to-end on firmware `01.00.0800` (auto-scans SELinux on other firmwares). |
| DJI Goggles Integra | `ZV901` | Detected, unsupported (Eyepiece receiver is Goggles‑3‑specific). |
| DJI Goggles 2 | `ZV900` | Detected, unsupported (Eyepiece receiver is Goggles‑3‑specific). |

---

## Windows Install & Usage Guide

The Windows release is a **single standalone installer (`GogglesLink-Setup.exe`)** with zero external downloads or runtime administrator prompts needed after installation.

### What `GogglesLink-Setup.exe` Bundles & Sets Up Once
- `goggles-link.exe` — static `libusb-1.0` + embedded `natartos` receiver + `goggles_splash_proxy` + glassmorphic `egui` GUI + Windows notification-area tray icon
- `lib\ffmpeg.exe` — DXGI Desktop Duplication (`ddagrab`) + `gdigrab`, with `h264_nvenc`, `h264_amf`, `h264_qsv`, and `libx264`
- `lib\adb.exe` (+ `AdbWinApi.dll`, `AdbWinUsbApi.dll`, `libwinpthread-1.dll`)
- `drivers\vdd\` — signed **Virtual Display Driver (`MttVDD` 25.7.23)** configured for `1920×1080 @ 100 Hz` (`C:\VirtualDisplayDriver\vdd_settings.xml`), with its SignPath certificate imported into `LocalMachine\TrustedPublisher`
- **`GogglesLinkVdd` Plug-and-Play Helper Service** — registered once by the installer; keeps `Root\MttVDD` **disabled while idle** (so Windows Display Settings shows zero ghost monitor), spawns the `1920×1080 @ 100 Hz` virtual monitor **only while DJI Goggles 3 are connected in Extend Screen mode**, and removes it the instant you disconnect, unplug USB‑C, or exit — with **zero UAC prompts**
- `drivers\dji-goggles3-winusb.inf` + automatic WinUSB binding for connected goggles (`--bind-connected-usb`) + `%USERPROFILE%\.android\adb_usb.ini` (`0x2CA3`) registration

### Install & Run (Windows 10 / 11 x64)
1. Download **`GogglesLink-Setup.exe`** from [Releases](https://github.com/Rockthecasbahh/Goggles-3-Desktop-link/releases/tag/v0.1.0) and run it (accept the single installer UAC prompt; tip: plug in & power on your goggles during install if you also want WinUSB pre-bound right away).
2. Connect your **DJI Goggles 3** to a **USB‑C data port** and power them on.
3. Launch **Goggles Link** from the Start Menu or Desktop:
   - Check the **Status** tab: `HEADSET USB` shows **Goggles 3 Connected (USB-C)** or **Service Mode Ready (ADB)**.
   - Open the **Display** tab to choose **Mirror Screen** (pick any monitor) or **Extend Screen** (`1920×1080 @ 100 Hz` virtual second monitor) and optionally enable **Head Tracking (Opentrack)**.
   - Open the **Transmission** tab to pick GPU encoder (`Automatic`, `NVENC`, `AMF`, `QSV`, or `x264`), bitrate (`10–80 Mbps`), and target frame rate.
   - Toggle **Start Goggles Link** on the **Status** tab (or click the floating bottom-right pill).

### Windows CLI & Diagnostics
```powershell
goggles-link.exe --selfcheck         # Check ffmpeg (ddagrab + encoders), adb, monitors, MttVDD, and USB PnP
goggles-link.exe --cli               # Terminal mode (Mirror primary monitor)
goggles-link.exe --cli --extend      # Terminal mode with 1920x1080 @ 100 Hz virtual extended monitor
goggles-link.exe --cli --monitor 1   # Mirror secondary monitor
goggles-link.exe --cli --headtrack   # Forward head pose to Opentrack on UDP 4242
```
GUI logs are written to `%LOCALAPPDATA%\Goggles Link\goggles-link.log` (and `goggles-link-bind.log` / `goggles-link-vdd.log` for setup helpers).

---

## Linux Install & Usage Guide

The Linux release (`GogglesLink-x86_64.AppImage` and `GogglesLink-linux-x86_64.tar.gz`) is built for **GLIBC 2.36+** (Debian 12/13, Ubuntu 24.04 LTS+, Linux Mint 22+, Fedora 38+, Arch, CachyOS, SteamOS, Bazzite) and bundles `ffmpeg`, `adb`, `gst-launch-1.0` (+ PipeWire plugins), and headless `Xorg` (`dummy_drv.so`).

### Desktop Environment Compatibility Matrix (Linux)

| Desktop Environment / Compositor | Session | Mirror Screen Capture | Extend Screen (`1920×1080 @ 100 Hz`) Backend | System Tray Support | Notes |
|---|---|---|---|---|---|
| **GNOME** (Ubuntu 22.04+, Fedora, Debian) | Wayland | PipeWire (`xdg-desktop-portal` ScreenCast) | Direct **Mutter `RecordVirtual`** (zero prompt) or Portal `VIRTUAL` | AppIndicator extension (`ksni` SNI) | Tick *"Remember"* on Mirror Screen portal dialog once. |
| **KDE Plasma 6** (Kubuntu, Fedora KDE, Arch, CachyOS, SteamOS Desktop) | Wayland | PipeWire (`xdg-desktop-portal-kde`) | **Wayland `xdg-desktop-portal` `VIRTUAL`** (saved `restore_token`) | Native (`ksni` SNI) | Tick *"Remember"* once; subsequent sessions reuse token. |
| **Hyprland** | Wayland | PipeWire (`xdg-desktop-portal-hyprland`) | **Native Hyprland headless output** (`hyprctl output create headless`, 100 Hz) | Waybar / SNI tray (`ksni`) | GPU-accelerated, zero root required. |
| **Sway** | Wayland | PipeWire (`xdg-desktop-portal-wlr`) | **Native Sway headless output** (`swaymsg create_output`, 100 Hz) | Waybar / SNI tray (`ksni`) | Native compositor virtual output. |
| **Linux Mint (Cinnamon), XFCE, MATE, i3, KDE/GNOME X11** | X11 | `x11grab` (or `kmsgrab` fallback) | **Linux Kernel `vkms` + `xrandr` (100 Hz)**, fallback **Bundled Headless `Xorg` (`:12`)** | Native SNI / tray (`ksni`) | Zero extra packages; works across all X11 desktops. |

> **Headless Xorg (`:12`) fallback:** On X11 systems without the `vkms` kernel module, Extend Screen launches an isolated `1920×1080 @ 100 Hz` display on `:12`:
> ```sh
> DISPLAY=:12 ./your-fpv-simulator
> ```

### Run (Linux — Zero Manual Setup)
Download `GogglesLink-x86_64.AppImage` (`chmod +x`) or extract `GogglesLink-linux-x86_64.tar.gz`:
```sh
chmod +x GogglesLink-x86_64.AppImage
./GogglesLink-x86_64.AppImage        # Launch GUI window
./GogglesLink-x86_64.AppImage --cli  # Terminal mode
./GogglesLink-x86_64.AppImage --selfcheck
```
On first launch on a clean Linux install, Goggles Link automatically prompts once (via Polkit / `pkexec` or `sudo`) to install `/etc/udev/rules.d/99-dji-goggles.rules` and apply USB permissions immediately — no manual file copying or replugging required. Every subsequent launch opens directly with no prompt.

*(Optional manual udev install: `sudo cp udev/99-dji-goggles.rules /etc/udev/rules.d/ && sudo udevadm control --reload-rules && sudo udevadm trigger`.)*

### Linux CLI Options
```text
--cli                run in the terminal instead of the window
--selfcheck          check prerequisites and exit
--source test        stream a synthetic test pattern instead of the desktop
--encoder <e>        nvenc | qsv | vaapi | libx264 (else auto)
--capture <c>        pipewire | x11grab | kmsgrab
--fps <n>            0 = automatic (100 GPU / 60 CPU)
--headtrack          forward the goggles' pose to opentrack (UDP 4242)
--display <d>        X11 display to capture (default: $DISPLAY)
--extend             create a 1920x1080 @ 100 Hz virtual extended display
--mbit <n>           video bitrate in Mbit/s (default 40)
```

---

## Building from Source

### Windows
Requires **Rust 1.79+** (`x86_64-pc-windows-msvc`), Visual Studio C++ Build Tools, and **Inno Setup 6** (to build `GogglesLink-Setup.exe`):
```powershell
cargo test
powershell -ExecutionPolicy Bypass -File .\scripts\package-windows.ps1
```
Outputs: `dist\goggles-link-windows\` and `dist\GogglesLink-Setup.exe`.

### Linux (LTS AppImage + Tarball via Docker)
Requires Docker (builds inside `rust:1-bookworm` for `GLIBC 2.36+` compatibility):
```sh
bash scripts/build-linux-lts.sh
```
Outputs: `dist/GogglesLink-x86_64.AppImage`, `dist/GogglesLink-linux-x86_64.tar.gz`, and `dist/SHA256SUMS.txt`.

*(If regenerating the embedded H.264 splash clips from `scripts/generate-splashes.py`, Python 3 + `pillow` + `ffmpeg` are required.)*

---

## Safety

Enabling service (ADB) mode activates a **temporary root** on the goggles that clears on reboot. The receiver is written only to `/vendor/natartos/` and `/data/local/tmp/` — never `/system`. This may void/risk the DJI warranty and may affect a linked DJI account; you accept that risk by running it.

---

## Licensing & Attribution

Distributed under **GNU AGPL‑3.0‑or‑later** (see [`LICENSE`](LICENSE)). Full attributions and third-party notices are maintained in [`NOTICE`](NOTICE) and [`THIRD_PARTY.md`](THIRD_PARTY.md):
- [shramko-goggles-link](https://github.com/AndriiShramko/shramko-goggles-link) (AGPL‑3.0‑or‑later)
- [grom-labs/toolya](https://github.com/grom-labs/toolya) (AGPL‑3.0) — DUML ADB‑enable plan
- [grom-labs/natartos](https://github.com/grom-labs/natartos) PR #5 (AGPL‑3.0) — on‑goggles Eyepiece receiver
- `goggles_splash_proxy` ([scripts/goggles_splash_proxy.c](scripts/goggles_splash_proxy.c), AGPL‑3.0‑or‑later)
- [Ammaar-Alam/goggles-bridge](https://github.com/Ammaar-Alam/goggles-bridge) (GPL‑3.0) — USB transport & Annex‑B handling
- [VirtualDrivers/Virtual-Display-Driver](https://github.com/VirtualDrivers/Virtual-Display-Driver) (`MttVDD`, MIT) & [nefarius/nefcon](https://github.com/nefarius/nefcon) (MIT)
- Background photography by Kiril Dobrev, Roberto Lee Cortes (Lenzatic), LAL23, and Yunuscan Zeybek (Pixabay Content License); Barlow/DIN typography (SIL OFL 1.1).

`ffmpeg` (and `gst-launch-1.0` / `Xorg` on Linux) are invoked strictly as separate processes (mere aggregation under the GPL). Not affiliated with DJI.
