#![cfg(target_os = "windows")]
//! Windows monitor enumeration & 100 Hz Virtual Display Driver (Extend Screen).
//!
//! Mirror Screen lets the user pick any connected physical display.
//! Extend Screen keeps the signed Virtual Display Driver (MttVDD) device enabled
//! once (installed by the elevated installer) and dynamically attaches/detaches
//! its 1920x1080 @ 100 Hz monitor in Windows' display topology using non-elevated
//! Win32 CCD (`QueryDisplayConfig` / `SetDisplayConfig`) APIs — zero UAC prompts
//! and zero `pnputil` calls at runtime.

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::process::Command;
use std::time::{Duration, Instant};

use log::{info, warn};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Enable_DevNode, CM_Get_DevNode_Status, SetupDiCallClassInstaller,
    SetupDiCreateDeviceInfoList, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
    SetupDiGetClassDevsW, SetupDiGetDeviceInstanceIdW, SetupDiGetDeviceRegistryPropertyW,
    SetupDiOpenDeviceInfoW, SetupDiSetClassInstallParamsW, DICS_ENABLE, DICS_FLAG_GLOBAL,
    DIF_PROPERTYCHANGE, DIGCF_ALLCLASSES, DIGCF_PRESENT, HDEVINFO, SPDRP_DEVICEDESC,
    SPDRP_HARDWAREID, SP_CLASSINSTALL_HEADER, SP_DEVINFO_DATA, SP_PROPCHANGE_PARAMS,
};
use windows_sys::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig, SetDisplayConfig,
    DISPLAYCONFIG_ADAPTER_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
    QDC_ALL_PATHS, QDC_ONLY_ACTIVE_PATHS, SDC_ALLOW_CHANGES, SDC_APPLY, SDC_SAVE_TO_DATABASE,
    SDC_TOPOLOGY_EXTEND, SDC_USE_SUPPLIED_DISPLAY_CONFIG,
};
use windows_sys::Win32::Foundation::{BOOL, ERROR_INSUFFICIENT_BUFFER, INVALID_HANDLE_VALUE, LPARAM, RECT, TRUE};
use windows_sys::Win32::Graphics::Gdi::{
    ChangeDisplaySettingsExW, EnumDisplayDevicesW, EnumDisplayMonitors, EnumDisplaySettingsW,
    GetMonitorInfoW, CDS_UPDATEREGISTRY, DEVMODEW, DISP_CHANGE_SUCCESSFUL, DISPLAY_DEVICEW,
    DISPLAY_DEVICE_ACTIVE, DM_DISPLAYFREQUENCY, DM_PELSHEIGHT, DM_PELSWIDTH, ENUM_CURRENT_SETTINGS,
    HDC, HMONITOR, MONITORINFOEXW,
};
use windows_sys::Win32::UI::Shell::IsUserAnAdmin;

pub const WIDTH: u32 = 1920;
pub const HEIGHT: u32 = 1080;
pub const REFRESH_HZ: u32 = 100;

const MONITORINFOF_PRIMARY: u32 = 1;
const DISPLAYCONFIG_PATH_ACTIVE: u32 = 0x0000_0001;
const DISPLAYCONFIG_PATH_MODE_IDX_INVALID: u32 = 0xFFFF_FFFF;
const DN_STARTED: u32 = 0x0000_0008;
const CM_PROB_DISABLED: u32 = 22;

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

fn wide_multi_to_lowercase(buf: &[u16]) -> String {
    let end = buf
        .windows(2)
        .position(|w| w[0] == 0 && w[1] == 0)
        .map(|i| i + 1)
        .unwrap_or(buf.len());
    OsString::from_wide(&buf[..end])
        .to_string_lossy()
        .to_ascii_lowercase()
}

