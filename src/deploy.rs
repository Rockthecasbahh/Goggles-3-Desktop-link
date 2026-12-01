//! Deploy the Eyepiece receiver to a rooted DJI Goggles 3, then forward the port.
//!
//! Assumes ADB root is already enabled (see `usb::Goggles::enable`). Ports
//! toolya's natartos install flow (`cli/src/natartos.rs`, `selinux.rs`, AGPL-3.0):
//! SELinux permissive via devmem, remount /vendor rw, push loader + mods + bridge,
//! enable mods, inject the loader into dji_glasses, start the bridge, adb forward.
//!
//! The goggles-side binaries are the unmodified natartos PR #5 build (aarch64
//! Android), embedded into this binary and pushed over adb. Never writes /system.

use std::path::Path;
use std::time::Duration;

use log::info;

use crate::adb::Adb;

pub const EP_PORT: u16 = 42420;
const PROXY_PORT: u16 = 42421;

const MODS: [&str; 3] = ["hook_overlay.so", "hook_menu.so", "mod_zuim_eyepiece.so"];
const BRIDGE_REMOTE: &str = "/vendor/natartos/apps/eyepiece/eyepiece_bridge";
const PROXY_REMOTE: &str = "/data/local/tmp/goggles_splash_proxy";
const RECONNECTING_H264_REMOTE: &str = "/data/local/tmp/reconnecting.h264";
const DISCONNECTED_H264_REMOTE: &str = "/data/local/tmp/disconnected.h264";
const SELINUX_ADDRS: [&str; 2] = ["0x17b6648", "0x17e6888"];

// Embedded goggles-side receiver (built from natartos PR #5 @ f51ba1d, AGPL-3.0).
const NATARTOS_LOADER: &[u8] = include_bytes!("../vendor/goggles-mods/dist/natartos_loader.so");
const HOOK_OVERLAY: &[u8] = include_bytes!("../vendor/goggles-mods/dist/hook_overlay.so");
const HOOK_MENU: &[u8] = include_bytes!("../vendor/goggles-mods/dist/hook_menu.so");
const MOD_ZUIM: &[u8] = include_bytes!("../vendor/goggles-mods/dist/mod_zuim_eyepiece.so");
const EYEPIECE_BRIDGE: &[u8] = include_bytes!("../vendor/goggles-mods/dist/eyepiece_bridge");
const INJECT_SH: &[u8] = include_bytes!("../vendor/goggles-mods/dist/inject.sh");
const SPLASH_PROXY_BIN: &[u8] = include_bytes!("../vendor/goggles-mods/dist/goggles_splash_proxy");
const RECONNECTING_H264: &[u8] = include_bytes!("../packaging/splash/reconnecting.h264");
const DISCONNECTED_H264: &[u8] = include_bytes!("../packaging/splash/disconnected.h264");

/// Write the embedded goggles-side receiver files into `dir`.
pub fn write_dist(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    for (name, data) in [
        ("natartos_loader.so", NATARTOS_LOADER),
        ("hook_overlay.so", HOOK_OVERLAY),
        ("hook_menu.so", HOOK_MENU),
        ("mod_zuim_eyepiece.so", MOD_ZUIM),
        ("eyepiece_bridge", EYEPIECE_BRIDGE),
        ("inject.sh", INJECT_SH),
    ] {
        std::fs::write(dir.join(name), data)?;
    }
    Ok(())
}

fn selinux_is_permissive(adb: &Adb) -> bool {
    let out = adb.shell("getenforce 2>/dev/null; cat /sys/fs/selinux/enforce 2>/dev/null");
    out.to_ascii_lowercase().contains("permissive") || out.trim().ends_with('0')
}

fn kernel_pointer(v: u64) -> bool {
    (v >> 48) == 0xFFFF && (v & 7) == 0 && v < 0xFFFF_FFFF_FFFF_F000
}

fn parse_iomem_kernel_data(s: &str) -> Option<(u64, u64)> {
    for line in s.lines() {
        if !line.contains("Kernel data") {
            continue;
        }
        let head = line.split(':').next()?.trim();
        let (a, b) = head.split_once('-')?;
        if let (Ok(x), Ok(y)) = (u64::from_str_radix(a.trim(), 16), u64::from_str_radix(b.trim(), 16)) {
            return Some((x, y));
        }
    }
    None
}

