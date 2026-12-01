# PROJECT DOCUMENTATION — DJI Goggles Mirror (`goggles-link`)

> **Single source of truth** for everything built, integrated, and uncovered in this
> repository. Every claim below is verified against the files on disk as of the audit.
> Where a fact could not be confirmed from the workspace or from a commit history, it is
> marked `[Unverified]`.

---

## 1. Executive Summary & System Architecture

### 1.1 Problem Statement & Solution

**Problem.** DJI Goggles 3 (a 1920×1080, 100 Hz FPV headset) has no first-party Linux
desktop-mirroring tool. Mirroring a PC desktop into the goggles requires speaking several
undocumented protocols (DJI's DUML USB protocol to enable a temporary ADB root, the
"Eyepiece" receiver protocol, and a hardware-decoder-compatible H.264 bitstream), plus
packaging a whole grab/encode/stream pipeline with zero dependencies on the user's machine.

**Solution.** `goggles-link` is a single, self-contained Rust binary that joins the entire
stack into one executable. It:

1. Detects the goggles over USB (libusb, DUML protocol).
2. Enables a *temporary* service (ADB) mode on the goggles — a root that clears on reboot.
3. Deploys an unmodified aarch64 Android receiver (natartos PR #5 / Eyepiece) to the
   goggles over `adb`.
4. Captures the desktop (X11 via `x11grab`, or Wayland via `xdg-desktop-portal` +
   PipeWire), encodes H.264 with hardware (NVENC / QSV / VA-API) or software (x264)
   fallback, and streams it over a `adb`-forwarded TCP socket to the goggles.
5. Optionally forwards the goggles' head pose to `opentrack` over UDP.

**Core design philosophy** (from `README.md` and source comments):

- **One binary, no install.** The release bundles `ffmpeg`, `adb`, `gst-launch-1.0`
  (+plugins) and `Xorg` (+dummy driver) under `lib/`, discovered relative to the executable
  (`src/paths.rs`). Nothing needs to be installed beyond a udev rule.
- **Never touch `/system`.** The receiver is written only to `/vendor/natartos/` and
  `/data`; the root is temporary. See "Safety" in `README.md`.
- **Well-formed stream over raw bitrate.** Encoder settings are fixed to what the goggles'
  VC8000D hardware decoder accepts (no B-frames, 1 reference frame, forced IDR, constant
  frame rate) — see `src/encoder.rs`.
- **Graceful, honest failure.** If a firmware's SELinux address is unknown, the app
  searches for it and reports "not supported yet" rather than touching anything.

### 1.2 High-Level Architecture

Data flow (matching the diagram in `README.md`):

```
USB-C ──► goggles-link ──► detect goggles (DUML) ──► enable temporary ADB root
                              └─► deploy receiver (natartos) ──► capture + H.264 + stream
```

Concrete pipeline, in order of execution (`src/main.rs::run`):

```
[1] CLI parse (clap)                        src/main.rs::Cli
[2] (optional) start 100 Hz virtual display src/virtual_display.rs   (Xorg dummy driver)
[3] (Wayland only) xdg-desktop-portal       src/portal.rs            (D-Bus via zbus)
    ScreenCast → PipeWire node serial
[4] wait for goggles + enable ADB           src/usb.rs + src/duml.rs (libusb via rusb)
[5] deploy receiver over adb                src/adb.rs + src/deploy.rs
    (SELinux permissive → push .so + bridge → inject → adb forward tcp:42420)
[6] capture + encode (ffmpeg or gst)        src/encoder.rs
    → split Annex-B access units            src/annexb.rs
    → wrap in Eyepiece protocol             src/ep.rs
    → TCP 127.0.0.1:42420                    src/stream.rs
[7] reverse path: pose + frame stats         src/stream.rs (reader thread)
    → opentrack UDP 4242                     src/opentrack.rs
```

**Process/model boundaries**

| Boundary | Mechanism | Where |
|---|---|---|
| App ↔ goggles (control) | DUML frames over USB bulk (VID `0x2CA3` / PID `0x0020`) | `src/usb.rs`, `src/duml.rs` |
| App ↔ goggles (receiver) | `adb push` / `adb shell` / `adb forward tcp:42420` | `src/adb.rs`, `src/deploy.rs` |
| App ↔ goggles (video/pose) | Eyepiece protocol over TCP on the forwarded port | `src/ep.rs`, `src/stream.rs` |
| App ↔ compositor (Wayland) | `org.freedesktop.portal.ScreenCast` D-Bus | `src/portal.rs` |
| App ↔ ffmpeg/gst (capture+encode) | Child process, stdout pipe (mere aggregation, not linking) | `src/encoder.rs`, `src/stream.rs` |
| App ↔ opentrack | UDP (6 little-endian doubles) on `127.0.0.1:4242` | `src/opentrack.rs` |
| GUI ↔ pipeline | `egui`/`eframe` window, shared `Status` via `Mutex<Status>` | `src/gui.rs`, `src/main.rs` |

**Concurrency model.** The streaming pipeline runs on the main thread; a single reader
thread (`src/stream.rs::reader_loop`) reads the reverse direction (pose/frame stats) from
the TCP socket and writes shared atomic counters (`Stats`) and a `Mutex<Option<Pose>>`. The
GUI spawns the pipeline on a background thread and polls `status()` at 5 Hz (`src/gui.rs`).

### 1.3 Directory Map

```
DJI goggles mirror/
├── Cargo.toml                    # crate manifest; only 6 direct deps (see §4)
├── Cargo.lock                    # 473 resolved packages (verified)
├── .cargo/config.toml            # rpath=$ORIGIN/lib for x86_64-unknown-linux-gnu
├── LICENSE                       # AGPL-3.0 (verbatim)
├── NOTICE                        # attribution + license provenance
├── THIRD_PARTY.md                # upstream projects + pinned commits (Russian text)
├── README.md                     # user-facing manual (single source of usage truth)
├── .gitignore                    # excludes /target, /dist, AppImage tooling, scratch
├── .github/workflows/release.yml # CI: tag-triggered release, ubuntu-22.04
│
├── src/                          # 14 Rust modules (all Produced, see §3)
│   ├── main.rs                   # entry point, CLI, run/selfcheck, reach_service_mode
│   ├── usb.rs                    # libusb transport + DUML enable/detect
│   ├── duml.rs                   # DUML frame/CRC + enable plan (pure, no I/O)
│   ├── adb.rs                    # adb client wrapper (shell/push/forward/devices)
│   ├── deploy.rs                 # natartos receiver deployment + SELinux handling
│   ├── ep.rs                     # Eyepiece wire protocol (PC side)
│   ├── annexb.rs                 # H.264 Annex-B access-unit splitter
│   ├── encoder.rs                # ffmpeg command builder + pipeline probing
│   ├── stream.rs                 # streaming session + reader thread
│   ├── portal.rs                 # xdg-desktop-portal ScreenCast client
│   ├── opentrack.rs              # pose → opentrack UDP
│   ├── paths.rs                  # bundled-tool lookup (<exe>/lib)
│   ├── virtual_display.rs        # 100 Hz headless Xorg display
│   └── gui.rs                    # egui status window
│
├── scripts/                      # build & release automation (all Produced)
│   ├── package.sh                # assemble self-contained dist/goggles-link/
│   ├── build-minimal-ffmpeg.sh   # slim ffmpeg 9.1 (NVENC/VA-API/x264 + x11grab)
│   ├── make-appimage.sh          # AppImage from dist/goggles-link
│   └── make-release.sh           # package + AppImage + tarball + checksums
│
├── udev/99-dji-goggles.rules     # non-root access to VID 2CA3 / PID 0020 (+ 18d1)
├── packaging/                    # AppImage assets + README.txt (mirrors README.md)
│   ├── appdir/                   # generated AppDir (AppRun, .desktop, bin/, icon)
│   ├── icon/                     # 16/32/64/128/256 + master PNG icons
│   └── appimagetool-x86_64.AppImage  # downloaded tool (gitignored, present on disk)
│
├── vendor/goggles-mods/dist/     # SOURCED: unmodified natartos PR #5 aarch64 binaries
│   ├── natartos_loader.so        #   (embedded into the binary via include_bytes!)
│   ├── hook_overlay.so
│   ├── hook_menu.so
│   ├── mod_zuim_eyepiece.so
│   ├── eyepiece_bridge           #   aarch64 ELF PIE, Android 28, NDK r26d
│   ├── inject.sh                 #   respawn wrapper for dji_glasses (LD_PRELOAD)
│   └── SHA256SUMS.txt            #   pins the six artifacts
│
├── dist/                         # build output (gitignored)
│   ├── goggles-link/             # 63 MB self-contained folder (binary + lib/)
│   ├── GogglesLink-linux-x86_64.tar.gz   (27.9 MB)
│   ├── GogglesLink-x86_64.AppImage       (28.2 MB)
│   └── SHA256SUMS.txt
│
└── target/                       # cargo build output (gitignored)
    ├── release/goggles-link      # 20.5 MB stripped binary
    └── minimal-ffmpeg/           # built by scripts/build-minimal-ffmpeg.sh
```

> **Git note.** The repository is a git repo (`master`) with **zero commits** — every file
> is untracked (verified via `git status` / `git rev-list --all --count` → `0`). There is no
> commit history, so the chronology in §2 is reconstructed from filesystem mtimes and code
> structure, not from `git log`.

---

## 2. Chronological Build & Implementation Log

> **Provenance caveat.** `git log` is empty. The ordering below is inferred from file
> modification times (recorded during the audit) and from module dependency structure.
> Phase boundaries are therefore approximate; individual `Actions Taken` are verified
> against the current file contents.

### Phase 0 — Attribution & upstream sourcing (earliest, `Nov 29 21:04–21:21`)

- **Phase Goal:** Establish license provenance and pin the upstream receiver before writing
  any code.
- **Actions Taken:**
  - `NOTICE` (Nov 29 21:04) — enumerates upstream projects (goggles-bridge, toolya,
    natartos, Eyepiece PR #5, dji-goggles3-pc-display, dji_protocol) and their roles.
  - `THIRD_PARTY.md` (Nov 29 21:04) — pinned commits table (`goggles-bridge b307f4d`,
    `toolya 62ad6ab`, `natartos f51ba1d`).
  - `vendor/goggles-mods/dist/*` (Nov 29 21:04) — the six natartos PR #5 artifacts plus
    `SHA256SUMS.txt` pins.
  - `udev/99-dji-goggles.rules` (Nov 29 21:21).
- **Verification:** `file` on the vendor artifacts confirms aarch64 Android 28 ELF (NDK
  r26d), `inject.sh` is a `/system/bin/sh` script. Checksums present but not re-verified
  against a network source (`[Unverified]` — no upstream fetch tooling in-repo).

### Phase 1 — Scaffolding & dependency resolution (`Nov 30 ~08:13`)

- **Phase Goal:** Stand up the crate and lock the dependency graph.
- **Actions Taken:** `Cargo.toml` (initial) + `Cargo.lock` (08:13). Direct deps: `rusb`,
  `clap`, `log`, `env_logger`, `thiserror`, `zbus`, `eframe`.
- **Verification:** `Cargo.lock` resolves 473 packages; all seven direct deps present at the
  versions in §4.

### Phase 2 — Core protocol engine (`Nov 30 ~10:58`, `src/`)

- **Phase Goal:** Implement the DUML + ADB-enable path and the Eyepiece protocol.
- **Actions Taken:** `src/duml.rs` (CRC8/CRC16 tables + enable plan), `src/usb.rs`
  (libusb transport), `src/adb.rs` (client wrapper), `src/ep.rs` (wire protocol), and the
  remaining modules (`deploy.rs`, `annexb.rs`, `encoder.rs`, `stream.rs`, `portal.rs`,
  `opentrack.rs`, `paths.rs`, `virtual_display.rs`, `gui.rs`, `main.rs`).
- **Verification:** Inline `#[cfg(test)]` suites in `duml.rs` (known enable packet
  `550e04662a1b112740076401349d`, CRC known-answer tests, model-name map), `ep.rs`
  (layout/roundtrip/resync), `annexb.rs` (IDR detection, incremental split), and
  `encoder.rs` (an end-to-end ffmpeg encode test that skips silently when ffmpeg is absent).

### Phase 3 — Build config & CI (`Nov 30 ~11:10–11:31`)

- **Phase Goal:** Make packaged builds self-contained and produce releases automatically.
- **Actions Taken:**
  - `.cargo/config.toml` (11:10) — adds `-Wl,-rpath,$ORIGIN/lib` so bundled `libusb` /
    `libudev` are found next to the executable.
  - `.github/workflows/release.yml` (11:20) — pins `ubuntu-22.04` for glibc 2.35, installs
    build deps, runs `scripts/make-release.sh`, uploads tarball + AppImage + checksums.
  - `Cargo.toml` finalized (11:30), `.gitignore` (11:31), `LICENSE` (11:30).
- **Verification:** CI workflow references only artifacts that `make-release.sh` produces;
  `release.yml` and `make-release.sh` are consistent.

### Phase 4 — Packaging & release tooling (`Nov 30 ~11:25–12:13`)

- **Phase Goal:** Produce a 63 MB self-contained bundle instead of a ~265 MB full-ffmpeg one.
- **Actions Taken:**
  - `scripts/build-minimal-ffmpeg.sh` (11:25) — ffmpeg 9.1 with only `h264_nvenc` /
    `h264_vaapi` / `libx264` + `x11grab`/`lavfi`.
  - `scripts/package.sh` — bundles binary + tools + shared libs, with `is_core_lib` /
    `is_gui_lib` exclusion lists.
  - `scripts/make-appimage.sh`, `scripts/make-release.sh`, `packaging/*`.
  - `dist/` populated (11:51), `packaging/` (12:13), `README.md` (12:11).
- **Verification:** `dist/goggles-link/` is 63 MB; bundled tools report real versions
  (ffmpeg 9.1, adb 1.0.41, gst-launch 1.28.9, Xorg 1.21.1.26, xdpyinfo 1.4.0); 119 shared
  libraries bundled. `dist/SHA256SUMS.txt` matches the two release archives on disk.

---

## 3. Technologies Produced (Custom Artifacts)

All files below are original (custom code/config written for this project), unless a module
header explicitly states it is a *port* of an upstream file (the port is still a Produced
artifact; the origin is attributed in the header).

### 3.1 Rust source modules (`src/`)

| File | Purpose & Responsibility | Key Interfaces / Exports |
|---|---|---|
| `main.rs` | Entry point; CLI (clap derive); orchestrates run; `selfcheck`; `reach_service_mode` loop | `Cli` (all flags in §6.3), `Status` enum, `set_status`/`status` (global `Mutex<Status>`), `run()`, `selfcheck()` |
| `duml.rs` | Pure DUML framing: CRC8/CRC16 (compile-time tables), `frame`, `make_pkt`, `adb_enable_pkt`, `enable_plan`, `reassemble`, `parse_version`, `model_name` | `crc8`, `crc16`, `frame`, `make_pkt`, `adb_enable_pkt`, `enable_plan() -> EnablePlan`, `parse_version`, `model_name`; consts `VID 0x2CA3`, `PID 0x0020`, `DUML_MI 4`, `EXPECT b"</dji>"` |
| `usb.rs` | libusb transport; enumerate DUML links; `detect()` (read-only handshake); `enable()` (ADB-enable plan) | `Goggles`, `Link`, `Detected`, `GogglesError`; `Goggles::open/detect/enable` |
| `adb.rs` | `adb` client wrapper (shelled out, OS-agnostic) | `Adb::{new,shell,exec_out,push,forward,devices,find_goggles,kill_server}`; `find_adb`; const `ADB_MDNS "0"` |
| `deploy.rs` | Deploy receiver: SELinux permissive → remount `/vendor` → push → enable mods → inject loader → start bridge → forward | `EP_PORT` (42420), `deploy()`, `write_dist()`, `selinux_permissive()`, `find_selinux_state()`; `include_bytes!` of the 6 vendor artifacts |
| `ep.rs` | Eyepiece wire protocol (8-byte `'EP'` header) | msg builders `stream_msg/video_msg/ping_msg/ctrl_msg`, `Reader` (incremental parser), `parse_pose/parse_frame/parse_info`; consts `EP_*` |
| `annexb.rs` | Split H.264 Annex-B into access units (keeps AUD) | `AccessUnitSplitter::{new,feed,flush}`, `is_idr`, `nal_types` |
| `encoder.rs` | ffmpeg command builder + auto probe; PipeWire/gst command | `Encoder`/`Capture` enums, `encoder_args`, `encoder_command`, `pipewire_command`, `probe`, `working_pipelines`, `find_ffmpeg`; consts `WIDTH 1920`, `HEIGHT 1080`, `SOFTWARE_FPS 60` |
| `stream.rs` | Streaming session; reader thread; encoder fallback loop; PipeWire path | `StreamConfig`, `Totals`, `StreamError`, `run()`, `run_pipewire()`, `Stats` |
| `portal.rs` | xdg-desktop-portal ScreenCast (CreateSession → SelectSources → Start) | `ScreenCast { _conn, target }`, `start()` |
| `opentrack.rs` | Pose → opentrack UDP (6 LE doubles) | `OpentrackForwarder::{new,send}` |
| `paths.rs` | Locate bundled tools/libs in `<exe>/lib` | `bundled_dir()`, `bundled()`, `bundled_env()` |
| `virtual_display.rs` | Headless 100 Hz Xorg dummy display | `start_100hz()`, `session_hint()`, `is_wayland()`, `default_display()`; const `MODELINE` |
| `gui.rs` | egui/eframe status window | `GuiApp`, `launch()` |

### 3.2 Build / packaging / config

| File | Purpose | Key interfaces |
|---|---|---|
| `Cargo.toml` | Manifest; 6 runtime deps; release profile (LTO, `codegen-units=1`, `strip`) | package `goggles-link` v0.1.0, `default-run`, `[[bin]]` |
| `.cargo/config.toml` | `-Wl,-rpath,$ORIGIN/lib` for x86_64-linux-gnu | — |
| `scripts/package.sh` | Self-contained `dist/goggles-link/`; `is_core_lib`/`is_gui_lib` exclusion lists; `bundle_bin` | `bash scripts/package.sh` |
| `scripts/build-minimal-ffmpeg.sh` | Slim ffmpeg 9.1 (NVENC/VA-API/x264 + x11grab/lavfi) | `bash scripts/build-minimal-ffmpeg.sh` |
| `scripts/make-appimage.sh` | AppImage from `dist/goggles-link`; FUSE fallback | `bash scripts/make-appimage.sh` |
| `scripts/make-release.sh` | package + AppImage + tarball + `SHA256SUMS.txt` | `bash scripts/make-release.sh` |
| `.github/workflows/release.yml` | CI release on `v*` tags / manual; `ubuntu-22.04` | — |
| `udev/99-dji-goggles.rules` | Non-root USB access for `2ca3:0020` (+`18d1` adb gadget) | — |
| `packaging/icon/*` | 16–256 px icons + master | — |
| `packaging/appdir/AppRun`, `.desktop` | AppImage launcher + desktop entry | `Exec=goggles-link` |
| `README.md`, `packaging/README.txt`, `NOTICE`, `THIRD_PARTY.md` | Docs/attribution | — |

---

## 4. Technologies Sourced (Dependencies & External Stack)

### 4.1 Direct Rust crate dependencies

Resolved versions verified from `Cargo.lock` (declared range in `Cargo.toml` in parentheses).

| Technology / Package | Exact Version | Category | Why Chosen | Where Used |
|---|---|---|---|---|
| Rust (toolchain) | 1.100.0 (README requires 1.79+) | Runtime/lang | Single-binary, low-latency systems language | all of `src/` |
| `rusb` | 0.9.4 (declared `0.9`) | Runtime (USB) | Safe libusb bindings for DUML USB transport | `src/usb.rs` |
| `libusb1-sys` (transitive of rusb) | 0.7.0 | Build (native) | FFI to system `libusb-1.0` | via `rusb` |
| `clap` | 4.6.10 (declared `4`, `derive`) | Build (CLI) | Declarative arg parsing | `src/main.rs` |
| `log` | 0.4.35 (declared `0.4`) | Runtime (logging) | Facade logging | all modules |
| `env_logger` | 0.11.12 (declared `0.11`) | Runtime (logging) | `RUST_LOG`-style output | `src/main.rs` |
| `thiserror` | 2.0.21 (declared `2`) | Build (errors) | Ergonomic error enums | `usb.rs`, `adb.rs`, `stream.rs` |
| `zbus` | 4.4.0 (declared `4`) | Runtime (D-Bus) | xdg-desktop-portal ScreenCast | `src/portal.rs` |
| `eframe` | 0.37.0 (declared `0.37`) | UI | egui native window for status + Start | `src/gui.rs` |
| `egui` (transitive of eframe) | 0.37.0 | UI | Immediate-mode GUI | `src/gui.rs` |
| `wgpu` (transitive of eframe) | 30.0.2 | UI/GPU | egui render backend | via `eframe` |
| `winit` (transitive of eframe) | 0.30.13 | UI/windowing | Windowing/event loop | via `eframe` |
| `x11rb` / `x11-dl` / `webbrowser` (transitive) | 0.13.2 / 2.21.0 / 1.2.8 | UI | X11 access / open browser | via `eframe` |

> Note: a second `thiserror` (1.0.69) and a second `zbus` (5.19.0) appear in `Cargo.lock`
> as transitive copies (not the direct dep). 473 packages resolved in total.

### 4.2 Bundled binaries (sourced, packaged into `dist/goggles-link/lib/`)

Versions reported by the bundled binaries themselves during the audit.

| Technology | Exact Version | Category | Why Chosen | Where Used |
|---|---|---|---|---|
| `ffmpeg` (minimal build) | 9.1 | Runtime (capture+encode) | Grab + H.264 encode; slim build (~5 MB) to keep bundle at 63 MB | `src/encoder.rs`, `src/stream.rs` |
| `adb` (Android platform-tools) | 1.0.41 | Runtime (deploy) | Push/inject receiver, forward TCP port | `src/adb.rs`, `src/deploy.rs` |
| `gst-launch-1.0` | 1.28.9 | Runtime (Wayland capture) | PipeWire capture pipeline (`pipewiresrc`) | `src/encoder.rs::pipewire_command` |
| GStreamer plugins | libgstpipewire, libgstcoreelements, libgstvideoconvertscale, libgstvideorate | Runtime | Elements for the Wayland pipeline | `paths.rs` `GST_PLUGIN_PATH` |
| `Xorg` (X.Org X Server) | 1.21.1.26 | Runtime (virtual display) | Headless 100 Hz display | `src/virtual_display.rs` |
| `xf86-video-dummy` (`dummy_drv.so`) | system package (bundled) | Runtime | Dummy display driver | `src/virtual_display.rs` |
| `xdpyinfo` | 1.4.0 | Runtime | Probe free display number | `src/virtual_display.rs` |
| `appimagetool` (AppImageKit) | `continuous` | Build (packaging) | Produce `.AppImage` | `scripts/make-appimage.sh` |

### 4.3 Vendored goggles-side receiver (sourced, embedded)

Unmodified natartos PR #5 build (AGPL-3.0), cross-compiled from `grom-labs/natartos`
`@ f51ba1d`. Embedded into the binary via `include_bytes!` (`src/deploy.rs`) and pushed over
`adb` at runtime. `file` output confirms: aarch64, dynamically linked against
`/system/bin/linker64`, Android 28, built by NDK r26d.

| File | SHA-256 (from `vendor/goggles-mods/dist/SHA256SUMS.txt`) | Role |
|---|---|---|
| `natartos_loader.so` | `fd27b876…ac03a` | LD_PRELOAD loader for `dji_glasses` |
| `hook_overlay.so` | `f7694142…9d247` | Overlay hook |
| `hook_menu.so` | `f16e997d…4c452c` | Menu hook |
| `mod_zuim_eyepiece.so` | `9597d47b…8865ea` | Eyepiece receiver mod |
| `eyepiece_bridge` | `1f2dc243…b17cce` | TCP bridge (listens on 42420 in-goggles) |
| `inject.sh` | (not in SHA256SUMS) | respawn wrapper (`LD_PRELOAD`, crash guard) |

### 4.4 Upstream reference projects (no code bundled except where noted)

| Project | Author | License | Pinned | Role |
|---|---|---|---|---|
| shramko-goggles-link | AndriiShramko | AGPL-3.0 | — | Original Windows project being ported |
| grom-labs/toolya | grom-labs | AGPL-3.0 | `62ad6ab` | DUML ADB-enable plan, natartos install flow |
| grom-labs/natartos | grom-labs | AGPL-3.0 | `f51ba1d` | On-goggles mods / receiver (vendored build) |
| Eyepiece (natartos PR #5) | zuim | AGPL-3.0 | `f51ba1d` | In-goggles receiver + EP protocol |
| Ammaar-Alam/goggles-bridge | Ammaar-Alam | GPL-3.0 | `b307f4d` | USB transport structure, Annex-B handling |
| suhocki/dji-goggles3-pc-display | suhocki | MIT | — | H.264 encoder settings reference (macOS) |
| samuelsadok/dji_protocol | samuelsadok | (none) | — | Protocol documentation only |
| FFmpeg/nv-codec-headers | FFmpeg | MIT | `n13.1.15.0` | NVENC headers for the minimal ffmpeg build |

### 4.5 System libraries (linked or dlopen'd)

| Library | Version on disk | Note |
|---|---|---|
| `libusb-1.0.so.0` | bundled | linked by `rusb` → `libusb1-sys` |
| `libudev.so.1`, `libsystemd.so.0` | bundled | runtime deps of the binary |
| `libav*`, `libsw*` | bundled (ffmpeg 9.1 ABI) | ffmpeg's own libs |
| glibc | not bundled (≥2.35 for CI release) | left to host per `is_core_lib` |

---

## 5. Technical Discoveries, Pivots & Gotchas

> All items below are sourced from code comments, the `README`, or explicit source logic —
> not invented. They are the non-obvious knowledge accumulated while building.

### 5.1 Workarounds & Fixes

1. **`session_handle_token` is mandatory for `CreateSession`** (`src/portal.rs:78`).
   xdg-desktop-portal ≥ 1.22 asserts `session->token != NULL` and crashes the portal
   without it. Fix: always pass both `handle_token` and `session_handle_token`.

2. **KDE portal returns `session_handle` as a string (`s`), not an object path (`o`)**
   (`src/portal.rs:89`). The code reads it as `String`, then converts to `OwnedObjectPath`.

3. **`streams` is `a(ua{sv})`, and `pipewiresrc` needs `pipewire-serial`, not the node id**
   (`src/portal.rs:116`). The registry id alone does not address the right PipeWire node;
   the code extracts the `pipewire-serial` property.

4. **`devmem` mmap fails intermittently** (`mmap: Invalid argument`) on the goggles
   (`src/deploy.rs:147`). Fix: write a whole 32-bit word, retry up to 6 times, and treat
   `mmap` in the output as failure.

5. **SELinux permissive write needs a cache-eviction read** (`src/deploy.rs:174`). The write
   goes to physical memory via `/dev/mem` while the kernel reads a cached copy, so the code
   repeatedly reads `/dev/urandom` to evict the stale line and polls for up to 300 s.

6. **Unknown firmware → locate `selinux_state` by shape** (`src/deploy.rs:74`). When the
   firmware is not in the 2-entry known-address table (`0x17b6648`, `0x17e6888`), the code
   scans `/proc/iomem` "Kernel data" and pattern-matches the struct by its pointer fields,
   requiring exactly one match.

7. **"Device went away mid-transfer" = success** (`src/usb.rs:31`, `Gone`). A successful
   ADB enable makes the goggles re-enumerate, which reads as a failed transfer; the code
   treats that specific error as the enable having succeeded.

8. **`/usr/bin/Xorg` is a SUID wrapper that rejects non-console users** (`scripts/package.sh:142`).
   The bundle therefore ships the *real* `/usr/lib/Xorg` binary instead.

9. **GStreamer ≥ 1.24 merged `videoconvert`/`videoscale`** into `videoconvertscale`
   (`scripts/package.sh:117`). The script copies both the new and old plugin names.

10. **Must not bundle core/GUI libs** (`scripts/package.sh:26,40`). `libc`, `libm`, etc. must
    match the host glibc, and X11/GL/Vulkan/Wayland libs are dlopen'd and can shadow the
    host's versions, breaking the window or GPU driver. Two exclusion lists enforce this.

11. **Portal request path is predictable before the call** (`src/portal.rs:26`). The
    `Response` signal must be subscribed to *before* `CreateSession`, so the code predicts
    `/org/freedesktop/portal/desktop/request/{sender}/{token}` from the unique bus name.

12. **Consent dialog before touching the goggles** (`src/main.rs:249`). The screen-cast node
    is obtained *first* so the "share screen" dialog appears before the goggles' temporary
    root exists, avoiding an idle gap that can destabilize the root.

13. **ADB mDNS must be disabled** (`ADB_MDNS=0` in `src/adb.rs`) for reliable device
    discovery on the goggles.

14. **Stale `fb_stop`/`fb_override` cause an overlay restart loop** (`vendor/.../inject.sh:52`).
    The inject script clears these flags before each `dji_glasses` start, and treats the
    `natartos_restart` flag as an intentional restart (not a crash) to avoid the crash counter.

### 5.2 Rejected Approaches / Pivots

1. **Goggles 2 / Integra path not shipped.** The upstream `goggles-bridge` USB transport
   (Goggles 2 `ZV900` / Integra `ZV901`) exists but this port ships *only* the Goggles 3
   natartos/Eyepiece receiver (`README.md`, `NOTICE`). Those devices are detected but
   reported unsupported.

2. **Full system ffmpeg rejected.** ~200 MB of codecs (AV1/HEVC/VP9/opus…) made the bundle
   ~265 MB. Replaced by `build-minimal-ffmpeg.sh` (ffmpeg 9.1, ~5 MB) → 63 MB folder
   (`scripts/build-minimal-ffmpeg.sh`, `scripts/package.sh`).

3. **`ddagrab` path dropped for Linux.** The reference's Windows capture is mirrored as
   best-effort `kmsgrab` (DRM) for the software pipeline (`src/encoder.rs:266`), and the
   primary Linux backends are `x11grab` + PipeWire.

4. **AUD kept, not stripped.** `src/annexb.rs` deliberately keeps the access-unit delimiter
   (NAL type 9) that goggles-bridge's `annexb.py` strips, because the goggles' decoder needs
   AUDs; the encoder is instructed to emit them via `-aud 1`.

### 5.3 Known Limitations & Tech Debt

1. **VA-API path untested on real hardware** (`src/encoder.rs:186`). The comment states it is
   untested, "like the reference's AMD/Intel paths". QSV (`h264_qsv`) is wired but also not
   validated on real Intel hardware in the README's validation claims.

2. **Firmware-validated only on `01.00.0800`.** Other Goggles 3 firmware is handled by the
   SELinux-address auto-search, but only `01.00.0800` is confirmed end-to-end.

3. **SELinux address table has only two entries** (`src/deploy.rs:22`). New firmware relies
   entirely on `find_selinux_state`'s heuristic scan; if it finds zero or multiple matches,
   the app reports "not supported yet".

4. **Hardcoded assumptions:** 1920×1080 fixed (`encoder.rs`), 40 Mbit/s default, 1 s keyframe
   interval, 10 s "blind" timeout, opentrack port 4242, EP port 42420, DUML device id
   `0x2CA3:0x0020`, MI_04 as the preferred DUML interface.

5. **`--once` / `kill_server` / `AccessUnitSplitter::flush` marked dead-code-ish** — some
   recovery and test utilities are present but not on the main path (`src/adb.rs:162`,
   `src/annexb.rs:103`).

6. **The temporary ADB root is inherently fragile** — it clears on reboot and can
   destabilize if left idle; the code mitigates by sequencing deploy + stream back-to-back
   (`src/main.rs:249`).

7. **No true test harness beyond unit tests.** The only end-to-end test
   (`encoder.rs::encodes_valid_h264_from_test_source`) silently skips when ffmpeg is absent;
   there is no CI test job (the workflow only builds/packages).

8. **Git history is empty.** Everything is untracked; there are no commits, tags, or remotes
   to reconstruct an authoritative timeline or provenance trail from.

9. **`THIRD_PARTY.md` is in Russian** while `NOTICE` and the README are in English — minor
   documentation inconsistency.

10. **Warranty/account risk is inherent** (see `README.md` "Safety"): enabling ADB mode is a
    root that voids/risks the DJI warranty and may affect a linked DJI account.

---

## 6. Environment & Reproduction Guide

### 6.1 Prerequisites

**To run a prebuilt release** (from `dist/`):

| Requirement | Detail (verified from README) |
|---|---|
| OS | Linux, X11 or Wayland (tested Wayland + XWayland) |
| CPU | 64-bit x86-64 |
| GPU | NVIDIA (NVENC) or Intel/AMD (VA-API) recommended for 100 fps; else x264 software |
| RAM | ~100 MB app + encoder overhead |
| Port | USB-C with data lines |
| Display | X11 (`x11grab`) or Wayland + `xdg-desktop-portal` + PipeWire |
| glibc | ≥ 2.35 (CI release); ≥ 2.44 if built on a rolling distro |
| Access | udev rule for non-root USB access |

**To build from source** (from `README.md` + `scripts/package.sh`):

- Linux, Rust **1.79+** (audit environment: 1.100.0)
- `libusb-1.0` dev headers (`libusb-1.0-0-dev`)
- For packaging: `libx264-dev libva-dev libdrm-dev libxcb1-dev libxcb-shm0-dev
  libxcb-shape0-dev libxcb-xfixes0-dev`, `adb`, GStreamer tools + plugins
  (`gstreamer1.0-tools gstreamer1.0-plugins-base gstreamer1.0-plugins-good
  gstreamer1.0-pipewire`), `xserver-xorg-core xserver-xorg-video-dummy x11-xserver-utils`,
  plus `pkg-config curl`. Full list is in `.github/workflows/release.yml`.

### 6.2 Setup & Build Steps

```sh
# 1. (one-time) non-root access to the goggles
sudo cp udev/99-dji-goggles.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger

# 2. build the binary
cargo build --release          # -> target/release/goggles-link

# 3. (optional) self-contained bundle
bash scripts/package.sh        # -> dist/goggles-link/ (63 MB)
bash scripts/make-appimage.sh  # -> dist/GogglesLink-x86_64.AppImage
bash scripts/make-release.sh   # package + AppImage + tarball + SHA256SUMS.txt
```

**Environment variables** (no secrets; all optional):

| Variable | Purpose | Default / notes |
|---|---|---|
| `SHRAMKO_ADB` | Path to a specific `adb` binary | overridden by `--adb` |
| `SHRAMKO_FFMPEG` | Path to a specific `ffmpeg` binary | overridden by `--ffmpeg` |
| `SHRAMKO_SELINUX_SCAN` | If set, force the `find_selinux_state` scan instead of the known table | unset by default |
| `RUST_LOG` | `env_logger` filter | `goggles_link=info` |
| `DISPLAY` / `WAYLAND_DISPLAY` / `XDG_SESSION_TYPE` | capture-session detection | read, not required |

No `.env` file is used; configuration is via CLI flags and the environment above.

### 6.3 CLI flags (verified via `goggles-link --help`)

```
--cli                 run in the terminal instead of the window
--selfcheck           check prerequisites and exit
--source <desktop|test>   what to stream [default: desktop]
--encoder <nvenc|qsv|vaapi|libx264>   force encoder (else auto)
--capture <x11grab|kmsgrab>           force grabber (else auto)
--fps <n>             0 = automatic (100 GPU / 60 CPU) [default: 0]
--frames <n>          stop after N frames (testing) [default: 0]
--headtrack           forward head pose to opentrack (UDP)
--once                stop after the first connection ends
--display <d>         X11 display to capture [default: $DISPLAY]
--ffmpeg <f>          ffmpeg binary to use
--adb <a>             adb binary to use
--opentrack-port <n>  opentrack UDP port (0 disables) [default: 4242]
--mbit <n>            video bitrate in Mbit/s [default: 40]
--keyframe-seconds <n>  keyframe interval [default: 1]
--blind-seconds <n>   give up on an encoder after N s of nothing shown [default: 10]
--virtual-display     start a 1920x1080 @ 100 Hz headless display (experimental)
```

### 6.4 Run

```sh
./goggles-link              # status window; press Start
./goggles-link --cli        # terminal mode
./GogglesLink-x86_64.AppImage
```

### 6.5 Testing / Verification

```sh
cargo test                                  # unit tests (duml, ep, annexb, encoder)
./goggles-link --selfcheck                  # verify ffmpeg/adb/receiver/USB, no streaming
./goggles-link --cli --source test --frames 300   # synthetic test pattern end-to-end
```

Known test caveat: `encoder.rs::encodes_valid_h264_from_test_source` shells out to `ffmpeg`
and **skips silently** when ffmpeg is not found. The `duml`/`ep`/`annexb` tests are
self-contained and always run. There is no CI test job (only build + package).

---

## Appendix A — Exact checksums (audit-time, from disk)

`dist/SHA256SUMS.txt`:

```
3e2ba99ebff4f1b4d387d07333645fb2437b90f41a33f42b4ad30c8e31fa4bc6  GogglesLink-linux-x86_64.tar.gz
2d665ad5cf7af2cdde007e6745e26ca09ff8c8b03f6e2afacaa611641c066ea7  GogglesLink-x86_64.AppImage
```

`vendor/goggles-mods/dist/SHA256SUMS.txt`: see §4.3.

## Appendix B — Manual-review flags

- **License provenance of the vendored binaries** — checksums are pinned but the upstream
  build process for the aarch64 receiver is not reproducible from this repo alone
  (`[Unverified]` upstream fetch/rebuild path; `scripts/fetch_upstreams.ps1` is referenced in
  `THIRD_PARTY.md` but **not present** in `scripts/`).
- **VA-API / QSV encoder paths** — wired but not validated on real hardware.
- **Empty git history** — consider making an initial commit to establish provenance.
- **`--virtual-display` marked experimental** in the CLI help text.