fn to_wide_null(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn is_mttvdd_name(text: &str) -> bool {
    let low = text.to_ascii_lowercase();
    if low.contains("sudomaker") {
        return false;
    }
    low.contains("mttvdd") || low.contains("virtual display driver")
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

        let is_virtual = is_mttvdd_name(&adapter_desc) || is_mttvdd_name(&monitor_desc);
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
    disabled: bool,
}

fn get_dev_reg_multi_or_str(h: HDEVINFO, dd: &SP_DEVINFO_DATA, prop: u32) -> String {
    let mut buf = [0u16; 512];
    let mut req = 0u32;
    let ok = unsafe {
        SetupDiGetDeviceRegistryPropertyW(
            h,
            dd,
            prop,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut u8,
            (buf.len() * 2) as u32,
            &mut req,
        )
    };
    if ok != 0 {
        wide_multi_to_lowercase(&buf)
    } else {
        String::new()
    }
}

fn find_vdd_device() -> Option<VddDevice> {
    let h = unsafe {
        SetupDiGetClassDevsW(
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            DIGCF_PRESENT | DIGCF_ALLCLASSES,
        )
    };
    if h == INVALID_HANDLE_VALUE as isize || h == 0 {
        return None;
    }

    let mut found: Option<VddDevice> = None;
    let mut idx = 0u32;
    loop {
        let mut dd: SP_DEVINFO_DATA = unsafe { std::mem::zeroed() };
        dd.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
        if unsafe { SetupDiEnumDeviceInfo(h, idx, &mut dd) } == 0 {
            break;
        }
        idx += 1;

        let mut id_buf = [0u16; 512];
        if unsafe {
            SetupDiGetDeviceInstanceIdW(
                h,
                &dd,
                id_buf.as_mut_ptr(),
                id_buf.len() as u32,
                std::ptr::null_mut(),
            )
        } == 0
        {
            continue;
        }
        let instance_id = wide_to_string(&id_buf);
        let hw_ids = get_dev_reg_multi_or_str(h, &dd, SPDRP_HARDWAREID);
        let desc = get_dev_reg_multi_or_str(h, &dd, SPDRP_DEVICEDESC);

        let is_match = hw_ids.contains("mttvdd")
            || (desc.contains("virtual display driver") && !desc.contains("sudomaker"));
        if !is_match {
            continue;
        }

        let mut status = 0u32;
        let mut problem = 0u32;
        let rc = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, dd.DevInst, 0) };
        let started = rc == 0 && (status & DN_STARTED) != 0 && problem == 0;
        let disabled = rc == 0 && problem == CM_PROB_DISABLED;

        found = Some(VddDevice {
            instance_id,
            started,
            disabled,
        });
        break;
    }

    unsafe {
        SetupDiDestroyDeviceInfoList(h);
    }
    found
}

/// Check whether the MttVDD Virtual Display Driver is installed and enabled (ready for zero-prompt Extend Screen).
pub fn is_virtual_driver_installed() -> bool {
    find_vdd_device().map(|d| d.started).unwrap_or(false)
}

/// Check whether the MttVDD Virtual Display Driver is installed but currently disabled in Device Manager.
pub fn is_virtual_driver_disabled() -> bool {
    find_vdd_device()
        .map(|d| !d.started && d.disabled)
        .unwrap_or(false)
}

/// Enable the MttVDD device node in-process via SetupAPI + CfgMgr32.
/// Intended for elevated setup (`goggles-link.exe --enable-vdd` or when already admin).
/// Never spawns UAC or `pnputil.exe`.
pub fn enable_vdd_device() -> Result<(), String> {
    let vdd = find_vdd_device().ok_or_else(|| {
        "Virtual Display Driver (Root\\MttVDD) is not installed.".to_string()
    })?;
    if vdd.started {
        return Ok(());
    }

    let h = unsafe { SetupDiCreateDeviceInfoList(std::ptr::null(), std::ptr::null_mut()) };
    if h == INVALID_HANDLE_VALUE as isize || h == 0 {
        return Err("SetupDiCreateDeviceInfoList failed".to_string());
    }

    let res = (|| -> Result<(), String> {
        let mut dd: SP_DEVINFO_DATA = unsafe { std::mem::zeroed() };
        dd.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
        let inst_w = to_wide_null(&vdd.instance_id);
        if unsafe {
            SetupDiOpenDeviceInfoW(h, inst_w.as_ptr(), std::ptr::null_mut(), 0, &mut dd)
        } == 0
        {
            return Err(format!("SetupDiOpenDeviceInfoW({}) failed", vdd.instance_id));
        }

        let params = SP_PROPCHANGE_PARAMS {
            ClassInstallHeader: SP_CLASSINSTALL_HEADER {
                cbSize: std::mem::size_of::<SP_CLASSINSTALL_HEADER>() as u32,
                InstallFunction: DIF_PROPERTYCHANGE,
            },
            StateChange: DICS_ENABLE,
            Scope: DICS_FLAG_GLOBAL,
            HwProfile: 0,
        };
        if unsafe {
            SetupDiSetClassInstallParamsW(
                h,
                &dd,
                &params.ClassInstallHeader,
                std::mem::size_of::<SP_PROPCHANGE_PARAMS>() as u32,
            )
        } != 0
        {
            let _ = unsafe { SetupDiCallClassInstaller(DIF_PROPERTYCHANGE, h, &dd) };
        }
        let _ = unsafe { CM_Enable_DevNode(dd.DevInst, 0) };
        Ok(())
    })();

    unsafe {
        SetupDiDestroyDeviceInfoList(h);
    }
    res?;

    for _ in 0..20 {
        if find_vdd_device().map(|d| d.started).unwrap_or(false) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }

    Err(format!(
        "Virtual Display Driver ({}) did not start after enabling",
        vdd.instance_id
    ))
}

