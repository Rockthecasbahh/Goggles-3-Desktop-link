//! Locate files bundled next to the executable, for a self-contained Windows build.
//!
//! A packaged release is a directory tree:
//!
//! ```text
//! Goggles Link\
//!   goggles-link.exe
//!   lib\
//!     ffmpeg.exe
//!     adb.exe
//!     AdbWinApi.dll
//!     AdbWinUsbApi.dll
//!   drivers\
//!     dji-goggles3-winusb.inf
//!     vdd\
//! ```
//!
//! At run time the app prefers these bundled tools over anything on `PATH`,
//! so the user needs nothing else installed.

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Suppress console window flashes when spawning helper CLI tools (`adb.exe`, `ffmpeg.exe`).
pub fn hide_console(cmd: &mut Command) {
    cmd.creation_flags(CREATE_NO_WINDOW);
}

/// The directory holding bundled runtime tools: `<exe_dir>\lib`.
pub fn bundled_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.join("lib");
    if dir.is_dir() {
        Some(dir)
    } else {
        None
    }
}

/// The directory holding bundled drivers: `<exe_dir>\drivers`.
pub fn bundled_drivers_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.join("drivers");
    if dir.is_dir() {
        Some(dir)
    } else {
        None
    }
}

/// Path to a bundled file `name` (or `name.exe`) in `<exe_dir>\lib`, if present.
pub fn bundled(name: &str) -> Option<PathBuf> {
    let dir = bundled_dir()?;
    let exact = dir.join(name);
    if exact.is_file() {
        return Some(exact);
    }
    if !name.to_ascii_lowercase().ends_with(".exe") {
        let with_exe = dir.join(format!("{name}.exe"));
        if with_exe.is_file() {
            return Some(with_exe);
        }
    }
    None
}

/// Environment additions for bundled subprocesses (none needed on Windows).
pub fn bundled_env() -> Vec<(String, String)> {
    Vec::new()
}
