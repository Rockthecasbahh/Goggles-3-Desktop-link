#![cfg(target_os = "windows")]
//! Windows Plug-and-Play helpers using Win32 SetupAPI + CfgMgr32.
//!
//! Inspects DJI Goggles 3 USB interfaces (`VID_2CA3&PID_0020`) and binds
//! Microsoft's in-box WHQL-signed `C:\Windows\INF\winusb.inf` driver to
//! `MI_04` (DUML control) and `MI_02` (ADB service mode) without any
//! third-party driver installer or Zadig.

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::process::Command;
use std::time::Duration;

use log::{info, warn};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Disable_DevNode, CM_Enable_DevNode, CM_Get_DevNode_Status, DiInstallDevice,
    SetupDiBuildDriverInfoList, SetupDiCreateDeviceInfoList, SetupDiDestroyDeviceInfoList,
    SetupDiEnumDeviceInfo, SetupDiEnumDriverInfoW, SetupDiGetClassDevsW,
    SetupDiGetDeviceInstallParamsW, SetupDiGetDeviceInstanceIdW,
    SetupDiGetDeviceRegistryPropertyW, SetupDiOpenDevRegKey, SetupDiOpenDeviceInfoW,
    SetupDiSetDeviceInstallParamsW, SetupDiSetDeviceRegistryPropertyW, SetupDiSetSelectedDriverW,
    DICS_FLAG_GLOBAL, DIGCF_ALLCLASSES, DIGCF_PRESENT, DIREG_DEV, DI_ENUMSINGLEINF,
    DI_FLAGSEX_ALLOWEXCLUDEDDRVS, HDEVINFO, SPDIT_CLASSDRIVER, SPDRP_CLASSGUID, SPDRP_DEVICEDESC,
    SPDRP_FRIENDLYNAME, SPDRP_SERVICE, SP_DEVINFO_DATA, SP_DEVINSTALL_PARAMS_W,
    SP_DRVINFO_DATA_V2_W,
};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Registry::{RegCloseKey, RegSetValueExW, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_MULTI_SZ};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows_sys::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

pub const VIDPID: &str = "VID_2CA3&PID_0020";
pub const DUML_GUID: &str = "{5C1B7A0E-3B6D-4E0A-9C55-6A7B0D2E9F31}";
pub const ADB_GUID: &str = "{F72FE0D4-CBCB-407D-8814-9ED673D0DD6B}";
const USBDEVICE_CLASS_GUID: &str = "{88BAE032-5A81-49F0-BC3D-A4FF138216D6}";

#[derive(Debug, Clone)]
pub struct UsbNode {
    pub instance_id: String,
    pub mi: Option<u8>,
    pub service: String,
    pub name: String,
    pub problem: u32,
}

fn to_wide_null(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    OsString::from_wide(&buf[..end]).to_string_lossy().into_owned()
}

fn parse_mi(instance_id: &str) -> Option<u8> {
    let upper = instance_id.to_ascii_uppercase();
    let idx = upper.find("&MI_")?;
    let rest = &upper[idx + 4..];
    let hex: String = rest.chars().take(2).collect();
    u8::from_str_radix(&hex, 16).ok()
}

fn get_reg_prop_string(h: HDEVINFO, dd: &SP_DEVINFO_DATA, prop: u32) -> String {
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
        wide_to_string(&buf)
    } else {
        String::new()
    }
}

