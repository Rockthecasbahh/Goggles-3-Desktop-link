//! adb client wrapper (Android platform-tools), pinned to the goggles.
//!
//! adb.exe is shelled out to silently (`CREATE_NO_WINDOW`), preferring the
//! bundled copy in `<exe_dir>\lib\adb.exe`.

use std::path::Path;
use std::process::{Command, Output};

pub const ADB_MDNS: &str = "0";

#[derive(Debug, thiserror::Error)]
pub enum AdbError {
    #[error("adb.exe not found; reinstall Goggles Link or set SHRAMKO_ADB")]
    NotFound,
    #[error("push {0} -> {1} failed: {2}")]
    Push(String, String, String),
    #[error("adb forward failed: {0}")]
    Forward(String),
}

/// Locate an `adb.exe` binary that answers `adb version`.
pub fn find_adb(explicit: Option<&str>) -> Result<String, AdbError> {
    let candidates: Vec<String> = std::iter::once(explicit.map(str::to_string))
        .chain(std::iter::once(std::env::var("SHRAMKO_ADB").ok()))
        .chain(std::iter::once(
            crate::paths::bundled("adb").map(|p| p.to_string_lossy().to_string()),
        ))
        .chain(std::iter::once(Some("adb.exe".to_string())))
        .chain(std::iter::once(Some("adb".to_string())))
        .flatten()
        .collect();
    for c in candidates {
        let mut cmd = Command::new(&c);
        cmd.arg("version")
            .env("ADB_MDNS", ADB_MDNS)
            .envs(crate::paths::bundled_env());
        crate::paths::hide_console(&mut cmd);
        if let Ok(o) = cmd.output() {
            if o.status.success() {
                return Ok(c);
            }
        }
    }
    Err(AdbError::NotFound)
}

pub struct Adb {
    pub path: String,
    pub serial: Option<String>,
}

impl Adb {
    pub fn new(path: String) -> Self {
        Adb { path, serial: None }
    }

    fn run(&self, args: &[&str], targeted: bool) -> Output {
        let mut cmd = Command::new(&self.path);
        if targeted {
            if let Some(s) = &self.serial {
                cmd.arg("-s").arg(s);
            }
        }
        cmd.args(args)
            .env("ADB_MDNS", ADB_MDNS)
            .envs(crate::paths::bundled_env());
        crate::paths::hide_console(&mut cmd);
        match cmd.output() {
            Ok(o) => o,
            Err(_) => Output { status: Default::default(), stdout: Vec::new(), stderr: Vec::new() },
        }
    }

    fn text(&self, args: &[&str], targeted: bool) -> String {
        let o = self.run(args, targeted);
        String::from_utf8_lossy(&o.stdout).to_string()
            + &String::from_utf8_lossy(&o.stderr)
    }

    pub fn shell(&self, cmd: &str) -> String {
        self.text(&["shell", cmd], true)
    }

    pub fn exec_out(&self, cmd: &str) -> Vec<u8> {
        self.run(&["exec-out", cmd], true).stdout
    }

    pub fn push(&self, local: &Path, remote: &str) -> Result<(), AdbError> {
        let o = self.run(&["push", local.to_str().unwrap_or(""), remote], true);
        if o.status.success() {
            Ok(())
        } else {
            Err(AdbError::Push(
                local.display().to_string(),
                remote.to_string(),
                String::from_utf8_lossy(&o.stderr).to_string(),
            ))
        }
    }

    pub fn forward(&self, port: u16) -> Result<(), AdbError> {
        self.forward_to(port, port)
    }

    pub fn forward_to(&self, local_port: u16, remote_port: u16) -> Result<(), AdbError> {
        let local = format!("tcp:{local_port}");
        let remote = format!("tcp:{remote_port}");
        let o = self.run(&["forward", &local, &remote], true);
        if o.status.success() {
            Ok(())
        } else {
            Err(AdbError::Forward(String::from_utf8_lossy(&o.stderr).to_string()))
        }
    }

    /// `[(serial, state, description)]` as `adb devices -l` sees them.
    pub fn devices(&self) -> Vec<(String, String, String)> {
        let out = self.text(&["devices", "-l"], false);
        let mut rows = Vec::new();
        for ln in out.lines().skip(1) {
            let parts: Vec<&str> = ln.split_whitespace().collect();
            if parts.len() >= 2 {
                rows.push((
                    parts[0].to_string(),
                    parts[1].to_string(),
                    parts[2..].join(" "),
                ));
            }
        }
        rows
    }

    /// Serial of the goggles in service mode, or None. Remembers it.
    pub fn find_goggles(&mut self) -> Option<String> {
        let ready: Vec<(String, String)> = self
            .devices()
            .into_iter()
            .filter(|(_, st, _)| st == "device")
            .map(|(s, _, d)| (s, d))
            .collect();
        for (s, d) in &ready {
            let low = d.to_ascii_lowercase();
            if low.contains("zv90") || low.contains("e3t") || low.contains("dji") {
                self.serial = Some(s.clone());
                return Some(s.clone());
            }
        }
        for (s, _) in &ready {
            let out = self.shell_on(s, "pidof dji_glasses");
            if !out.trim().is_empty() {
                self.serial = Some(s.clone());
                return Some(s.clone());
            }
        }
        None
    }

    fn shell_on(&self, serial: &str, cmd_str: &str) -> String {
        let mut cmd = Command::new(&self.path);
        cmd.arg("-s")
            .arg(serial)
            .args(["shell", cmd_str])
            .env("ADB_MDNS", ADB_MDNS)
            .envs(crate::paths::bundled_env());
        crate::paths::hide_console(&mut cmd);
        match cmd.output() {
            Ok(o) => String::from_utf8_lossy(&o.stdout).to_string(),
            Err(_) => String::new(),
        }
    }

    pub fn kill_server(&self) {
        let mut cmd = Command::new(&self.path);
        cmd.args(["kill-server"])
            .env("ADB_MDNS", ADB_MDNS)
            .envs(crate::paths::bundled_env());
        crate::paths::hide_console(&mut cmd);
        let _ = cmd.output();
    }
}

/// Ensure `~/.android/adb_usb.ini` (or `%USERPROFILE%\.android\adb_usb.ini`)
/// lists DJI's USB vendor ID (`0x2CA3`). Returns `true` if created or updated.
pub fn ensure_adb_usb_ini() -> bool {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(std::path::PathBuf::from);
    let home = match home {
        Some(h) => h,
        None => return false,
    };
    let dir = home.join(".android");
    let ini = dir.join("adb_usb.ini");
    let existing = std::fs::read_to_string(&ini).unwrap_or_default();
    if existing
        .lines()
        .any(|l| l.trim().eq_ignore_ascii_case("0x2ca3"))
    {
        return false;
    }
    if std::fs::create_dir_all(&dir).is_err() {
        return false;
    }
    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str("0x2CA3\n");
    std::fs::write(&ini, updated).is_ok()
}
