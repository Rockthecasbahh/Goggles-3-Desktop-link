#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! goggles-link — mirror or extend a Windows desktop into DJI Goggles 3 over USB,
//! with head tracking. A single standalone application that joins the whole stack:
//! detect the goggles over USB, enable the temporary service (ADB) mode, deploy
//! the on-goggles receiver, then capture + encode + stream the screen.

mod adb;
mod annexb;
mod deploy;
mod duml;
mod encoder;
mod ep;
mod gui;
mod opentrack;
mod paths;
mod stream;
mod usb;
mod virtual_display;
mod winpnp;

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use clap::Parser;
use log::info;

use crate::adb::Adb;
use crate::encoder::{Capture, CaptureTarget, Encoder};
use crate::stream::{LiveStats, StreamConfig};
use crate::usb::{Goggles, GogglesError};

/// Shared UI status, updated by the pipeline thread and read by the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Idle,
    PreparingDisplay,
    InstallingDriver,
    WaitingForGoggles,
    Deploying,
    Streaming(String),
    Done,
    Error(String),
}

static STATUS: OnceLock<Mutex<Status>> = OnceLock::new();
static LIVE_STATS: OnceLock<Mutex<Option<LiveStats>>> = OnceLock::new();

fn status_lock() -> &'static Mutex<Status> {
    STATUS.get_or_init(|| Mutex::new(Status::Idle))
}

fn live_stats_lock() -> &'static Mutex<Option<LiveStats>> {
    LIVE_STATS.get_or_init(|| Mutex::new(None))
}

pub fn set_status(s: Status) {
    *status_lock().lock().unwrap() = s;
}

pub fn status() -> Status {
    status_lock().lock().unwrap().clone()
}

pub fn set_live_stats(s: Option<LiveStats>) {
    *live_stats_lock().lock().unwrap() = s;
}

pub fn live_stats() -> Option<LiveStats> {
    live_stats_lock().lock().unwrap().clone()
}

const ISSUES: &str = "https://github.com/AndriiShramko/shramko-goggles-link/issues";

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Source {
    Desktop,
    Test,
}

#[derive(Parser, Debug, Clone)]
#[command(
    name = "goggles-link",
    version,
    about = "Mirror or extend a Windows desktop into DJI Goggles 3 over USB, with head tracking."
)]
pub struct Cli {
    /// Run in the terminal instead of the window
    #[arg(long)]
    pub cli: bool,

    /// Check prerequisites and report, then exit
    #[arg(long)]
    pub selfcheck: bool,

    /// What to stream: the desktop, or a synthetic test pattern
    #[arg(long, value_enum, default_value_t = Source::Desktop)]
    pub source: Source,

    /// Force one encoder instead of trying them in order (nvenc|amf|qsv|libx264)
    #[arg(long)]
    pub encoder: Option<String>,

    /// Force one screen grabber (ddagrab|gdigrab)
    #[arg(long)]
    pub capture: Option<String>,

    /// Monitor index to mirror (0 = primary monitor)
    #[arg(long, default_value_t = 0)]
    pub monitor: usize,

    /// Extend the desktop onto a 1920x1080 @ 100 Hz virtual display
    #[arg(long, alias = "virtual-display")]
    pub extend: bool,

    /// Frames per second (0 = automatic: 100 on a GPU encoder, 60 on the CPU)
    #[arg(long, default_value_t = 0)]
    pub fps: u16,

    /// Stop after N frames (testing)
    #[arg(long, default_value_t = 0)]
    pub frames: u32,

    /// Forward the goggles' head pose to opentrack
    #[arg(long)]
    pub headtrack: bool,

    /// Stop after the first connection ends instead of waiting for the goggles
    #[arg(long)]
    pub once: bool,

    /// ffmpeg.exe binary to use
    #[arg(long)]
    pub ffmpeg: Option<String>,

    /// adb.exe binary to use
    #[arg(long)]
    pub adb: Option<String>,

    /// opentrack UDP port (0 disables)
    #[arg(long, default_value_t = 4242)]
    pub opentrack_port: u16,

    /// Video bitrate in Mbit/s
    #[arg(long, default_value_t = 40)]
    pub mbit: u32,

    /// Keyframe interval in seconds
    #[arg(long, default_value_t = 1)]
    pub keyframe_seconds: u16,

    /// Give up on an encoder when the goggles show nothing for this long
    #[arg(long, default_value_t = 10.0)]
    pub blind_seconds: f64,

    /// Internal helper: bind Microsoft's in-box WinUSB driver to a device instance ID
    #[arg(long, hide = true)]
    pub bind_usb: Option<String>,

    /// Internal helper: interface kind (`duml` or `adb`)
    #[arg(long, hide = true, default_value = "duml")]
    pub bind_kind: String,
}