fn query_ccd_paths(flags: u32) -> Result<Vec<DISPLAYCONFIG_PATH_INFO>, String> {
    let mut num_paths = 0u32;
    let mut num_modes = 0u32;
    loop {
        let rc = unsafe { GetDisplayConfigBufferSizes(flags, &mut num_paths, &mut num_modes) };
        if rc != 0 {
            return Err(format!("GetDisplayConfigBufferSizes failed with error {rc}"));
        }
        let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = vec![unsafe { std::mem::zeroed() }; num_paths as usize];
        let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = vec![unsafe { std::mem::zeroed() }; num_modes as usize];
        let rc = unsafe {
            QueryDisplayConfig(
                flags,
                &mut num_paths,
                paths.as_mut_ptr(),
                &mut num_modes,
                modes.as_mut_ptr(),
                std::ptr::null_mut(),
            )
        };
        if rc == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        if rc != 0 {
            return Err(format!("QueryDisplayConfig failed with error {rc}"));
        }
        paths.truncate(num_paths as usize);
        return Ok(paths);
    }
}

fn query_adapter_device_path(adapter_id: windows_sys::Win32::Foundation::LUID) -> String {
    unsafe {
        let mut req: DISPLAYCONFIG_ADAPTER_NAME = std::mem::zeroed();
        req.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME,
            size: std::mem::size_of::<DISPLAYCONFIG_ADAPTER_NAME>() as u32,
            adapterId: adapter_id,
            id: 0,
        };
        if DisplayConfigGetDeviceInfo(&mut req.header) == 0 {
            wide_to_string(&req.adapterDevicePath).to_ascii_lowercase()
        } else {
            String::new()
        }
    }
}

fn query_source_gdi_name(
    adapter_id: windows_sys::Win32::Foundation::LUID,
    source_id: u32,
) -> Option<[u16; 32]> {
    unsafe {
        let mut req: DISPLAYCONFIG_SOURCE_DEVICE_NAME = std::mem::zeroed();
        req.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
            adapterId: adapter_id,
            id: source_id,
        };
        if DisplayConfigGetDeviceInfo(&mut req.header) == 0 {
            Some(req.viewGdiDeviceName)
        } else {
            None
        }
    }
}

fn gdi_device_is_mttvdd(gdi_name: &[u16; 32]) -> bool {
    unsafe {
        let mut dd: DISPLAY_DEVICEW = std::mem::zeroed();
        dd.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
        let mut i = 0u32;
        while EnumDisplayDevicesW(std::ptr::null(), i, &mut dd, 0) != 0 {
            if dd.DeviceName == *gdi_name {
                let desc = wide_to_string(&dd.DeviceString);
                if is_mttvdd_name(&desc) {
                    return true;
                }
            }
            i += 1;
        }
    }
    false
}

fn is_mttvdd_path(path: &DISPLAYCONFIG_PATH_INFO, vdd_id_hash: Option<&str>) -> bool {
    let adapter_path = query_adapter_device_path(path.targetInfo.adapterId);
    if !adapter_path.is_empty() {
        if let Some(hash) = vdd_id_hash {
            if adapter_path.contains(hash) {
                return true;
            }
        }
        if adapter_path.contains("mttvdd") {
            return true;
        }
    }
    if let Some(gdi_name) = query_source_gdi_name(path.sourceInfo.adapterId, path.sourceInfo.id) {
        if gdi_device_is_mttvdd(&gdi_name) {
            return true;
        }
    }
    false
}