/// Locate the kernel's `selinux_state` physical address by its shape, when the
/// firmware is not in the known table. Read-only; ported from
/// `deploy_goggles3.py::find_selinux_state`.
fn find_selinux_state(adb: &Adb) -> Option<u64> {
    let iomem = adb.shell("cat /proc/iomem");
    let (start, end) = match parse_iomem_kernel_data(&iomem) {
        Some((s, e)) => (s & !0xFFF, (e + 0x1000) & !0xFFF),
        None => (0x0008_0000, 0x0200_0000),
    };
    if !(0 < end - start && end - start <= (64 << 20)) || start == 0 {
        return None;
    }
    let cmd = format!(
        "busybox dd if=/dev/mem bs=4096 skip={} count={} 2>/dev/null",
        start / 4096,
        (end - start) / 4096
    );
    let data = adb.exec_out(&cmd);
    if data.len() < (4 << 20) {
        return None;
    }

    let mut found = Vec::new();
    let mut off = 0usize;
    while off + 64 <= data.len() {
        let b = &data[off..off + 4];
        if b[0] != 0 || b[1] != 1 || (b[2] != 0 && b[2] != 1) || b[3] != 1 {
            off += 4;
            continue;
        }
        let mut matched = None;
        for ncap in 4..13 {
            let seg = &data[off + 4..off + 4 + ncap];
            if seg.iter().any(|&c| c != 0 && c != 1) {
                break;
            }
            let p = (off + 4 + ncap + 7) & !7;
            if p + 16 > data.len() {
                break;
            }
            let padding_zero = data[off + 4 + ncap..p].iter().all(|&c| c == 0);
            if !padding_zero {
                continue;
            }
            let avc = u64::from_le_bytes(data[p..p + 8].try_into().unwrap());
            let ss = u64::from_le_bytes(data[p + 8..p + 16].try_into().unwrap());
            if kernel_pointer(avc) && kernel_pointer(ss) && avc != ss {
                matched = Some(start + off as u64);
                break;
            }
        }
        if let Some(addr) = matched {
            found.push(addr);
        }
        off += 4;
    }
    if found.len() == 1 {
        Some(found[0])
    } else {
        None
    }
}

