# Windows Rebuild & Handoff Guide — Goggles Link

This guide documents everything added during the Linux update and provides step-by-step instructions to rebuild **`GogglesLink-Setup.exe`** on Windows with full feature parity once this project folder is copied over.

---

## 1. What Is Already Cross-Platform & Ready on Windows

All source files in `src/` were kept cleanly dual-platform (`#[cfg(target_os = "windows")]` + `#[cfg(target_os = "linux")]`). **No porting is needed** for any of the following — they will compile into `goggles-link.exe` immediately on Windows:

| Feature | Where It Lives | Status on Windows |
|---|---|---|
| **Glassmorphic Slideshow GUI** (left vertical icon rail, frosted-dark translucent cards, gold active highlights, floating bottom-right status card, 4 Pixabay backgrounds with bottom-right author credits) | `src/gui.rs`, `packaging/backgrounds/*.jpg` | **Ready** (`image` crate has `png` + `jpeg` enabled) |
| **Responsive Vertical Card Layout** (`Layout::top_down` columns, full-width wrapping cards, vertical `ScrollArea`, collapses right card below `680 px`) | `src/gui.rs` | **Ready** |
| **Renamed `Extend Screen`** (triggers Windows 100 Hz `MttVDD` virtual display) | `src/gui.rs`, `src/virtual_display.rs` | **Ready** |
| **In-Goggles Connecting Splash** (`1920×1080` animated 20 fps H.264 easy-ease orange loader + frosted glass + Barlow DIN-style font, sent immediately on TCP connect) | `packaging/splash/connecting.h264`, `src/stream.rs` | **Ready** (embedded via `include_bytes!`) |
| **In-Goggles USB-Aware Reconnecting / Disconnected Splash + Local Proxy** (static `aarch64` `goggles_splash_proxy` + `reconnecting.h264` + `disconnected.h264` pushed to `/data/local/tmp/` on goggles; plays animated orange `RECONNECTING` when USB-C cable is connected, switches dynamically to red `DISCONNECTED` when USB-C cable is unplugged; hold Back on goggles to exit) | `vendor/goggles-mods/dist/goggles_splash_proxy`, `packaging/splash/reconnecting.h264`, `packaging/splash/disconnected.h264`, `src/deploy.rs`, `src/adb.rs` | **Ready** (pre-compiled `aarch64` binary & `.h264` clips embedded via `include_bytes!`) |
| **Automatic Reconnect & Fast Recovery** (`Status::Reconnecting` in GUI, fast-path `adb forward` recovery without restarting `dji_glasses` if goggles stayed powered on) | `src/main.rs`, `src/deploy.rs`, `src/gui.rs` | **Ready** |
| **Windows WinUSB Auto-Binding & `MttVDD` 100 Hz Extend Mode** | `src/winpnp.rs`, `src/virtual_display.rs`, `drivers/` | **Unchanged & intact** |
| **Minimize-to-Tray Icon** | `src/tray.rs` (currently `#[cfg(target_os = "linux")]` via `ksni`) | **Optional parity step** (see §4 below) |

---

## 2. Prerequisites on Windows

1. **Copy the full project folder** to a local NTFS drive (e.g. `C:\Projects\goggles-link`).
   - Avoid building directly from an exFAT USB/external drive (NTFS is faster and avoids Cargo file-locking quirks).
