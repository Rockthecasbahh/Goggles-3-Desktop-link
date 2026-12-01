//! Unified Linux Virtual Screen Engine (6-tier automatic backend cascade).
//!
//! Creates a real 1920x1080 (up to 100 Hz) second monitor on any Linux distro
//! with zero external packages:
//!   1. Hyprland native 100 Hz headless output (`hyprctl output create headless`)
//!   2. Sway native 100 Hz headless output (`swaymsg create_output`)
//!   3. GNOME Mutter direct `RecordVirtual` over D-Bus (Ubuntu 22.04+ zero dialog)
//!   4. Wayland `xdg-desktop-portal` `VIRTUAL` with saved `restore_token` (KDE Plasma 6+)
//!   5. In-tree Linux kernel `vkms` + `xrandr` 100 Hz output (all X11 distros: Mint, XFCE, MATE, etc.)
//!   6. Bundled headless `Xorg` (`dummy_drv.so`) on `:12` as last-resort fallback.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use log::{info, warn};

pub const WIDTH: u32 = 1920;
pub const HEIGHT: u32 = 1080;
pub const REFRESH_HZ: u32 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VirtualBackend {
    HyprlandHeadless,
    SwayHeadless,
    MutterVirtual,
    PortalVirtual,
    VkmsX11,
    HeadlessXorg,
}

impl VirtualBackend {
    pub fn label(self) -> &'static str {
        match self {
            Self::HyprlandHeadless => "Hyprland 100 Hz Headless Monitor",
            Self::SwayHeadless => "Sway 100 Hz Headless Monitor",
            Self::MutterVirtual => "GNOME Mutter Virtual Monitor",
            Self::PortalVirtual => "Wayland Portal Virtual Monitor",
            Self::VkmsX11 => "Linux Kernel VKMS 100 Hz (X11)",
            Self::HeadlessXorg => "Headless Xorg Virtual Display (:12)",
        }
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct MonitorInfo {
    pub index: usize,
    pub label: String,
    pub device_name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub refresh_hz: u32,
    pub is_primary: bool,
    pub is_virtual: bool,
}

fn which_cmd(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|d| d.join(name).is_file())
}

fn is_hyprland() -> bool {
    std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
        .map(|v| !v.is_empty())
        .unwrap_or(false)
        && which_cmd("hyprctl")
}

fn is_sway() -> bool {
    std::env::var("SWAYSOCK")
        .map(|v| !v.is_empty())
        .unwrap_or(false)
        && which_cmd("swaymsg")
}

