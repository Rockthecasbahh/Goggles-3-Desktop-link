//! USB transport for the DJI Goggles 3 DUML link, over libusb-1.0.
//!
//! The one thing this module has to do on a stock (not yet enabled) pair of
//! goggles is send a short DUML command over the bulk interface MI_04
//! (endpoints 0x04 OUT / 0x85 IN) to turn on service (ADB) mode — a temporary
//! root that clears on reboot. Ported from `orchestrator/goggles_usb.py`
//! `_open_libusb1` (Linux/macOS path), which adapts goggles-bridge
//! `usb_transport.py` (GPL-3.0) and toolya (AGPL-3.0).

use std::time::{Duration, Instant};

use log::{debug, info};
use rusb::{Context, Device, DeviceHandle, TransferType, UsbContext};

use crate::duml;

const DRAIN_MS: Duration = Duration::from_millis(200);
const HS_MS: Duration = Duration::from_millis(300);
const SCAN_MS: Duration = Duration::from_millis(150);
const WRITE_MS: Duration = Duration::from_millis(500);
const ENABLE_WAIT_MS: u64 = 5000;

#[derive(Debug, thiserror::Error)]
pub enum GogglesError {
    #[error("goggles not found (VID 0x2CA3 PID 0x0020) - plugged in?")]
    NotConnected,
    #[error("USB error: {0}")]
    Usb(#[from] rusb::Error),
    #[error("the goggles did not answer on USB")]
    NoAnswer,
    #[error("device went away mid-transfer (what a successful enable looks like)")]
    Gone,
    #[cfg(target_os = "windows")]
    #[error(
        "WinUSB driver access denied or not installed for DJI Goggles 3 (VID_2CA3&PID_0020) — \
         run the Goggles Link installer or install the bundled WinUSB driver"
    )]
    Access,
    #[cfg(not(target_os = "windows"))]
    #[error(
        "no write access to the goggles USB device - install the udev rule \
         (udev/99-dji-goggles.rules) or run as root"
    )]
    Access,
}

#[derive(Debug, Clone)]
pub struct Link {
    pub dev: Device<Context>,
    pub iface: u8,
    pub ep_out: u8,
    pub ep_in: u8,
}

#[derive(Debug, Default, Clone)]
pub struct Detected {
    pub device_id: Option<String>,
    pub firmware: Option<String>,
    pub handshake_ok: bool,
}

impl Detected {
    pub fn model(&self) -> Option<&'static str> {
        self.device_id.as_deref().and_then(duml::model_name)
    }
}