/// List all present Windows PnP USB device nodes belonging to `VID_2CA3&PID_0020`.
pub fn list_goggles_nodes() -> Vec<UsbNode> {
    let enumerator = to_wide_null("USB");
    let h = unsafe {
        SetupDiGetClassDevsW(
            std::ptr::null(),
            enumerator.as_ptr(),
            std::ptr::null_mut(),
            DIGCF_PRESENT | DIGCF_ALLCLASSES,
        )
    };
    if h == INVALID_HANDLE_VALUE as isize || h == 0 {
        return Vec::new();
    }

    let mut out = Vec::new();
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
        if !instance_id.to_ascii_uppercase().contains(VIDPID) {
            continue;
        }

        let mut status = 0u32;
        let mut problem = 0u32;
        unsafe {
            CM_Get_DevNode_Status(&mut status, &mut problem, dd.DevInst, 0);
        }

        let service = get_reg_prop_string(h, &dd, SPDRP_SERVICE);
        let friendly = get_reg_prop_string(h, &dd, SPDRP_FRIENDLYNAME);
        let desc = get_reg_prop_string(h, &dd, SPDRP_DEVICEDESC);
        let name = if !friendly.is_empty() { friendly } else { desc };
        let mi = parse_mi(&instance_id);

        out.push(UsbNode {
            instance_id,
            mi,
            service,
            name,
            problem,
        });
    }

    unsafe {
        SetupDiDestroyDeviceInfoList(h);
    }
    out
}

/// True when goggles are in stock mode (exposing bulk interfaces MI_03..MI_07).
pub fn is_stock_mode(nodes: &[UsbNode]) -> bool {
    nodes
        .iter()
        .filter_map(|n| n.mi)
        .any(|mi| (3..=7).contains(&mi))
}

/// True when goggles have re-enumerated into service (ADB) mode (only MI_00..MI_02).
pub fn is_adb_mode(nodes: &[UsbNode]) -> bool {
    if nodes.is_empty() || is_stock_mode(nodes) {
        return false;
    }
    let has_adb_name = nodes
        .iter()
        .any(|n| n.name.to_ascii_uppercase().contains("ADB"));
    let all_adb_mis = nodes
        .iter()
        .filter_map(|n| n.mi)
        .all(|mi| mi <= 2);
    has_adb_name || (all_adb_mis && nodes.iter().any(|n| n.mi == Some(2)))
}

fn has_usable_usb_driver(node: &UsbNode) -> bool {
    if node.problem != 0 {
        return false;
    }
    let svc = node.service.to_ascii_uppercase();
    svc == "WINUSB" || svc.starts_with("LIBUSB0")
}

/// If stock-mode `MI_04` lacks a usable driver (Problem 28 / no WinUSB), return its instance ID.
pub fn duml_node_needing_driver(nodes: &[UsbNode]) -> Option<String> {
    if !is_stock_mode(nodes) {
        return None;
    }
    let mi4 = nodes.iter().find(|n| n.mi == Some(4))?;
    if has_usable_usb_driver(mi4) {
        None
    } else {
        Some(mi4.instance_id.clone())
    }
}

/// If ADB-mode `MI_02` lacks WinUSB, return its instance ID.
pub fn adb_node_needing_driver(nodes: &[UsbNode]) -> Option<String> {
    if !is_adb_mode(nodes) {
        return None;
    }
    let mi2 = nodes.iter().find(|n| n.mi == Some(2))?;
    if mi2.problem == 0 && mi2.service.eq_ignore_ascii_case("WINUSB") {
        None
    } else {
        Some(mi2.instance_id.clone())
    }
}