fn sleep_interruptible(stop: &AtomicBool, dur: Duration) -> bool {
    let step = Duration::from_millis(200);
    let mut elapsed = Duration::ZERO;
    while elapsed < dur {
        if stop.load(Ordering::Relaxed) {
            return true;
        }
        let chunk = (dur - elapsed).min(step);
        std::thread::sleep(chunk);
        elapsed += chunk;
    }
    stop.load(Ordering::Relaxed)
}

fn main() {
    let cli = Cli::parse();
    if let Some(instance_id) = &cli.bind_usb {
        init_file_logger("goggles-link-bind.log");
        let is_adb = cli.bind_kind.eq_ignore_ascii_case("adb");
        if let Err(e) = winpnp::bind_winusb(instance_id, is_adb) {
            log::error!("bind_winusb({instance_id}, adb={is_adb}) failed: {e}");
            eprintln!("bind_winusb error: {e}");
            std::process::exit(1);
        }
        return;
    }

    let cli_mode = cli.cli || cli.selfcheck || cli.source == Source::Test;
    if cli_mode {
        unsafe {
            windows_sys::Win32::System::Console::AttachConsole(
                windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
            );
        }
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("goggles_link=info")).init();
        let stop = Arc::new(AtomicBool::new(false));
        if let Err(e) = run_with_stop(cli, stop) {
            eprintln!("\nProblem: {e}");
            std::process::exit(1);
        }
    } else {
        init_file_logger("goggles-link.log");
        if let Err(e) = gui::launch(cli) {
            eprintln!("\nWindow error: {e}");
            std::process::exit(1);
        }
    }
}

fn init_file_logger(filename: &str) {
    let mut builder = env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("goggles_link=info"),
    );
    if let Some(local_app) = std::env::var_os("LOCALAPPDATA") {
        let dir = std::path::PathBuf::from(local_app).join("Goggles Link");
        if std::fs::create_dir_all(&dir).is_ok() {
            if let Ok(file) = std::fs::File::create(dir.join(filename)) {
                builder.target(env_logger::Target::Pipe(Box::new(file)));
            }
        }
    }
    builder.init();
}

