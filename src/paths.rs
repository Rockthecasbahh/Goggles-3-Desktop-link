//! Locate files bundled next to the executable, for self-contained builds.
//!
//! At run time the app prefers bundled tools in `<exe_dir>/lib` over anything
//! on `PATH`, so the user needs nothing else installed.

use std::path::PathBuf;
use std::process::Command;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Suppress console window flashes on Windows when spawning helper CLI tools.
pub fn hide_console(cmd: &mut Command) {
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    #[cfg(not(target_os = "windows"))]
    let _ = cmd;
}

/// The directory holding bundled runtime tools: `<exe_dir>/lib`.
pub fn bundled_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.join("lib");
    if dir.is_dir() {
        Some(dir)
    } else {
        None
    }
}

/// The directory holding bundled drivers: `<exe_dir>/drivers` (Windows).
#[allow(dead_code)]
pub fn bundled_drivers_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.join("drivers");
    if dir.is_dir() {
        Some(dir)
    } else {
        None
    }
}

/// Path to a bundled file `name` (or `name.exe` on Windows) in `<exe_dir>/lib`, if present.
pub fn bundled(name: &str) -> Option<PathBuf> {
    let dir = bundled_dir()?;
    let exact = dir.join(name);
    if exact.is_file() {
        return Some(exact);
    }
    #[cfg(target_os = "windows")]
    if !name.to_ascii_lowercase().ends_with(".exe") {
        let with_exe = dir.join(format!("{name}.exe"));
        if with_exe.is_file() {
            return Some(with_exe);
        }
    }
    None
}

/// Environment additions for bundled subprocesses.
pub fn bundled_env() -> Vec<(String, String)> {
    #[cfg(target_os = "linux")]
    {
        let mut envs = Vec::new();
        if let Some(dir) = bundled_dir() {
            let dir_s = dir.to_string_lossy().to_string();
            let ld = match std::env::var("LD_LIBRARY_PATH") {
                Ok(cur) if !cur.is_empty() => format!("{dir_s}:{cur}"),
                _ => dir_s,
            };
            envs.push(("LD_LIBRARY_PATH".to_string(), ld));

            let gst_dir = dir.join("gst");
            if gst_dir.is_dir() {
                envs.push((
                    "GST_PLUGIN_SYSTEM_PATH_1_0".to_string(),
                    gst_dir.to_string_lossy().to_string(),
                ));
                envs.push((
                    "GST_PLUGIN_PATH_1_0".to_string(),
                    gst_dir.to_string_lossy().to_string(),
                ));
                let scanner = gst_dir.join("gst-plugin-scanner");
                if scanner.is_file() {
                    envs.push((
                        "GST_PLUGIN_SCANNER_1_0".to_string(),
                        scanner.to_string_lossy().to_string(),
                    ));
                }
            }
            let spa_dir = dir.join("spa-0.2");
            if spa_dir.is_dir() {
                envs.push((
                    "SPA_PLUGIN_DIR".to_string(),
                    spa_dir.to_string_lossy().to_string(),
                ));
            }
            let pw_dir = dir.join("pipewire-0.3");
            if pw_dir.is_dir() {
                envs.push((
                    "PIPEWIRE_MODULE_DIR".to_string(),
                    pw_dir.to_string_lossy().to_string(),
                ));
            }
        }
        envs
    }
    #[cfg(not(target_os = "linux"))]
    {
        Vec::new()
    }
}