/// Bind Microsoft's in-box `C:\Windows\INF\winusb.inf` driver to `instance_id`.
/// Requires Administrator privileges.
pub fn bind_winusb(instance_id: &str, is_adb: bool) -> Result<(), String> {
    let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    let winusb_inf = format!(r"{sys_root}\INF\winusb.inf");

    let h = unsafe { SetupDiCreateDeviceInfoList(std::ptr::null(), std::ptr::null_mut()) };
    if h == INVALID_HANDLE_VALUE as isize || h == 0 {
        return Err(format!("SetupDiCreateDeviceInfoList failed: {}", unsafe {
            GetLastError()
        }));
    }

    let res = (|| -> Result<(), String> {
        let mut dd: SP_DEVINFO_DATA = unsafe { std::mem::zeroed() };
        dd.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
        let inst_w = to_wide_null(instance_id);
        if unsafe {
            SetupDiOpenDeviceInfoW(h, inst_w.as_ptr(), std::ptr::null_mut(), 0, &mut dd)
        } == 0
        {
            return Err(format!(
                "SetupDiOpenDeviceInfoW({instance_id}) failed: {}",
                unsafe { GetLastError() }
            ));
        }

        // Move the node into the USBDevice class so winusb.inf class-driver enumeration succeeds.
        let usbdev_guid_w = to_wide_null(USBDEVICE_CLASS_GUID);
        let ok_cls = unsafe {
            SetupDiSetDeviceRegistryPropertyW(
                h,
                &mut dd,
                SPDRP_CLASSGUID,
                usbdev_guid_w.as_ptr() as *const u8,
                (usbdev_guid_w.len() * 2) as u32,
            )
        };
        if ok_cls == 0 {
            warn!(
                "SetupDiSetDeviceRegistryPropertyW(SPDRP_CLASSGUID) returned error {}",
                unsafe { GetLastError() }
            );
        }

        let mut dd2: SP_DEVINFO_DATA = unsafe { std::mem::zeroed() };
        dd2.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
        if unsafe { SetupDiEnumDeviceInfo(h, 0, &mut dd2) } != 0 {
            dd = dd2;
        }

        let mut ip: SP_DEVINSTALL_PARAMS_W = unsafe { std::mem::zeroed() };
        ip.cbSize = std::mem::size_of::<SP_DEVINSTALL_PARAMS_W>() as u32;
        if unsafe { SetupDiGetDeviceInstallParamsW(h, &dd, &mut ip) } == 0 {
            return Err(format!("SetupDiGetDeviceInstallParamsW failed: {}", unsafe {
                GetLastError()
            }));
        }

        ip.Flags |= DI_ENUMSINGLEINF;
        ip.FlagsEx |= DI_FLAGSEX_ALLOWEXCLUDEDDRVS;
        let inf_w = to_wide_null(&winusb_inf);
        let copy_len = inf_w.len().min(ip.DriverPath.len());
        ip.DriverPath[..copy_len].copy_from_slice(&inf_w[..copy_len]);

        if unsafe { SetupDiSetDeviceInstallParamsW(h, &dd, &ip) } == 0 {
            return Err(format!("SetupDiSetDeviceInstallParamsW failed: {}", unsafe {
                GetLastError()
            }));
        }

        if unsafe { SetupDiBuildDriverInfoList(h, &mut dd, SPDIT_CLASSDRIVER) } == 0 {
            return Err(format!("SetupDiBuildDriverInfoList failed: {}", unsafe {
                GetLastError()
            }));
        }

        let mut fallback_winusb: Option<SP_DRVINFO_DATA_V2_W> = None;
        let mut chosen_adb: Option<SP_DRVINFO_DATA_V2_W> = None;
        let mut seen = Vec::new();
        let mut i = 0u32;
        loop {
            let mut drv: SP_DRVINFO_DATA_V2_W = unsafe { std::mem::zeroed() };
            drv.cbSize = std::mem::size_of::<SP_DRVINFO_DATA_V2_W>() as u32;
            if unsafe { SetupDiEnumDriverInfoW(h, &dd, SPDIT_CLASSDRIVER, i, &mut drv) } == 0 {
                break;
            }
            i += 1;
            let desc = wide_to_string(&drv.Description);
            seen.push(desc.clone());
            if is_adb && desc.trim().eq_ignore_ascii_case("ADB Device") {
                chosen_adb = Some(drv);
                break;
            }
            if desc.trim().eq_ignore_ascii_case("WinUsb Device") {
                fallback_winusb = Some(drv);
                if !is_adb {
                    break;
                }
            }
        }

        let mut chosen = chosen_adb
            .or(fallback_winusb)
            .ok_or_else(|| format!("winusb.inf has no WinUsb Device entry (found: {})", seen.join(", ")))?;
        let chosen_desc = wide_to_string(&chosen.Description);

        if unsafe { SetupDiSetSelectedDriverW(h, &mut dd, &mut chosen) } == 0 {
            return Err(format!("SetupDiSetSelectedDriverW failed: {}", unsafe {
                GetLastError()
            }));
        }

        let mut reboot = 0i32;
        if unsafe {
            DiInstallDevice(
                std::ptr::null_mut(),
                h,
                &dd,
                &chosen,
                0,
                &mut reboot,
            )
        } == 0
        {
            let err = unsafe { GetLastError() };
            return Err(format!("DiInstallDevice failed: Windows error {err} (0x{err:08X})"));
        }
        info!("Installed Windows WinUSB driver ({chosen_desc}) on {instance_id}");

        // Register DeviceInterfaceGUIDs so libusb/WinUSB or adb.exe can open the device path.
        let target_guid = if is_adb { ADB_GUID } else { DUML_GUID };
        if !chosen_desc.trim().eq_ignore_ascii_case("ADB Device") {
            let hk = unsafe {
                SetupDiOpenDevRegKey(
                    h,
                    &dd,
                    DICS_FLAG_GLOBAL,
                    0,
                    DIREG_DEV,
                    KEY_SET_VALUE | KEY_QUERY_VALUE,
                )
            };
            if hk == INVALID_HANDLE_VALUE || hk.is_null() {
                return Err(format!("SetupDiOpenDevRegKey failed: {}", unsafe {
                    GetLastError()
                }));
            }
            let val_name = to_wide_null("DeviceInterfaceGUIDs");
            // REG_MULTI_SZ requires double NUL termination.
            let multi: Vec<u16> = std::ffi::OsStr::new(target_guid)
                .encode_wide()
                .chain([0u16, 0u16])
                .collect();
            let rc = unsafe {
                RegSetValueExW(
                    hk,
                    val_name.as_ptr(),
                    0,
                    REG_MULTI_SZ,
                    multi.as_ptr() as *const u8,
                    (multi.len() * 2) as u32,
                )
            };
            unsafe {
                RegCloseKey(hk);
            }
            if rc != 0 {
                return Err(format!("failed to register DeviceInterfaceGUIDs: error {rc}"));
            }
        }

        // Restart the device node so winusb.sys publishes the new interface immediately.
        let r1 = unsafe { CM_Disable_DevNode(dd.DevInst, 0) };
        std::thread::sleep(Duration::from_millis(450));
        let r2 = unsafe { CM_Enable_DevNode(dd.DevInst, 0) };
        if r1 != 0 || r2 != 0 {
            let mut cmd = Command::new("pnputil.exe");
            cmd.args(["/restart-device", instance_id]);
            crate::paths::hide_console(&mut cmd);
            let _ = cmd.output();
        }
        Ok(())
    })();

    unsafe {
        SetupDiDestroyDeviceInfoList(h);
    }
    res
}