2. **Rust toolchain (`x86_64-pc-windows-msvc`):**
   - Install via [rustup.rs](https://rustup.rs) (Rust 1.79+ / stable).
   - Ensure **Visual Studio Build Tools** ("Desktop development with C++") is installed.
3. **Inno Setup 6** (for building `dist\GogglesLink-Setup.exe`):
   - Install via `winget install JRSoftware.InnoSetup` (or `choco install innosetup -y`).
4. **Optional (only if regenerating splash screens):**
   - Python 3 + `pip install pillow` + `ffmpeg` on `PATH`, then run `python scripts\generate-splashes.py`.
   - Note: `packaging\splash\connecting.h264`, `packaging\splash\disconnected.h264`, and `vendor\goggles-mods\dist\goggles_splash_proxy` are **already generated and committed in the folder**, so you do **not** need to regenerate them unless you edit the splash artwork or C proxy.

---

## 3. Step-by-Step Windows Build & Packaging

Open **PowerShell** in the project root folder:

```powershell
# 1. Verify compilation & run all 14 unit tests on Windows
cargo test

# 2. Build release binary, stage ffmpeg/adb/MttVDD drivers, and compile GogglesLink-Setup.exe
.\scripts\package-windows.ps1
```

What `.\scripts\package-windows.ps1` does automatically:
- Runs `cargo build --release` (`target\release\goggles-link.exe` with embedded icon via `build.rs`).
- Stages `dist\goggles-link-windows\` with `goggles-link.exe`, `lib\ffmpeg.exe`, `lib\adb.exe` (+ DLLs), and `drivers\vdd\` (reusing cached copies in `target\win-deps\` if present).
- Compiles `packaging\windows\goggles-link.iss` with Inno Setup into `dist\GogglesLink-Setup.exe`.

### Update `dist\SHA256SUMS.txt` After Rebuilding

```powershell
Set-Location dist
$files = @("GogglesLink-Setup.exe", "GogglesLink-x86_64.AppImage", "GogglesLink-linux-x86_64.tar.gz")
$lines = foreach ($f in $files) {
    if (Test-Path $f) {
        $h = (Get-FileHash $f -Algorithm SHA256).Hash.ToLower()
        "$h  $f"
    }
}
$lines | Set-Content -Encoding ascii SHA256SUMS.txt
Get-Content SHA256SUMS.txt
```

---

## 4. Optional: Adding Windows Minimize-to-Tray Parity

On Linux, `src/tray.rs` uses `ksni` (D-Bus `StatusNotifierItem`). To add identical minimize-to-tray behavior on Windows:

1. In `Cargo.toml`, add under `[target.'cfg(target_os = "windows")'.dependencies]`:
   ```toml
   tray-icon = "0.21"
   ```
2. Create a Windows branch in `src/tray.rs` (removing `#![cfg(target_os = "linux")]` and gating Linux vs Windows implementations):
   - Use `tray_icon::TrayIconBuilder` with `packaging/icon/goggles-link-32.png` (`Icon::from_rgba`), a `muda::Menu` (`Show Goggles Link` / `Quit`), and a background listener thread polling `TrayIconEvent::receiver()` and `MenuEvent::receiver()` to set the same `show_requested` / `quit_requested` `Arc<AtomicBool>` flags and call `egui_ctx.request_repaint()`.
3. In `src/main.rs` and `src/gui.rs`, remove `#[cfg(target_os = "linux")]` around `mod tray;` and `handle_tray_events` so Windows uses the exact same `ViewportCommand::Visible(false)` on minimize and `Visible(true) + Minimized(false) + Focus` on restore.

---

## 5. Verification Checklist on Windows

Before shipping `dist\GogglesLink-Setup.exe`:

1. **Self-check:**
   ```powershell
   .\dist\goggles-link-windows\goggles-link.exe --selfcheck
   ```
   Confirm `PASS` for `ffmpeg.exe` (`ddagrab: yes`, `h264_nvenc` / `h264_amf` / `h264_qsv` / `libx264`), `adb.exe`, embedded receiver, monitors, and Virtual Display Driver.
2. **UI Check:**
   - Launch `goggles-link.exe`, verify the 4-photo Pixabay slideshow crossfades smoothly with bottom-right author credits.
   - Verify all 4 tabs (`Status`, `Display`, `Transmission`, `Settings`) stack cards vertically with zero overlap, and scroll vertically when resizing the window down to `520×380`.
3. **Live Goggles 3 Test (Mirror & Extend Screen):**
   - Connect DJI Goggles 3 over USB-C and toggle **Start Goggles Link**.
   - Confirm the **`GOGGLES LINK — CONNECTING`** splash appears briefly in the goggles, followed by live desktop video (`Mirror Screen`) and a `1920×1080 @ 100 Hz` secondary monitor (`Extend Screen`).
4. **Disconnect & Auto-Reconnect Test:**
   - Unplug USB-C mid-stream → verify the goggles immediately show the **`GOGGLES LINK — DISCONNECTED`** splash screen and the app status switches to `Reconnecting...`.
   - Plug USB-C back in → verify the app reconnects automatically and resumes live video without restarting `dji_glasses`.
   - Long-hold **Back** on the goggles while disconnected → verify the goggles exit cleanly back to the DJI menu.

---

## 6. Key Files Reference

- `src/gui.rs` — Glassmorphic slideshow UI, responsive vertical cards, tray integration
- `src/tray.rs` — Linux `StatusNotifierItem` tray icon (`ksni`)
- `src/deploy.rs` — Deploys `natartos` receiver + `goggles_splash_proxy` + `disconnected.h264` + fast reconnect
- `src/stream.rs` — Sends `connecting.h264` immediately on TCP connect + streams live H.264
- `scripts/generate-splashes.py` — Regenerates `packaging/splash/{connecting,disconnected}.h264`
- `scripts/goggles_splash_proxy.c` — Source for `vendor/goggles-mods/dist/goggles_splash_proxy` (static `aarch64`)
- `scripts/package-windows.ps1` — Full Windows build + `GogglesLink-Setup.exe` Inno Setup packager
- `scripts/build-linux-lts.sh` — Full Linux LTS (`GLIBC 2.35`) AppImage + tarball Docker builder