fn has_vkms_module() -> bool {
    if Path::new("/sys/module/vkms").is_dir() {
        return true;
    }
    Command::new("modinfo")
        .arg("vkms")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn find_xorg_bin() -> Option<PathBuf> {
    if let Some(p) = crate::paths::bundled("Xorg") {
        return Some(p);
    }
    for cand in ["/usr/lib/Xorg", "/usr/lib/xorg/Xorg", "/usr/bin/Xorg"] {
        let p = PathBuf::from(cand);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn find_dummy_drv_dir() -> Option<PathBuf> {
    if let Some(dir) = crate::paths::bundled_dir() {
        let xorg_dir = dir.join("xorg");
        if xorg_dir.join("dummy_drv.so").is_file() {
            return Some(xorg_dir);
        }
    }
    for cand in [
        "/usr/lib/xorg/modules/drivers",
        "/usr/lib/x86_64-linux-gnu/xorg/modules/drivers",
        "/usr/lib64/xorg/modules/drivers",
    ] {
        let p = PathBuf::from(cand);
        if p.join("dummy_drv.so").is_file() {
            return Some(p);
        }
    }
    None
}

/// Detect the highest-priority zero-dependency virtual screen backend for this Linux session.
pub fn detect_best_backend() -> Option<VirtualBackend> {
    let has_gst = crate::encoder::find_gst_launch().is_some();

    // Tier 1: Hyprland native 100 Hz headless output (GPU-accelerated, zero root)
    if is_hyprland() && has_gst {
        return Some(VirtualBackend::HyprlandHeadless);
    }
    // Tier 2: Sway native 100 Hz headless output
    if is_sway() && has_gst {
        return Some(VirtualBackend::SwayHeadless);
    }
    // Tier 3: GNOME Wayland direct Mutter RecordVirtual (Ubuntu 22.04+ zero picker dialog)
    if crate::portal::is_mutter_available() && has_gst {
        return Some(VirtualBackend::MutterVirtual);
    }
    // Tier 4: Wayland xdg-desktop-portal VIRTUAL (KDE Plasma 6+, GNOME 44+)
    if crate::portal::supports_virtual() && has_gst {
        return Some(VirtualBackend::PortalVirtual);
    }
    // Tier 5: X11 with in-tree Linux kernel VKMS + xrandr 100 Hz
    let is_x11 = !crate::portal::is_wayland()
        && std::env::var("DISPLAY").map(|v| !v.is_empty()).unwrap_or(false);
    if is_x11 && which_cmd("xrandr") && has_vkms_module() {
        return Some(VirtualBackend::VkmsX11);
    }
    // Tier 6: Bundled headless Xorg dummy driver
    if find_xorg_bin().is_some() && find_dummy_drv_dir().is_some() {
        return Some(VirtualBackend::HeadlessXorg);
    }
    None
}

/// True if any virtual screen backend is available on this machine.
pub fn is_virtual_driver_installed() -> bool {
    detect_best_backend().is_some()
}

/// Human-readable description of the detected virtual screen backend (for GUI / selfcheck).
pub fn backend_summary() -> &'static str {
    detect_best_backend()
        .map(VirtualBackend::label)
        .unwrap_or("Unavailable")
}

/// Enumerate active desktop displays on Linux.
pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    let mut list = Vec::new();
    if let Ok(out) = Command::new("xrandr").arg("--listmonitors").output() {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines().skip(1) {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 4 {
                    let is_primary = parts[1].contains('*');
                    let name = parts.last().unwrap_or(&"Display").to_string();
                    let geom = parts[2];
                    if let Some((w, h, x, y)) = parse_xrandr_geom(geom) {
                        let idx = list.len();
                        let label = format!(
                            "{name} ({w}x{h}{})",
                            if is_primary { ", Primary" } else { "" }
                        );
                        list.push(MonitorInfo {
                            index: idx,
                            label,
                            device_name: name.clone(),
                            x,
                            y,
                            width: w,
                            height: h,
                            refresh_hz: 60,
                            is_primary,
                            is_virtual: name.to_ascii_lowercase().starts_with("virtual")
                                || name.to_ascii_lowercase().starts_with("headless"),
                        });
                    }
                }
            }
        }
    }
    if list.is_empty() {
        let label = if crate::portal::is_wayland() {
            "Wayland Desktop (ScreenCast Portal)".to_string()
        } else {
            "Primary X11 Display".to_string()
        };
        list.push(MonitorInfo {
            index: 0,
            label,
            device_name: std::env::var("DISPLAY").unwrap_or_else(|_| ":0".to_string()),
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            refresh_hz: 60,
            is_primary: true,
            is_virtual: false,
        });
    }
    list
}

fn parse_xrandr_geom(g: &str) -> Option<(i32, i32, i32, i32)> {
    let (res, rest) = g.split_once('+')?;
    let (xs, ys) = rest.split_once('+')?;
    let (ws, hs) = res.split_once('x')?;
    let w: i32 = ws.split('/').next()?.parse().ok()?;
    let h: i32 = hs.split('/').next()?.parse().ok()?;
    let x: i32 = xs.parse().ok()?;
    let y: i32 = ys.parse().ok()?;
    Some((w, h, x, y))
}

enum GuardKind {
    Hyprland { output_name: String },
    Sway { output_name: String },
    VkmsX11 { output_name: String },
    HeadlessXorg { child: Child, conf_path: PathBuf },
}

pub struct VirtualDisplayGuard {
    kind: GuardKind,
    pub display: Option<String>,
}

impl VirtualDisplayGuard {
    /// Activate a 1920x1080 @ 100 Hz virtual monitor using the specified backend.
    pub fn activate_backend(backend: VirtualBackend) -> Result<(Self, MonitorInfo), String> {
        match backend {
            VirtualBackend::HyprlandHeadless => Self::activate_hyprland(),
            VirtualBackend::SwayHeadless => Self::activate_sway(),
            VirtualBackend::VkmsX11 => Self::activate_vkms_x11(),
            VirtualBackend::HeadlessXorg => Self::activate_headless_xorg(),
            VirtualBackend::MutterVirtual | VirtualBackend::PortalVirtual => {
                Err("Portal/Mutter virtual backends are managed via portal::PortalSession".into())
            }
        }
    }