/// Clear `selinux_state.enforcing` through /dev/mem, then wait until the kernel
/// sees it. Ported from `deploy_goggles3.py::selinux_permissive`, made more
/// robust: a 32-bit word write (with retries for the intermittent devmem mmap
/// error), a large cache-eviction read, and a long poll.
pub fn selinux_permissive(adb: &Adb) -> bool {
    if selinux_is_permissive(adb) {
        return true;
    }
    let mut wrote = false;
    if std::env::var("SHRAMKO_SELINUX_SCAN").is_err() {
        for addr in SELINUX_ADDRS {
            let val = adb.shell(&format!("busybox devmem {addr} 32 2>/dev/null")).trim().to_string();
            if val == "0x01000100" || val == "0x01000000" {
                // Write the whole word with the enforcing byte cleared. Retry: the
                // devmem mmap fails intermittently ("mmap: Invalid argument").
                for _ in 0..6 {
                    let out = adb.shell(&format!("busybox devmem {addr} 32 0x01000000 2>&1"));
                    if !out.contains("mmap") {
                        wrote = true;
                        info!("      selinux_state at {addr}: wrote 0x01000000");
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
                break;
            }
        }
    }
    if !wrote {
        match find_selinux_state(adb) {
            Some(addr) => {
                info!("      SELinux state located by search at 0x{:X}", addr);
                adb.shell(&format!("busybox devmem 0x{:X} 32 0x01000000 2>/dev/null", addr));
            }
            None => {
                info!("      no known SELinux address fits this firmware and the search found no single match");
                return false;
            }
        }
    }
    // The write goes to physical memory while the kernel reads its own cached
    // copy; read real memory so the stale cache line is evicted.
    let t0 = std::time::Instant::now();
    let wait_s = 300.0;
    while t0.elapsed().as_secs_f64() < wait_s {
        if selinux_is_permissive(adb) {
            info!("      permissive after {:.1} s", t0.elapsed().as_secs_f64());
            return true;
        }
        adb.shell("busybox dd if=/dev/urandom of=/dev/null bs=1M count=64 2>/dev/null");
        std::thread::sleep(Duration::from_millis(500));
    }
    info!("      SELinux did not become permissive within {wait_s:.0} s");
    false
}

pub fn deploy(adb: &Adb) -> Result<(), String> {
    // Fast-path reconnect: if bridge + splash proxy are already running on the goggles,
    // just re-establish adb port forwarding without restarting dji_glasses.
    let tcp_pre = adb.shell("cat /proc/net/tcp");
    if tcp_pre.contains("0100007F:A5B4") && tcp_pre.contains("0100007F:A5B5") {
        adb.forward_to(EP_PORT, PROXY_PORT).map_err(|e| e.to_string())?;
        info!("Receiver & splash proxy already active on goggles — fast reconnected.");
        return Ok(());
    }

    info!("[1/6] SELinux permissive...");
    if !selinux_permissive(adb) {
        return Err(
            "this goggles firmware is not supported yet (its protection could not be switched to permissive)"
                .to_string(),
        );
    }
    info!("[2/6] remount /vendor rw + dirs...");
    adb.shell("mount -o remount,rw /vendor");
    adb.shell(
        "mkdir -p /vendor/natartos/mods /vendor/natartos/enabled \
         /vendor/natartos/apps/eyepiece /data/local/tmp; chmod 777 /data/local/tmp",
    );
    info!("[3/6] push loader + mods + bridge + inject...");
    let dist = std::env::temp_dir().join(format!("goggles-link-dist-{}", std::process::id()));
    write_dist(&dist).map_err(|e| format!("cannot write receiver files: {e}"))?;
    let push = |name: &str, remote: &str| -> Result<(), String> {
        adb.push(&dist.join(name), remote).map_err(|e| e.to_string())
    };
    push("natartos_loader.so", "/vendor/natartos/natartos_loader.so")?;
    for m in MODS {
        push(m, &format!("/vendor/natartos/mods/{m}"))?;
    }
    push("eyepiece_bridge", BRIDGE_REMOTE)?;
    push("inject.sh", "/vendor/natartos/inject.sh")?;
    let _ = std::fs::remove_dir_all(&dist);
    adb.shell(
        "chmod 644 /vendor/natartos/natartos_loader.so /vendor/natartos/mods/*.so; \
         chmod 755 /vendor/natartos/apps/eyepiece/eyepiece_bridge /vendor/natartos/inject.sh",
    );
    info!("[4/6] enable mods...");
    adb.shell(&format!(
        "for m in {}; do touch /vendor/natartos/enabled/$m; done; sync",
        MODS.join(" ")
    ));
    info!("[5/6] inject loader into dji_glasses...");
    adb.shell(
        "busybox pkill -9 goggles_splash_proxy 2>/dev/null; \
         busybox pkill -9 eyepiece_bridge 2>/dev/null; \
         rm -f /data/local/tmp/natartos_inject.log /data/local/tmp/fb_stop /data/local/tmp/fb_override; \
         setsid sh /vendor/natartos/inject.sh </dev/null >/dev/null 2>&1 &",
    );
    let mut up = false;
    for _ in 0..12 {
        std::thread::sleep(Duration::from_secs(1));
        let env = adb.shell(
            "P=$(pidof dji_glasses); tr \"\\0\" \"\\n\" < /proc/$P/environ 2>/dev/null | grep LD_PRELOAD",
        );
        if env.contains("natartos_loader.so") {
            info!("      dji_glasses up with loader");
            up = true;
            break;
        }
    }
    if !up {
        return Err("dji_glasses did not come up with the loader".to_string());
    }
    info!("[6/6] start bridge + splash proxy + forward...");
    // Push temporary on-goggles splash proxy + animated Reconnecting + Disconnected splash frames
    let tmp_dir = std::env::temp_dir().join(format!("goggles-splash-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp_dir);
    let proxy_local = tmp_dir.join("goggles_splash_proxy");
    let reconn_local = tmp_dir.join("reconnecting.h264");
    let disconn_local = tmp_dir.join("disconnected.h264");
    let proxy_staged = std::fs::write(&proxy_local, SPLASH_PROXY_BIN).is_ok()
        && std::fs::write(&reconn_local, RECONNECTING_H264).is_ok()
        && std::fs::write(&disconn_local, DISCONNECTED_H264).is_ok()
        && adb.push(&proxy_local, PROXY_REMOTE).is_ok()
        && adb.push(&reconn_local, RECONNECTING_H264_REMOTE).is_ok()
        && adb.push(&disconn_local, DISCONNECTED_H264_REMOTE).is_ok();
    let _ = std::fs::remove_dir_all(&tmp_dir);

    adb.shell(&format!(
        "rm -f /data/local/tmp/eyepiece.lock /data/local/tmp/eyepiece.log; \
         setsid sh -c \"exec {} -l /data/local/tmp/eyepiece.log\" </dev/null >/dev/null 2>&1 &",
        BRIDGE_REMOTE
    ));
    std::thread::sleep(Duration::from_secs(3));
    let tcp = adb.shell("cat /proc/net/tcp");
    if !tcp.contains("0100007F:A5B4") {
        return Err(format!(
            "bridge not listening on {EP_PORT}; see adb shell cat /data/local/tmp/eyepiece.log"
        ));
    }

    if proxy_staged {
        adb.shell(&format!(
            "chmod 755 {PROXY_REMOTE}; chmod 644 {RECONNECTING_H264_REMOTE} {DISCONNECTED_H264_REMOTE}; \
             setsid sh -c \"exec {PROXY_REMOTE}\" </dev/null >/dev/null 2>&1 &"
        ));
        std::thread::sleep(Duration::from_millis(500));
        let tcp2 = adb.shell("cat /proc/net/tcp");
        if tcp2.contains("0100007F:A5B5") {
            adb.forward_to(EP_PORT, PROXY_PORT).map_err(|e| e.to_string())?;
            info!("      bridge (42420) + splash proxy (42421) listening, port forwarded");
            return Ok(());
        }
        info!("      splash proxy did not bind on {PROXY_PORT}; falling back to direct bridge");
    }

    adb.forward(EP_PORT).map_err(|e| e.to_string())?;
    info!("      bridge listening on {EP_PORT}, port forwarded");
    Ok(())
}
