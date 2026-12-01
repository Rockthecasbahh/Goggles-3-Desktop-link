//! Windows monitor enumeration & 100 Hz Virtual Display Driver (Extend Mode).
//!
//! Mirror Mode lets the user pick any connected physical display.
//! Extend Mode enables the bundled signed Virtual Display Driver (MttVDD)
//! device node, ensures a 1920x1080 @ 100 Hz extended display is active, and
//! disables the virtual device node again when disconnecting or exiting.

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::process::Command;
use std::time::{Duration, Instant};

use log::{info, warn};
use windows_sys::Win32::Devices::Display::{SetDisplayConfig, SDC_APPLY, SDC_TOPOLOGY_EXTEND};
use windows_sys::Win32::Foundation::{CloseHandle, BOOL, LPARAM, RECT, TRUE};
use windows_sys::Win32::Graphics::Gdi::{
    ChangeDisplaySettingsExW, EnumDisplayDevicesW, EnumDisplayMonitors, EnumDisplaySettingsW,
    GetMonitorInfoW, CDS_UPDATEREGISTRY, DEVMODEW, DISP_CHANGE_SUCCESSFUL, DISPLAY_DEVICEW,
    DISPLAY_DEVICE_ACTIVE, DM_DISPLAYFREQUENCY, DM_PELSHEIGHT, DM_PELSWIDTH, ENUM_CURRENT_SETTINGS,
    HDC, HMONITOR, MONITORINFOEXW,
};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows_sys::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

pub const WIDTH: u32 = 1920;
pub const HEIGHT: u32 = 1080;
pub const REFRESH_HZ: u32 = 100;

const MONITORINFOF_PRIMARY: u32 = 1;

#[derive(Debug, Clone)]
pub struct MonitorInfo {
    /// Index passed to FFmpeg `ddagrab=output_idx={index}`.
    pub index: usize,
    /// Human-readable label shown in the GUI.
    pub label: String,
    /// Windows GDI device name (e.g. `\\.\DISPLAY1`).
    pub device_name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub refresh_hz: u32,
    pub is_primary: bool,
    pub is_virtual: bool,
}

fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    OsString::from_wide(&buf[..end]).to_string_lossy().into_owned()
}