    /// Activate the default non-portal virtual display (fallback entry point).
    #[allow(dead_code)]
    pub fn activate_100hz() -> Result<(Self, MonitorInfo), String> {
        match detect_best_backend() {
            Some(b @ (VirtualBackend::HyprlandHeadless | VirtualBackend::SwayHeadless | VirtualBackend::VkmsX11)) => {
                Self::activate_backend(b)
            }
            _ => Self::activate_headless_xorg(),
        }
    }

    fn activate_hyprland() -> Result<(Self, MonitorInfo), String> {
        let name = "GOGGLES-1".to_string();
        // Clean up any stale output from an earlier crash
        let _ = Command::new("hyprctl")
            .args(["output", "remove", &name])
            .output();

        let create = Command::new("hyprctl")
            .args(["output", "create", "headless", &name])
            .output()
            .map_err(|e| format!("hyprctl output create: {e}"))?;
        if !create.status.success() {
            return Err(format!(
                "hyprctl output create headless failed: {}",
                String::from_utf8_lossy(&create.stderr)
            ));
        }

        std::thread::sleep(Duration::from_millis(250));
        let mode = format!("{name},{WIDTH}x{HEIGHT}@{REFRESH_HZ},auto,1");
        let kw = Command::new("hyprctl")
            .args(["keyword", "monitor", &mode])
            .output()
            .map_err(|e| format!("hyprctl keyword monitor: {e}"))?;
        if !kw.status.success() {
            warn!(
                "hyprctl monitor config returned non-zero: {}",
                String::from_utf8_lossy(&kw.stderr)
            );
        }

        info!("Hyprland 100 Hz virtual monitor ready: {name} ({WIDTH}x{HEIGHT}@{REFRESH_HZ}Hz)");
        let mon = MonitorInfo {
            index: 0,
            label: format!("Hyprland Virtual ({name}, {WIDTH}x{HEIGHT} @ {REFRESH_HZ} Hz)"),
            device_name: name.clone(),
            x: 0,
            y: 0,
            width: WIDTH as i32,
            height: HEIGHT as i32,
            refresh_hz: REFRESH_HZ,
            is_primary: false,
            is_virtual: true,
        };
        Ok((
            VirtualDisplayGuard {
                kind: GuardKind::Hyprland { output_name: name },
                display: None,
            },
            mon,
        ))
    }