fn clear_mode_indices(paths: &mut [DISPLAYCONFIG_PATH_INFO]) {
    for p in paths {
        p.sourceInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        p.targetInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
    }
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

fn attach_virtual_display_via_ccd(vdd_id_hash: Option<&str>) -> Result<(), String> {
    let all_paths = query_ccd_paths(QDC_ALL_PATHS)?;
    let mut active_paths: Vec<DISPLAYCONFIG_PATH_INFO> = all_paths
        .iter()
        .copied()
        .filter(|p| (p.flags & DISPLAYCONFIG_PATH_ACTIVE) != 0)
        .collect();

    if active_paths
        .iter()
        .any(|p| is_mttvdd_path(p, vdd_id_hash))
    {
        return Ok(());
    }

    let candidate = all_paths.iter().copied().find(|p| {
        (p.flags & DISPLAYCONFIG_PATH_ACTIVE) == 0
            && p.targetInfo.targetAvailable != 0
            && is_mttvdd_path(p, vdd_id_hash)
            && !active_paths.iter().any(|a| {
                a.sourceInfo.adapterId.LowPart == p.sourceInfo.adapterId.LowPart
                    && a.sourceInfo.adapterId.HighPart == p.sourceInfo.adapterId.HighPart
                    && a.sourceInfo.id == p.sourceInfo.id
            })
    });

    let Some(mut path) = candidate else {
        info!("No inactive MttVDD CCD path found; applying Extend topology");
        ensure_extend_topology();
        return Ok(());
    };

    path.flags |= DISPLAYCONFIG_PATH_ACTIVE;
    active_paths.push(path);
    clear_mode_indices(&mut active_paths);

    let rc = unsafe {
        SetDisplayConfig(
            active_paths.len() as u32,
            active_paths.as_ptr(),
            0,
            std::ptr::null(),
            SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES | SDC_SAVE_TO_DATABASE,
        )
    };
    if rc != 0 {
        warn!("SetDisplayConfig(attach MttVDD) returned {rc}, falling back to SDC_TOPOLOGY_EXTEND");
        ensure_extend_topology();
    } else {
        info!("Attached Virtual Display Driver monitor via CCD (no elevation)");
    }
    Ok(())
}

/// Detach any active MttVDD virtual display path from the Windows desktop topology (no UAC).
pub fn detach_virtual_displays() -> Result<(), String> {
    let vdd_hash = find_vdd_device().map(|d| d.instance_id.replace('\\', "#").to_ascii_lowercase());
    let active_paths = query_ccd_paths(QDC_ONLY_ACTIVE_PATHS)?;
    let mut kept: Vec<DISPLAYCONFIG_PATH_INFO> = active_paths
        .iter()
        .copied()
        .filter(|p| !is_mttvdd_path(p, vdd_hash.as_deref()))
        .collect();

    if kept.len() == active_paths.len() {
        return Ok(());
    }
    if kept.is_empty() {
        warn!("Refusing to detach the only active display");
        return Ok(());
    }

    clear_mode_indices(&mut kept);
    let rc = unsafe {
        SetDisplayConfig(
            kept.len() as u32,
            kept.as_ptr(),
            0,
            std::ptr::null(),
            SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES | SDC_SAVE_TO_DATABASE,
        )
    };
    if rc != 0 {
        return Err(format!("SetDisplayConfig(detach MttVDD) returned error {rc}"));
    }
    info!("Detached Virtual Display Driver monitor from desktop topology");
    Ok(())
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

/// RAII guard that attaches the 1920x1080 @ 100 Hz virtual extended monitor
/// via non-elevated CCD APIs and detaches it again when dropped.
pub struct VirtualDisplayGuard {
    detach_on_drop: bool,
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
            return Ok((VirtualDisplayGuard { detach_on_drop: false }, refreshed));
        }

        let vdd = find_vdd_device().ok_or_else(|| {
            "Virtual Display Driver is not installed. Run GogglesLink-Setup.exe to enable Extend Screen."
                .to_string()
        })?;

        if !vdd.started {
            if unsafe { IsUserAnAdmin() } != 0 {
                info!("Enabling Virtual Display Driver ({}) in-process...", vdd.instance_id);
                enable_vdd_device()?;
            } else {
                return Err(
                    "Virtual Display Driver is currently disabled in Windows Device Manager. \
                     Run GogglesLink-Setup.exe once (or enable 'Virtual Display Driver' in Device Manager) \
                     — after that, Extend Screen toggles instantly with no admin prompt."
                        .to_string(),
                );
            }
        }

        let vdd_hash = vdd.instance_id.replace('\\', "#").to_ascii_lowercase();
        attach_virtual_display_via_ccd(Some(&vdd_hash))?;

        let deadline = Instant::now() + Duration::from_secs(8);
        let mut retried = false;
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(300));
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
                    std::thread::sleep(Duration::from_millis(250));
                }
                let final_mon = enumerate_monitors()
                    .into_iter()
                    .find(|m| m.device_name == mon.device_name)
                    .unwrap_or(mon);
                info!("Virtual display ready: {}", final_mon.label);
                return Ok((
                    VirtualDisplayGuard { detach_on_drop: true },
                    final_mon,
                ));
            }
            if !retried && deadline.saturating_duration_since(Instant::now()) < Duration::from_secs(5) {
                retried = true;
                let _ = attach_virtual_display_via_ccd(Some(&vdd_hash));
            }
        }

        let _ = detach_virtual_displays();
        Err("Virtual Display Driver did not bring up an extended monitor within 8 seconds".to_string())
    }
}

impl Drop for VirtualDisplayGuard {
    fn drop(&mut self) {
        if self.detach_on_drop {
            if let Err(e) = detach_virtual_displays() {
                warn!("Could not detach virtual display: {e}");
            }
        }
    }
}