fn to_wide_null(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

unsafe extern "system" fn enum_monitor_cb(
    hmon: HMONITOR,
    _hdc: HDC,
    _lprc: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let list = &mut *(lparam as *mut Vec<MONITORINFOEXW>);
    let mut info: MONITORINFOEXW = std::mem::zeroed();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(hmon, &mut info as *mut MONITORINFOEXW as *mut _) != 0 {
        list.push(info);
    }
    TRUE
}

fn query_adapter_info(device_name_wide: &[u16; 32]) -> (String, String, bool) {
    unsafe {
        let mut dd: DISPLAY_DEVICEW = std::mem::zeroed();
        dd.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
        let mut adapter_desc = String::new();
        let mut monitor_desc = String::new();

        let mut i = 0u32;
        while EnumDisplayDevicesW(std::ptr::null(), i, &mut dd, 0) != 0 {
            if dd.DeviceName == *device_name_wide && (dd.StateFlags & DISPLAY_DEVICE_ACTIVE) != 0 {
                adapter_desc = wide_to_string(&dd.DeviceString);
                let mut mon: DISPLAY_DEVICEW = std::mem::zeroed();
                mon.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
                if EnumDisplayDevicesW(dd.DeviceName.as_ptr(), 0, &mut mon, 0) != 0 {
                    monitor_desc = wide_to_string(&mon.DeviceString);
                }
                break;
            }
            i += 1;
        }

        let combined = format!("{adapter_desc} {monitor_desc}").to_ascii_lowercase();
        let is_virtual = combined.contains("virtual display")
            || combined.contains("mttvdd")
            || combined.contains("vdd")
            || combined.contains("iddsample")
            || combined.contains("parsec");
        (adapter_desc, monitor_desc, is_virtual)
    }
}

fn query_refresh_hz(device_name_wide: &[u16; 32]) -> u32 {
    unsafe {
        let mut dm: DEVMODEW = std::mem::zeroed();
        dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        if EnumDisplaySettingsW(device_name_wide.as_ptr(), ENUM_CURRENT_SETTINGS, &mut dm) != 0 {
            dm.dmDisplayFrequency
        } else {
            0
        }
    }
}

/// Enumerate all active Windows desktop monitors.
pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    let mut raw: Vec<MONITORINFOEXW> = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(enum_monitor_cb),
            &mut raw as *mut Vec<MONITORINFOEXW> as LPARAM,
        );
    }

    let mut monitors: Vec<MonitorInfo> = raw
        .into_iter()
        .enumerate()
        .map(|(idx, m)| {
            let rc = m.monitorInfo.rcMonitor;
            let width = rc.right - rc.left;
            let height = rc.bottom - rc.top;
            let is_primary = (m.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;
            let device_name = wide_to_string(&m.szDevice);
            let (adapter, mon_name, is_virtual) = query_adapter_info(&m.szDevice);
            let refresh_hz = query_refresh_hz(&m.szDevice);

            let display_tag = device_name.trim_start_matches(r"\\.\");
            let friendly = if !mon_name.is_empty() && mon_name != "Generic PnP Monitor" {
                mon_name
            } else if !adapter.is_empty() {
                adapter
            } else {
                display_tag.to_string()
            };
            let mut tags = Vec::new();
            if is_primary {
                tags.push("Primary");
            }
            if is_virtual {
                tags.push("Virtual");
            }
            let suffix = if tags.is_empty() {
                String::new()
            } else {
                format!(" [{}]", tags.join(", "))
            };
            let hz_str = if refresh_hz > 0 { format!(" @ {refresh_hz} Hz") } else { String::new() };
            let label = format!("{friendly} ({width}x{height}{hz_str}){suffix}");

            MonitorInfo {
                index: idx,
                label,
                device_name,
                x: rc.left,
                y: rc.top,
                width,
                height,
                refresh_hz,
                is_primary,
                is_virtual,
            }
        })
        .collect();

    // Put the primary monitor first (matching DXGI output_idx=0 convention), then sort by device name.
    monitors.sort_by(|a, b| {
        b.is_primary
            .cmp(&a.is_primary)
            .then_with(|| a.device_name.cmp(&b.device_name))
    });
    for (i, m) in monitors.iter_mut().enumerate() {
        m.index = i;
    }
    monitors
}

#[derive(Debug, Clone)]
struct VddDevice {
    instance_id: String,
    started: bool,
}

fn find_vdd_device() -> Option<VddDevice> {
    let mut cmd = Command::new("pnputil.exe");
    cmd.args(["/enum-devices", "/class", "Display"]);
    crate::paths::hide_console(&mut cmd);
    let out = cmd.output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);

    let mut cur_id: Option<String> = None;
    let mut cur_desc = String::new();
    let mut cur_status = String::new();

    let flush = |id: &Option<String>, desc: &str, status: &str| -> Option<VddDevice> {
        let id_str = id.as_ref()?;
        let low_id = id_str.to_ascii_lowercase();
        let low_desc = desc.to_ascii_lowercase();
        if low_id.contains("mttvdd") || low_desc.contains("virtual display driver") {
            Some(VddDevice {
                instance_id: id_str.clone(),
                started: status.eq_ignore_ascii_case("started"),
            })
        } else {
            None
        }
    };

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            if let Some(dev) = flush(&cur_id, &cur_desc, &cur_status) {
                return Some(dev);
            }
            cur_id = None;
            cur_desc.clear();
            cur_status.clear();
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim();
            let v = v.trim();
            if k.eq_ignore_ascii_case("Instance ID") {
                cur_id = Some(v.to_string());
            } else if k.eq_ignore_ascii_case("Device Description") {
                cur_desc = v.to_string();
            } else if k.eq_ignore_ascii_case("Status") {
                cur_status = v.to_string();
            }
        }
    }
    flush(&cur_id, &cur_desc, &cur_status)
}