pub struct Goggles {
    pub links: Vec<Link>,
    pub adb_mode: bool,
    pub iface_summary: Vec<String>,
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn read_link(handle: &DeviceHandle<Context>, ep: u8, timeout: Duration) -> Result<Vec<u8>, GogglesError> {
    let mut buf = vec![0u8; 65536];
    match handle.read_bulk(ep, &mut buf, timeout) {
        Ok(n) => {
            buf.truncate(n);
            Ok(buf)
        }
        Err(rusb::Error::Timeout) => Ok(Vec::new()),
        Err(_) => Err(GogglesError::Gone),
    }
}

fn write_link(handle: &DeviceHandle<Context>, ep: u8, data: &[u8], timeout: Duration) -> Result<(), GogglesError> {
    handle.write_bulk(ep, data, timeout).map(|_| ()).map_err(|_| GogglesError::Gone)
}

fn drain(handle: &DeviceHandle<Context>, ep_in: u8) -> Result<(), GogglesError> {
    for _ in 0..15 {
        if read_link(handle, ep_in, DRAIN_MS)?.is_empty() {
            break;
        }
    }
    Ok(())
}

/// Send the handshake plan and return whatever the goggles sent back.
fn handshake_on(
    handle: &DeviceHandle<Context>,
    link: &Link,
    plan: &duml::EnablePlan,
) -> Result<Vec<u8>, GogglesError> {
    let mut blob = Vec::new();
    for (i, pkt) in plan.handshake.iter().enumerate() {
        if write_link(handle, link.ep_out, pkt, WRITE_MS).is_err() {
            break;
        }
        std::thread::sleep(if i < 4 { Duration::from_millis(50) } else { Duration::from_millis(60) });
        let data = read_link(handle, link.ep_in, HS_MS)?;
        if !data.is_empty() {
            blob.extend_from_slice(&data);
            if contains_subslice(&blob, duml::EXPECT) {
                return Ok(blob);
            }
        }
    }
    for _ in 0..20 {
        let data = read_link(handle, link.ep_in, HS_MS)?;
        if !data.is_empty() {
            blob.extend_from_slice(&data);
            if contains_subslice(&blob, duml::EXPECT) {
                return Ok(blob);
            }
        }
    }
    Ok(blob)
}

fn send_and_wait(
    handle: &DeviceHandle<Context>,
    link: &Link,
    pkt: &[u8],
    wait_ms: u64,
) -> Result<bool, GogglesError> {
    if write_link(handle, link.ep_out, pkt, WRITE_MS).is_err() {
        info!("service mode enabled by cmd_id 0x{:02x}", pkt[10]);
        return Ok(true);
    }
    let deadline = Instant::now() + Duration::from_millis(wait_ms);
    while Instant::now() < deadline {
        match read_link(handle, link.ep_in, SCAN_MS) {
            Ok(_) => {}
            Err(GogglesError::Gone) => {
                info!("service mode enabled by cmd_id 0x{:02x}", pkt[10]);
                return Ok(true);
            }
            Err(e) => return Err(e),
        }
    }
    Ok(false)
}

fn run_enable(
    handle: &DeviceHandle<Context>,
    link: &Link,
    plan: &duml::EnablePlan,
) -> Result<bool, GogglesError> {
    std::thread::sleep(Duration::from_millis(200));
    if drain(handle, link.ep_in).is_err() {
        return Ok(true);
    }
    info!("enabling service mode (cmd_id 0x64)...");
    if send_and_wait(handle, link, &plan.enable, ENABLE_WAIT_MS)? {
        return Ok(true);
    }
    debug!("cmd_id 0x64 did not switch - scanning 0x60-0x6F...");
    for pkt in &plan.candidates {
        let cid = pkt[10];
        if write_link(handle, link.ep_out, pkt, WRITE_MS).is_err() {
            info!("service mode enabled by cmd_id 0x{:02x}", cid);
            return Ok(true);
        }
        for _ in 0..8 {
            let r = match read_link(handle, link.ep_in, SCAN_MS) {
                Ok(r) => r,
                Err(GogglesError::Gone) => {
                    info!("service mode enabled by cmd_id 0x{:02x}", cid);
                    return Ok(true);
                }
                Err(e) => return Err(e),
            };
            if r.len() >= 11 && r[8] == 0xC0 && r[10] == cid {
                break;
            }
            if r.is_empty() {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(false)
}

impl Goggles {
    /// Enumerate the goggles over libusb and find every usable DUML link.
    pub fn open() -> Result<Goggles, GogglesError> {
        let ctx = Context::new()?;
        let devices = ctx.devices()?;
        let plan = duml::enable_plan();
        let wanted: Vec<(u8, u8)> = plan.ports.iter().map(|p| (p.ep_out, p.ep_in | 0x80)).collect();
        let mut links = Vec::new();
        let mut adb_mode = false;
        let mut found = false;
        let mut iface_summary = Vec::new();

        for dev in devices.iter() {
            let desc = match dev.device_descriptor() {
                Ok(d) => d,
                Err(_) => continue,
            };
            if desc.vendor_id() != duml::VID || desc.product_id() != duml::PID {
                continue;
            }
            found = true;
            let cfg = match dev.active_config_descriptor() {
                Ok(c) => c,
                Err(_) => continue,
            };
            for iface in cfg.interfaces() {
                for idesc in iface.descriptors() {
                    let (cls, sub, proto) =
                        (idesc.class_code(), idesc.sub_class_code(), idesc.protocol_code());
                    let mut eps = Vec::new();
                    for e in idesc.endpoint_descriptors() {
                        if e.transfer_type() == TransferType::Bulk {
                            eps.push(e.address());
                        }
                    }
                    iface_summary.push(format!(
                        "{} {:02x}/{:02x}/{:02x}",
                        idesc.interface_number(),
                        cls,
                        sub,
                        proto
                    ));
                    if (cls, sub, proto) == (0xFF, 0x42, 0x01) {
                        adb_mode = true;
                    }
                    for &(out, inp) in &wanted {
                        if eps.contains(&out) && eps.contains(&inp) {
                            links.push(Link {
                                dev: dev.clone(),
                                iface: idesc.interface_number(),
                                ep_out: out,
                                ep_in: inp,
                            });
                        }
                    }
                }
            }
        }

        if !found {
            return Err(GogglesError::NotConnected);
        }
        // Prefer the DUML control interface (MI_04); the other wanted link (CDC-data
        // MI_01) is only a fallback for other firmware and detaching its RNDIS driver
        // is an unnecessary side effect.
        links.sort_by_key(|l| l.iface != duml::DUML_MI);
        Ok(Goggles { links, adb_mode, iface_summary })
    }

    /// Read-only handshake: return model + firmware (does NOT change state).
    pub fn detect(&self) -> Result<Detected, GogglesError> {
        let plan = duml::enable_plan();
        let mut last = Detected::default();
        if self.adb_mode {
            return Ok(last); // already in service mode; stock handshake not possible
        }
        let mut access = false;
        let mut any_claimed = false;
        for link in &self.links {
            let handle = match link.dev.open() {
                Ok(h) => h,
                Err(e) => {
                    debug!("usb open iface {} failed: {e}", link.iface);
                    if matches!(e, rusb::Error::Access | rusb::Error::NotSupported) {
                        access = true;
                    }
                    continue;
                }
            };
            let _ = handle.set_auto_detach_kernel_driver(true);
            if let Err(e) = handle.claim_interface(link.iface) {
                debug!("usb claim iface {} failed: {e}", link.iface);
                if matches!(e, rusb::Error::Access | rusb::Error::NotSupported) {
                    access = true;
                }
                continue;
            }
            any_claimed = true;
            let r = (|| -> Result<Option<Detected>, GogglesError> {
                drain(&handle, link.ep_in)?;
                let blob = handshake_on(&handle, link, &plan)?;
                let (device_id, firmware) = duml::parse_version(&blob);
                Ok(Some(Detected {
                    device_id,
                    firmware,
                    handshake_ok: contains_subslice(&blob, duml::EXPECT),
                }))
            })();
            let _ = handle.release_interface(link.iface);
            match r {
                Ok(Some(d)) => {
                    if d.handshake_ok {
                        return Ok(d);
                    }
                    if d.device_id.is_some() || d.firmware.is_some() {
                        last = d;
                    }
                }
                _ => continue,
            }
        }
        if !any_claimed && (access || !self.links.is_empty()) {
            return Err(GogglesError::Access);
        }
        Ok(last)
    }

    /// Run the ADB-enable plan on the live DUML link. Returns true on success.
    pub fn enable(&self) -> Result<bool, GogglesError> {
        let plan = duml::enable_plan();
        if self.adb_mode {
            return Ok(true); // already enabled
        }
        let mut access = false;
        let mut any_claimed = false;
        for link in &self.links {
            let handle = match link.dev.open() {
                Ok(h) => h,
                Err(e) => {
                    debug!("usb open iface {} failed: {e}", link.iface);
                    if matches!(e, rusb::Error::Access | rusb::Error::NotSupported) {
                        access = true;
                    }
                    continue;
                }
            };
            let _ = handle.set_auto_detach_kernel_driver(true);
            if let Err(e) = handle.claim_interface(link.iface) {
                debug!("usb claim iface {} failed: {e}", link.iface);
                if matches!(e, rusb::Error::Access | rusb::Error::NotSupported) {
                    access = true;
                }
                continue;
            }
            any_claimed = true;
            let outcome = self.enable_on(&handle, link, &plan);
            let _ = handle.release_interface(link.iface);
            if outcome.unwrap_or(false) {
                return Ok(true);
            }
        }
        if !any_claimed && (access || !self.links.is_empty()) {
            return Err(GogglesError::Access);
        }
        Err(GogglesError::NoAnswer)
    }

    fn enable_on(
        &self,
        handle: &DeviceHandle<Context>,
        link: &Link,
        plan: &duml::EnablePlan,
    ) -> Result<bool, GogglesError> {
        if drain(handle, link.ep_in).is_err() {
            return Ok(false);
        }
        let blob = match handshake_on(handle, link, plan) {
            Ok(b) => b,
            Err(GogglesError::Gone) => return Ok(false),
            Err(e) => return Err(e),
        };
        if !contains_subslice(&blob, duml::EXPECT) {
            info!("iface {}: no answer to the handshake", link.iface);
            return Ok(false);
        }
        let (dev, fw) = duml::parse_version(&blob);
        info!("handshake ok (iface {}) device {:?} fw {:?}", link.iface, dev, fw);
        run_enable(handle, link, plan)
    }
}