    fn activate_sway() -> Result<(Self, MonitorInfo), String> {
        let before = Command::new("swaymsg")
            .args(["-t", "get_outputs", "-r"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default();

        let status = Command::new("swaymsg")
            .arg("create_output")
            .status()
            .map_err(|e| format!("swaymsg create_output: {e}"))?;
        if !status.success() {
            return Err("swaymsg create_output failed".into());
        }
        std::thread::sleep(Duration::from_millis(300));

        let after = Command::new("swaymsg")
            .args(["-t", "get_outputs", "-r"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default();

        let mut name = "HEADLESS-1".to_string();
        for tok in after.split('"') {
            if tok.starts_with("HEADLESS-") && !before.contains(tok) {
                name = tok.to_string();
                break;
            }
        }
        let _ = Command::new("swaymsg")
            .args([
                "output",
                &name,
                "mode",
                &format!("{WIDTH}x{HEIGHT}@{REFRESH_HZ}Hz"),
            ])
            .output();

        info!("Sway 100 Hz virtual monitor ready: {name}");
        let mon = MonitorInfo {
            index: 0,
            label: format!("Sway Virtual ({name}, {WIDTH}x{HEIGHT} @ {REFRESH_HZ} Hz)"),
            device_name: name.clone(),
            x: 0,
            y: 0,
            width: WIDTH as i32,
            height: HEIGHT as i32,
            refresh_hz: REFRESH_HZ,
            is_primary: false,
            is_virtual: true,
        };
        Ok((
            VirtualDisplayGuard {
                kind: GuardKind::Sway { output_name: name },
                display: None,
            },
            mon,
        ))
    }

    fn activate_vkms_x11() -> Result<(Self, MonitorInfo), String> {
        // 1. Ensure kernel in-tree `vkms` module is loaded
        if !Path::new("/sys/module/vkms").is_dir() {
            info!("Loading Linux kernel vkms module for X11 virtual monitor...");
            let ok = Command::new("modprobe")
                .arg("vkms")
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
                || Command::new("pkexec")
                    .args(["modprobe", "vkms"])
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
            if !ok || !Path::new("/sys/module/vkms").is_dir() {
                return Err("could not load kernel vkms module (cancelled or unsupported)".into());
            }
            std::thread::sleep(Duration::from_millis(600));
        }

        // 2. Link secondary DRM provider (vkms) to primary X11 provider if needed
        if let Ok(prov) = Command::new("xrandr").arg("--listproviders").output() {
            let text = String::from_utf8_lossy(&prov.stdout);
            let mut ids = Vec::new();
            for line in text.lines() {
                if let Some(rest) = line.strip_prefix("Provider ") {
                    if let Some(num) = rest.split(':').next() {
                        if let Ok(n) = num.trim().parse::<u32>() {
                            ids.push(n);
                        }
                    }
                }
            }
            if ids.len() >= 2 {
                for &src in &ids[1..] {
                    let _ = Command::new("xrandr")
                        .args(["--setprovideroutputsource", &src.to_string(), &ids[0].to_string()])
                        .output();
                }
                std::thread::sleep(Duration::from_millis(300));
            }
        }

        // 3. Find Virtual-* output and primary output in xrandr
        let q = Command::new("xrandr")
            .arg("--query")
            .output()
            .map_err(|e| format!("xrandr --query: {e}"))?;
        let qtext = String::from_utf8_lossy(&q.stdout);
        let mut virt_name: Option<String> = None;
        let mut primary_name: Option<String> = None;
        for line in qtext.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 {
                if parts[0].starts_with("Virtual") && parts[1] == "connected" {
                    virt_name = Some(parts[0].to_string());
                } else if parts[1] == "connected"
                    && (parts.get(2) == Some(&"primary") || primary_name.is_none())
                {
                    primary_name = Some(parts[0].to_string());
                }
            }
        }
        let virt = virt_name
            .ok_or_else(|| "vkms loaded, but no Virtual-* output appeared in xrandr".to_string())?;

        // 4. Add 1920x1080 @ 100 Hz CVT modeline and enable right of primary monitor
        let mode_name = "1920x1080_100";
        let _ = Command::new("xrandr")
            .args([
                "--newmode", mode_name, "297.00", "1920", "2008", "2052", "2200", "1080", "1084",
                "1089", "1125", "+hsync", "+vsync",
            ])
            .output();
        let _ = Command::new("xrandr")
            .args(["--addmode", &virt, mode_name])
            .output();

        let mut args = vec!["--output", &virt, "--mode", mode_name];
        if let Some(ref prim) = primary_name {
            args.extend(["--right-of", prim.as_str()]);
        }
        let ok_100 = Command::new("xrandr")
            .args(&args)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        let actual_hz = if ok_100 {
            REFRESH_HZ
        } else {
            let mut fb = vec!["--output", &virt, "--mode", "1920x1080"];
            if let Some(ref prim) = primary_name {
                fb.extend(["--right-of", prim.as_str()]);
            }
            let _ = Command::new("xrandr").args(&fb).status();
            60
        };

        std::thread::sleep(Duration::from_millis(300));
        let mon = enumerate_monitors()
            .into_iter()
            .find(|m| m.device_name == virt)
            .unwrap_or(MonitorInfo {
                index: 0,
                label: format!("VKMS Virtual ({virt}, {WIDTH}x{HEIGHT} @ {actual_hz} Hz)"),
                device_name: virt.clone(),
                x: 0,
                y: 0,
                width: WIDTH as i32,
                height: HEIGHT as i32,
                refresh_hz: actual_hz,
                is_primary: false,
                is_virtual: true,
            });

        info!(
            "X11 VKMS virtual monitor ready: {} ({}x{}+{}+{} @ {} Hz)",
            virt, mon.width, mon.height, mon.x, mon.y, actual_hz
        );
        Ok((
            VirtualDisplayGuard {
                kind: GuardKind::VkmsX11 { output_name: virt },
                display: std::env::var("DISPLAY").ok(),
            },
            mon,
        ))
    }

    fn activate_headless_xorg() -> Result<(Self, MonitorInfo), String> {
        let xorg = find_xorg_bin()
            .ok_or_else(|| "Xorg binary not found for headless virtual display".to_string())?;
        let drv_dir = find_dummy_drv_dir()
            .ok_or_else(|| "xf86-video-dummy (dummy_drv.so) not found".to_string())?;

        let disp_num = (12..=30)
            .find(|n| !PathBuf::from(format!("/tmp/.X11-unix/X{n}")).exists())
            .ok_or_else(|| "no free X11 display slot (:12..:30)".to_string())?;
        let display = format!(":{disp_num}");

        let conf_path = std::env::temp_dir().join(format!("goggles-link-xorg-{disp_num}.conf"));
        let conf = format!(
            r#"Section "Device"
    Identifier "DummyDevice"
    Driver "dummy"
    VideoRam 256000
EndSection

Section "Monitor"
    Identifier "DummyMonitor"
    HorizSync 28.0-160.0
    VertRefresh 50.0-120.0
    Modeline "1920x1080_100" 297.00 1920 2008 2052 2200 1080 1084 1089 1125 +hsync +vsync
EndSection

Section "Screen"
    Identifier "DummyScreen"
    Device "DummyDevice"
    Monitor "DummyMonitor"
    DefaultDepth 24
    SubSection "Display"
        Depth 24
        Modes "1920x1080_100"
    EndSubSection
EndSection
"#
        );
        std::fs::write(&conf_path, conf).map_err(|e| format!("write xorg conf: {e}"))?;

        let log_path = std::env::temp_dir().join(format!("goggles-link-xorg-{disp_num}.log"));
        let mut cmd = Command::new(&xorg);
        cmd.args([
            &display,
            "-config",
            conf_path.to_str().unwrap_or(""),
            "-modulepath",
            &format!(
                "{},/usr/lib/xorg/modules,/usr/lib/x86_64-linux-gnu/xorg/modules",
                drv_dir.display()
            ),
            "-logfile",
            log_path.to_str().unwrap_or(""),
            "-noreset",
            "-nolisten",
            "tcp",
            "vt1",
        ])
        .envs(crate::paths::bundled_env())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

        let child = cmd.spawn().map_err(|e| format!("spawn Xorg: {e}"))?;
        let sock = PathBuf::from(format!("/tmp/.X11-unix/X{disp_num}"));
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if sock.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }

        info!("Headless 100 Hz virtual display ready on DISPLAY={display}");
        let mon = MonitorInfo {
            index: 0,
            label: format!("Headless Xorg ({WIDTH}x{HEIGHT} @ {REFRESH_HZ} Hz, {display})"),
            device_name: display.clone(),
            x: 0,
            y: 0,
            width: WIDTH as i32,
            height: HEIGHT as i32,
            refresh_hz: REFRESH_HZ,
            is_primary: false,
            is_virtual: true,
        };
        Ok((
            VirtualDisplayGuard {
                kind: GuardKind::HeadlessXorg { child, conf_path },
                display: Some(display),
            },
            mon,
        ))
    }
}

impl Drop for VirtualDisplayGuard {
    fn drop(&mut self) {
        match &mut self.kind {
            GuardKind::Hyprland { output_name } => {
                info!("Removing Hyprland virtual monitor {output_name}...");
                let _ = Command::new("hyprctl")
                    .args(["output", "remove", output_name])
                    .output();
            }
            GuardKind::Sway { output_name } => {
                info!("Removing Sway virtual monitor {output_name}...");
                let _ = Command::new("swaymsg")
                    .args(["output", output_name, "unplug"])
                    .output();
            }
            GuardKind::VkmsX11 { output_name } => {
                info!("Disabling X11 VKMS virtual monitor {output_name}...");
                let _ = Command::new("xrandr")
                    .args(["--output", output_name, "--off"])
                    .output();
            }
            GuardKind::HeadlessXorg { child, conf_path } => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(conf_path);
            }
        }
    }
}