/// Bind Windows' in-box WinUSB driver to `instance_id`, requesting a single UAC prompt if needed.
pub fn ensure_winusb_elevated(instance_id: &str, is_adb: bool) -> Result<(), String> {
    if unsafe { IsUserAnAdmin() } != 0 {
        return bind_winusb(instance_id, is_adb);
    }

    let exe = std::env::current_exe().map_err(|e| format!("cannot resolve exe path: {e}"))?;
    let exe_str = exe.to_string_lossy();
    let kind = if is_adb { "adb" } else { "duml" };
    let params_str = format!("--bind-usb \"{instance_id}\" --bind-kind {kind}");

    let verb = to_wide_null("runas");
    let file = to_wide_null(&exe_str);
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
            return Err(
                "Administrator permission (UAC) is required once to bind Windows' WinUSB driver to DJI Goggles 3"
                    .to_string(),
            );
        }
        if !sei.hProcess.is_null() {
            WaitForSingleObject(sei.hProcess, INFINITE);
            let mut exit_code = 1u32;
            GetExitCodeProcess(sei.hProcess, &mut exit_code);
            CloseHandle(sei.hProcess);
            if exit_code != 0 {
                return Err(format!(
                    "Failed to bind WinUSB driver to DJI Goggles 3 (helper exited with code {exit_code})"
                ));
            }
        }
    }
    Ok(())
}