/// Check whether the Virtual Display Driver is installed in Windows.
pub fn is_virtual_driver_installed() -> bool {
    find_vdd_device().is_some()
}

fn run_pnputil_device_action(action: &str, instance_id: &str) -> Result<(), String> {
    // Only invoke pnputil directly when already elevated; pnputil can exit 0 even on "Access is denied."
    if unsafe { IsUserAnAdmin() } != 0 {
        let mut cmd = Command::new("pnputil.exe");
        cmd.args([action, instance_id]);
        crate::paths::hide_console(&mut cmd);
        if let Ok(o) = cmd.output() {
            let text = format!(
                "{}\n{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            let low = text.to_ascii_lowercase();
            if o.status.success() && !low.contains("access is denied") && !low.contains("failed to") {
                return Ok(());
            }
            warn!("pnputil {action} {instance_id} output: {}", text.trim());
        }
    }

    // Request UAC elevation for pnputil.exe.
    let verb = to_wide_null("runas");
    let file = to_wide_null("pnputil.exe");
    let params_str = format!("{action} \"{instance_id}\"");
    let params = to_wide_null(&params_str);
    unsafe {
        let mut sei: SHELLEXECUTEINFOW = std::mem::zeroed();
        sei.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        sei.fMask = SEE_MASK_NOCLOSEPROCESS;
        sei.lpVerb = verb.as_ptr();
        sei.lpFile = file.as_ptr();
        sei.lpParameters = params.as_ptr();
        sei.nShow = SW_HIDE;

        if ShellExecuteExW(&mut sei) == 0 {
            return Err("elevation cancelled or failed while toggling Virtual Display Driver".to_string());
        }
        if !sei.hProcess.is_null() {
            WaitForSingleObject(sei.hProcess, INFINITE);
            let mut exit_code: u32 = 1;
            GetExitCodeProcess(sei.hProcess, &mut exit_code);
            CloseHandle(sei.hProcess);
            if exit_code != 0 {
                return Err(format!("pnputil {action} exited with code {exit_code}"));
            }
        }
    }
    Ok(())
}

fn ensure_extend_topology() {
    let rc = unsafe {
        SetDisplayConfig(
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            SDC_TOPOLOGY_EXTEND | SDC_APPLY,
        )
    };
    if rc == 0 {
        info!("Applied Windows Extend display topology (SetDisplayConfig)");
        return;
    }
    warn!("SetDisplayConfig(SDC_TOPOLOGY_EXTEND) returned {rc}, trying DisplaySwitch /extend");
    let mut cmd = Command::new("DisplaySwitch.exe");
    cmd.arg("/extend");
    crate::paths::hide_console(&mut cmd);
    let _ = cmd.output();
}

fn ensure_1080p_100hz(device_name: &str) -> bool {
    let wide_dev = to_wide_null(device_name);
    unsafe {
        let mut dm: DEVMODEW = std::mem::zeroed();
        dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        if EnumDisplaySettingsW(wide_dev.as_ptr(), ENUM_CURRENT_SETTINGS, &mut dm) == 0 {
            return false;
        }
        if dm.dmPelsWidth == WIDTH && dm.dmPelsHeight == HEIGHT && dm.dmDisplayFrequency == REFRESH_HZ {
            return true;
        }
        dm.dmPelsWidth = WIDTH;
        dm.dmPelsHeight = HEIGHT;
        dm.dmDisplayFrequency = REFRESH_HZ;
        dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
        let rc = ChangeDisplaySettingsExW(
            wide_dev.as_ptr(),
            &mut dm,
            std::ptr::null_mut(),
            CDS_UPDATEREGISTRY,
            std::ptr::null(),
        );
        if rc != DISP_CHANGE_SUCCESSFUL {
            warn!("ChangeDisplaySettingsExW({device_name}, 1920x1080@100Hz) returned {rc}");
        }
        rc == DISP_CHANGE_SUCCESSFUL
    }
}

/// RAII guard that enables the 1920x1080 @ 100 Hz virtual extended monitor
/// and disables it again when dropped (on Disconnect or window close).
pub struct VirtualDisplayGuard {
    instance_id: Option<String>,
}

impl VirtualDisplayGuard {
    /// Activate a 1080p @ 100 Hz extended virtual display and return its `MonitorInfo`.
    pub fn activate_100hz() -> Result<(Self, MonitorInfo), String> {
        let before = enumerate_monitors();
        if let Some(existing) = before.iter().find(|m| m.is_virtual).cloned() {
            info!("Reusing active virtual display: {}", existing.label);
            let _ = ensure_1080p_100hz(&existing.device_name);
            let refreshed = enumerate_monitors()
                .into_iter()
                .find(|m| m.device_name == existing.device_name)
                .unwrap_or(existing);
            return Ok((VirtualDisplayGuard { instance_id: None }, refreshed));
        }

        let vdd = find_vdd_device().ok_or_else(|| {
            "Virtual Display Driver is not installed. Run the Goggles Link installer to enable Extend Display mode."
                .to_string()
        })?;

        let mut activated_id = None;
        if !vdd.started {
            info!("Enabling Virtual Display Driver ({})...", vdd.instance_id);
            run_pnputil_device_action("/enable-device", &vdd.instance_id)?;
            // Verify the device actually started instead of silently staying disabled.
            let mut started = false;
            for _ in 0..6 {
                if find_vdd_device().map(|d| d.started).unwrap_or(false) {
                    started = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            if !started {
                return Err(format!(
                    "Virtual Display Driver ({}) stayed disabled after /enable-device (UAC declined or driver blocked)",
                    vdd.instance_id
                ));
            }
            activated_id = Some(vdd.instance_id.clone());
        }

        // Give Windows a moment to attach the Indirect Display output, then ensure Extend topology.
        std::thread::sleep(Duration::from_millis(1200));
        ensure_extend_topology();

        let deadline = Instant::now() + Duration::from_secs(12);
        let mut retried_topology = false;
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(400));
            let now = enumerate_monitors();
            let candidate = now
                .iter()
                .find(|m| m.is_virtual)
                .or_else(|| {
                    now.iter()
                        .find(|m| !before.iter().any(|b| b.device_name == m.device_name))
                })
                .cloned();
            if let Some(mon) = candidate {
                if ensure_1080p_100hz(&mon.device_name) {
                    std::thread::sleep(Duration::from_millis(300));
                }
                let final_mon = enumerate_monitors()
                    .into_iter()
                    .find(|m| m.device_name == mon.device_name)
                    .unwrap_or(mon);
                info!("Virtual display ready: {}", final_mon.label);
                return Ok((
                    VirtualDisplayGuard { instance_id: activated_id },
                    final_mon,
                ));
            }
            if !retried_topology && deadline.saturating_duration_since(Instant::now()) < Duration::from_secs(8) {
                retried_topology = true;
                ensure_extend_topology();
            }
        }

        // Clean up if enabling didn't produce a monitor in time.
        if let Some(id) = activated_id {
            let _ = run_pnputil_device_action("/disable-device", &id);
        }
        Err("Virtual Display Driver did not bring up an extended monitor within 12 seconds".to_string())
    }
}

impl Drop for VirtualDisplayGuard {
    fn drop(&mut self) {
        if let Some(id) = &self.instance_id {
            info!("Disabling virtual extended display ({id})...");
            if let Err(e) = run_pnputil_device_action("/disable-device", id) {
                warn!("Could not disable virtual display ({id}): {e}");
            }
        }
    }
}