fn reach_service_mode(adb: &mut Adb, stop: &AtomicBool) -> Result<(), String> {
    if adb::ensure_adb_usb_ini() {
        adb.kill_server();
    }
    let mut said_waiting = false;
    while !stop.load(Ordering::Relaxed) {
        if adb.find_goggles().is_some() {
            return Ok(());
        }

        // Ensure Windows has bound its in-box WinUSB driver to MI_04 (DUML) or MI_02 (ADB).
        let pnp_nodes = winpnp::list_goggles_nodes();
        if let Some(duml_id) = winpnp::duml_node_needing_driver(&pnp_nodes) {
            println!("Installing Windows WinUSB driver on DJI Goggles 3 (MI_04)...");
            set_status(Status::InstallingDriver);
            winpnp::ensure_winusb_elevated(&duml_id, false)?;
            set_status(Status::WaitingForGoggles);
            if sleep_interruptible(stop, Duration::from_millis(1500)) {
                return Ok(());
            }
            continue;
        }
        if let Some(adb_id) = winpnp::adb_node_needing_driver(&pnp_nodes) {
            println!("Installing Windows WinUSB driver on DJI Goggles 3 ADB interface (MI_02)...");
            set_status(Status::InstallingDriver);
            winpnp::ensure_winusb_elevated(&adb_id, true)?;
            let _ = adb::ensure_adb_usb_ini();
            adb.kill_server();
            set_status(Status::WaitingForGoggles);
            if sleep_interruptible(stop, Duration::from_millis(1500)) {
                return Ok(());
            }
            continue;
        }

        match Goggles::open() {
            Ok(g) if g.adb_mode => {
                // Service mode is on but adb has not attached yet; wait for it.
                if sleep_interruptible(stop, Duration::from_secs(1)) {
                    return Ok(());
                }
            }
            Ok(g) => {
                let d = g.detect().map_err(|e| e.to_string())?;
                let model = d.model().unwrap_or("DJI goggles");
                let fw = d.firmware.as_deref().unwrap_or("unknown");
                println!(
                    "{model} (firmware {fw}) - turning on service mode (temporary, until the goggles are switched off)..."
                );
                g.enable().map_err(|e| e.to_string())?;
                if sleep_interruptible(stop, Duration::from_secs(2)) {
                    return Ok(());
                }
                said_waiting = false;
            }
            Err(GogglesError::NotConnected) => {
                if !said_waiting {
                    println!("Waiting for the goggles: switch DJI Goggles 3 on and connect them over USB-C...");
                    said_waiting = true;
                }
                if sleep_interruptible(stop, Duration::from_secs(2)) {
                    return Ok(());
                }
            }
            Err(GogglesError::Access) => {
                return Err(GogglesError::Access.to_string());
            }
            Err(e) => {
                info!("usb: {e}");
                if sleep_interruptible(stop, Duration::from_secs(1)) {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

pub fn run_with_stop(cli: Cli, stop: Arc<AtomicBool>) -> Result<(), String> {
    if cli.selfcheck {
        return selfcheck(&cli);
    }

    set_live_stats(None);

    // Optional 100 Hz virtual display for Extend Mode. Held alive until return/Drop.
    let (_virtual_guard, target) = if cli.extend && cli.source != Source::Test {
        set_status(Status::PreparingDisplay);
        let (guard, mon) = virtual_display::VirtualDisplayGuard::activate_100hz()?;
        let t = CaptureTarget {
            output_idx: mon.index,
            rect: Some((mon.x, mon.y, mon.width, mon.height)),
        };
        (Some(guard), t)
    } else {
        let monitors = virtual_display::enumerate_monitors();
        let chosen = monitors
            .iter()
            .find(|m| m.index == cli.monitor)
            .or_else(|| monitors.first());
        let t = match chosen {
            Some(m) => {
                info!("Selected monitor {}: {}", m.index, m.label);
                CaptureTarget {
                    output_idx: m.index,
                    rect: Some((m.x, m.y, m.width, m.height)),
                }
            }
            None => CaptureTarget::default(),
        };
        (None, t)
    };

    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }

    let fps = if cli.extend && cli.fps == 0 { 100 } else { cli.fps };
    let cfg = StreamConfig {
        host: "127.0.0.1".to_string(),
        port: deploy::EP_PORT,
        source_test: cli.source == Source::Test,
        target,
        fps,
        mbit: cli.mbit,
        keyframe_seconds: cli.keyframe_seconds,
        frames: cli.frames,
        headtrack: cli.headtrack,
        opentrack_port: cli.opentrack_port,
        blind_seconds: cli.blind_seconds,
        ffmpeg: cli.ffmpeg.clone(),
        encoder: cli.encoder.as_deref().and_then(Encoder::from_arg),
        capture: cli.capture.as_deref().and_then(Capture::from_arg),
    };

    println!("== goggles-link {} (Windows) ==", env!("CARGO_PKG_VERSION"));
    let adb_path = adb::find_adb(cli.adb.as_deref()).map_err(|e| e.to_string())?;
    let mut adb = Adb::new(adb_path);

    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        set_status(Status::WaitingForGoggles);
        reach_service_mode(&mut adb, &stop)?;
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }

        set_status(Status::Deploying);
        println!("Service mode is on. Installing the receiver in the goggles...");
        deploy::deploy(&adb)?;
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        println!("Receiver is running. Starting the picture...");

        let r = stream::run(&cfg, &stop, on_picture(), on_stats());
        match r {
            Ok(totals) => {
                set_live_stats(None);
                set_status(Status::Done);
                println!("\ndone: sent {} frames, goggles displayed {}", totals.sent, totals.shown);
                return Ok(());
            }
            Err(stream::StreamError::GogglesLost(e)) => {
                set_live_stats(None);
                if cli.once || stop.load(Ordering::Relaxed) {
                    return Err(e);
                }
                println!("\nThe connection to the goggles ended ({e}).");
                println!("Leave this window open: the picture comes back by itself when the goggles are there again.");
                if sleep_interruptible(&stop, Duration::from_secs(3)) {
                    return Ok(());
                }
            }
            Err(e) => {
                set_live_stats(None);
                set_status(Status::Error(e.to_string()));
                return Err(e.to_string());
            }
        }
    }
}

fn on_picture() -> impl FnMut(&str, &str, u16, u64) {
    |capture, enc, fps, shown| {
        set_status(Status::Streaming(format!("{capture} + {enc} at {fps} fps")));
        println!();
        println!("READY: the goggles are showing your screen ({shown} frames on their display so far).");
        println!("Put the goggles on. Leave this window open; press Ctrl+C to stop.");
        println!("  {capture} + {enc} at {fps} fps");
        println!();
    }
}

fn on_stats() -> impl FnMut(LiveStats) {
    |stats| {
        let line = stats.format_line();
        set_live_stats(Some(stats));
        print!("\r{line:<118}");
        let _ = std::io::stdout().flush();
    }
}

fn selfcheck(cli: &Cli) -> Result<(), String> {
    // ffmpeg
    match encoder::find_ffmpeg(cli.ffmpeg.as_deref()) {
        Ok(ff) => {
            let mut enc_cmd = std::process::Command::new(&ff);
            enc_cmd.args(["-hide_banner", "-encoders"]);
            paths::hide_console(&mut enc_cmd);
            match enc_cmd.output() {
                Ok(o) => {
                    let encs = String::from_utf8_lossy(&o.stdout);
                    let have: Vec<&str> = ["h264_nvenc", "h264_amf", "h264_qsv", "libx264"]
                        .into_iter()
                        .filter(|e| encs.contains(e))
                        .collect();
                    let mut flt_cmd = std::process::Command::new(&ff);
                    flt_cmd.args(["-hide_banner", "-filters"]);
                    paths::hide_console(&mut flt_cmd);
                    let has_dda = flt_cmd
                        .output()
                        .map(|f| String::from_utf8_lossy(&f.stdout).contains("ddagrab"))
                        .unwrap_or(false);
                    if have.contains(&"libx264") {
                        println!(
                            "PASS  ffmpeg: {ff} (encoders: {}; ddagrab: {})",
                            have.join(", "),
                            if has_dda { "yes" } else { "no" }
                        );
                    } else {
                        println!("FAIL  ffmpeg: {ff} has no software encoder (found: {})", have.join(", "));
                    }
                }
                Err(e) => println!("FAIL  ffmpeg: {e}"),
            }
        }
        Err(e) => println!("FAIL  ffmpeg: {e}"),
    }
    // adb
    match adb::find_adb(cli.adb.as_deref()) {
        Ok(a) => {
            let mut cmd = std::process::Command::new(&a);
            cmd.arg("version").env("ADB_MDNS", adb::ADB_MDNS);
            paths::hide_console(&mut cmd);
            let out = cmd.output();
            let v = out
                .map(|o| String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").to_string())
                .unwrap_or_default();
            println!("PASS  adb: {a} ({v})");
        }
        Err(e) => println!("FAIL  adb: {e}"),
    }
    // goggles receiver files (embedded)
    println!("PASS  receiver files for the goggles: embedded (6 files, natartos PR #5)");
    // monitors
    let monitors = virtual_display::enumerate_monitors();
    println!("PASS  monitors detected: {}", monitors.len());
    for m in &monitors {
        println!(
            "      [{}] {} ({} Hz{})",
            m.index,
            m.label,
            m.refresh_hz,
            if m.is_virtual { ", virtual" } else { "" }
        );
    }
    // virtual display driver & bundled drivers
    let bundled_drv = paths::bundled_drivers_dir()
        .map(|d| d.display().to_string())
        .unwrap_or_else(|| "not staged".to_string());
    if virtual_display::is_virtual_driver_installed() {
        println!("PASS  virtual display driver: installed (Extend Mode ready; drivers: {bundled_drv})");
    } else {
        println!("INFO  virtual display driver: not installed (Mirror Mode available; drivers: {bundled_drv})");
    }
    // Windows PnP driver state for DJI Goggles 3
    let pnp_nodes = winpnp::list_goggles_nodes();
    if !pnp_nodes.is_empty() {
        let mode = if winpnp::is_adb_mode(&pnp_nodes) {
            "adb"
        } else if winpnp::is_stock_mode(&pnp_nodes) {
            "stock"
        } else {
            "unknown"
        };
        println!("INFO  Windows USB PnP mode: {mode} ({} node(s))", pnp_nodes.len());
        for n in &pnp_nodes {
            if n.mi == Some(4) || n.mi == Some(2) {
                let svc = if n.service.is_empty() { "(none)" } else { &n.service };
                println!(
                    "      MI_{:02X}: driver={} problem={} ({})",
                    n.mi.unwrap_or(0),
                    svc,
                    n.problem,
                    n.name
                );
            }
        }
        if winpnp::duml_node_needing_driver(&pnp_nodes).is_some() {
            println!("INFO  MI_04 needs WinUSB driver — Goggles Link will bind Windows' in-box WinUSB automatically when you click Connect.");
        }
        if winpnp::adb_node_needing_driver(&pnp_nodes).is_some() {
            println!("INFO  MI_02 needs WinUSB ADB driver — Goggles Link will bind it automatically when you click Connect.");
        }
    }
    // goggles on USB
    match Goggles::open() {
        Ok(g) => {
            println!("PASS  goggles on USB ({} interface(s))", g.iface_summary.len());
            for s in &g.iface_summary {
                println!("      iface {s}");
            }
            match g.detect() {
                Ok(d) => println!(
                    "      detect: model={:?} firmware={:?} handshake_ok={}",
                    d.model(),
                    d.firmware,
                    d.handshake_ok
                ),
                Err(e) => println!("      detect: {e}"),
            }
        }
        Err(GogglesError::NotConnected) => {
            println!("INFO  goggles: not connected right now (connect them and run the program)")
        }
        Err(e) => println!("INFO  goggles: {e}"),
    }
    println!();
    println!("Report problems with the version and firmware here: {ISSUES}");
    Ok(())
}
