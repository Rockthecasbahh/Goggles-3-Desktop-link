//! Wayland desktop & virtual-monitor capture via:
//! 1. `org.freedesktop.portal.ScreenCast` (KDE Plasma, GNOME 44+, Hyprland, Sway)
//!    with persistent `restore_token` saved in `~/.local/share/goggles-link/` so
//!    subsequent launches skip the share picker dialog automatically.
//! 2. `org.gnome.Mutter.ScreenCast` (`RecordVirtual`) directly over D-Bus for
//!    GNOME 40–43 (e.g. Ubuntu 22.04 LTS) where the portal picker does not offer
//!    a virtual monitor — zero picker dialog, zero external packages.

#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use log::{info, warn};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedFd as ZOwnedFd, OwnedObjectPath, OwnedValue, Value};

const PORTAL_BUS: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const SCREENCAST_IFACE: &str = "org.freedesktop.portal.ScreenCast";
const REQUEST_IFACE: &str = "org.freedesktop.portal.Request";

const MUTTER_BUS: &str = "org.gnome.Mutter.ScreenCast";
const MUTTER_PATH: &str = "/org/gnome/Mutter/ScreenCast";
const MUTTER_IFACE: &str = "org.gnome.Mutter.ScreenCast";
const MUTTER_SESSION_IFACE: &str = "org.gnome.Mutter.ScreenCast.Session";
const MUTTER_STREAM_IFACE: &str = "org.gnome.Mutter.ScreenCast.Stream";

static TOKEN_SEQ: AtomicU32 = AtomicU32::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortalSource {
    /// Mirror an existing physical or compositor-created monitor (`types = 1`).
    Monitor,
    /// Create a real virtual extended monitor in the compositor (`types = 4`).
    Virtual,
}

/// True when running under a Wayland compositor.
pub fn is_wayland() -> bool {
    std::env::var("WAYLAND_DISPLAY").map(|v| !v.is_empty()).unwrap_or(false)
        || std::env::var("XDG_SESSION_TYPE")
            .map(|v| v.eq_ignore_ascii_case("wayland"))
            .unwrap_or(false)
}

/// True if the active `xdg-desktop-portal` ScreenCast implementation supports
/// creating real virtual monitors (`AvailableSourceTypes & 4 != 0`).
pub fn supports_virtual() -> bool {
    if !is_wayland() {
        return false;
    }
    let Ok(conn) = Connection::session() else {
        return false;
    };
    let Ok(proxy) = Proxy::new(&conn, PORTAL_BUS, PORTAL_PATH, SCREENCAST_IFACE) else {
        return false;
    };
    let types: u32 = proxy.get_property("AvailableSourceTypes").unwrap_or(0);
    (types & 4) != 0
}

/// True if GNOME's `org.gnome.Mutter.ScreenCast` D-Bus service is running
/// (available on GNOME Wayland 40+ including Ubuntu 22.04 LTS).
pub fn is_mutter_available() -> bool {
    if !is_wayland() {
        return false;
    }
    let desk = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    if !desk.to_ascii_uppercase().contains("GNOME") {
        return false;
    }
    let Ok(conn) = Connection::session() else {
        return false;
    };
    let Ok(dbus) = zbus::blocking::fdo::DBusProxy::new(&conn) else {
        return false;
    };
    let Ok(name) = zbus::names::BusName::try_from(MUTTER_BUS) else {
        return false;
    };
    dbus.name_has_owner(name).unwrap_or(false)
}

/// Active ScreenCast session (portal or direct Mutter). Dropping this closes
/// the D-Bus connection and tears down the virtual monitor / stream cleanly.
pub struct PortalSession {
    _conn: Connection,
    pub node_id: u32,
    pub pw_fd: Option<OwnedFd>,
}

fn token_file(source: PortalSource) -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(|p| PathBuf::from(p).join("goggles-link"))
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share/goggles-link"))
        })?;
    let name = match source {
        PortalSource::Monitor => "portal_token_monitor",
        PortalSource::Virtual => "portal_token_virtual",
    };
    Some(base.join(name))
}

fn load_restore_token(source: PortalSource) -> Option<String> {
    let path = token_file(source)?;
    let s = std::fs::read_to_string(path).ok()?;
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn save_restore_token(source: PortalSource, tok: &str) {
    if let Some(path) = token_file(source) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, tok);
    }
}

fn clear_restore_token(source: PortalSource) {
    if let Some(path) = token_file(source) {
        let _ = std::fs::remove_file(path);
    }
}

fn token(tag: &str) -> String {
    let seq = TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("goggles_link_{tag}_{}_{seq}", std::process::id())
}

fn subscribe_response(
    conn: &Connection,
    req_path: &str,
) -> Result<zbus::blocking::proxy::SignalIterator<'static>, String> {
    let req_proxy = Proxy::new(conn, PORTAL_BUS, req_path.to_string(), REQUEST_IFACE)
        .map_err(|e| format!("portal request proxy: {e}"))?;
    req_proxy
        .receive_signal("Response")
        .map_err(|e| format!("portal subscribe Response: {e}"))
}

fn wait_response(
    signals: &mut zbus::blocking::proxy::SignalIterator<'_>,
    method: &str,
) -> Result<HashMap<String, OwnedValue>, String> {
    let msg = signals
        .next()
        .ok_or_else(|| format!("portal {method}: no Response signal"))?;
    let (code, results): (u32, HashMap<String, OwnedValue>) = msg
        .body()
        .deserialize()
        .map_err(|e| format!("portal {method} decode: {e}"))?;
    if code != 0 {
        return Err(format!("portal {method} cancelled or denied (code {code})"));
    }
    Ok(results)
}

/// Negotiate a Wayland ScreenCast stream via `xdg-desktop-portal`.
/// Uses a persisted `restore_token` when available to avoid showing the picker
/// dialog on every launch; automatically clears stale tokens and retries once.
pub fn open_screencast(source: PortalSource) -> Result<PortalSession, String> {
    let saved = load_restore_token(source);
    match open_screencast_once(source, saved.as_deref()) {
        Ok(sess) => Ok(sess),
        Err(e) if saved.is_some() && !e.contains("cancelled") => {
            warn!("Saved portal restore_token failed ({e}); clearing and retrying once...");
            clear_restore_token(source);
            open_screencast_once(source, None)
        }
        Err(e) => Err(e),
    }
}

fn open_screencast_once(
    source: PortalSource,
    restore_token: Option<&str>,
) -> Result<PortalSession, String> {
    let conn = Connection::session().map_err(|e| format!("D-Bus session: {e}"))?;
    let unique = conn
        .unique_name()
        .ok_or_else(|| "D-Bus connection has no unique name".to_string())?
        .as_str()
        .trim_start_matches(':')
        .replace('.', "_");

    let proxy = Proxy::new(&conn, PORTAL_BUS, PORTAL_PATH, SCREENCAST_IFACE)
        .map_err(|e| format!("portal ScreenCast proxy: {e}"))?;

    // 1. CreateSession
    let t1 = token("create");
    let st = token("session");
    let req1 = format!("/org/freedesktop/portal/desktop/request/{unique}/{t1}");
    let mut sig1 = subscribe_response(&conn, &req1)?;
    let mut opts1: HashMap<&str, Value<'_>> = HashMap::new();
    opts1.insert("handle_token", Value::from(t1.as_str()));
    opts1.insert("session_handle_token", Value::from(st.as_str()));
    let _: OwnedObjectPath = proxy
        .call("CreateSession", &(opts1,))
        .map_err(|e| format!("portal CreateSession: {e}"))?;
    let res1 = wait_response(&mut sig1, "CreateSession")?;
    let session_handle: String = res1
        .get("session_handle")
        .and_then(|v| <&str>::try_from(v).ok().map(str::to_string))
        .ok_or_else(|| "portal CreateSession returned no session_handle".to_string())?;
    let session_path = OwnedObjectPath::try_from(session_handle)
        .map_err(|e| format!("invalid session_handle: {e}"))?;

    // 2. SelectSources (1 = MONITOR, 4 = VIRTUAL; cursor embedded = 2; persist = 2)
    let t2 = token("select");
    let req2 = format!("/org/freedesktop/portal/desktop/request/{unique}/{t2}");
    let mut sig2 = subscribe_response(&conn, &req2)?;
    let source_mask: u32 = match source {
        PortalSource::Monitor => 1,
        PortalSource::Virtual => 4,
    };
    let mut opts2: HashMap<&str, Value<'_>> = HashMap::new();
    opts2.insert("handle_token", Value::from(t2.as_str()));
    opts2.insert("types", Value::from(source_mask));
    opts2.insert("multiple", Value::from(false));
    opts2.insert("cursor_mode", Value::from(2u32)); // 2 = embedded
    opts2.insert("persist_mode", Value::from(2u32)); // 2 = persistent
    if let Some(rt) = restore_token {
        opts2.insert("restore_token", Value::from(rt));
    }
    let _: OwnedObjectPath = proxy
        .call("SelectSources", &(&session_path, opts2))
        .map_err(|e| format!("portal SelectSources: {e}"))?;
    let _ = wait_response(&mut sig2, "SelectSources")?;

    // 3. Start
    let t3 = token("start");
    let req3 = format!("/org/freedesktop/portal/desktop/request/{unique}/{t3}");
    let mut sig3 = subscribe_response(&conn, &req3)?;
    let mut opts3: HashMap<&str, Value<'_>> = HashMap::new();
    opts3.insert("handle_token", Value::from(t3.as_str()));
    let _: OwnedObjectPath = proxy
        .call("Start", &(&session_path, "", opts3))
        .map_err(|e| format!("portal Start: {e}"))?;
    let res3 = wait_response(&mut sig3, "Start")?;

    // Save restore_token if the portal issued one so future connects skip the picker
    if let Some(rt) = res3
        .get("restore_token")
        .and_then(|v| <&str>::try_from(v).ok())
    {
        if !rt.is_empty() {
            save_restore_token(source, rt);
        }
    }

    // Parse streams: a(ua{sv}) -> first element's u32 is the PipeWire node_id
    let streams_val = res3
        .get("streams")
        .ok_or_else(|| "portal Start returned no streams".to_string())?;
    let streams: Vec<(u32, HashMap<String, OwnedValue>)> = streams_val
        .try_clone()
        .map_err(|e| format!("clone streams: {e}"))?
        .try_into()
        .map_err(|e| format!("decode streams: {e}"))?;
    let node_id = streams
        .first()
        .map(|(id, _)| *id)
        .ok_or_else(|| "portal Start returned empty stream list".to_string())?;

    // 4. OpenPipeWireRemote -> permission-scoped PipeWire socket fd
    let empty_opts: HashMap<&str, Value<'_>> = HashMap::new();
    let zfd: ZOwnedFd = proxy
        .call("OpenPipeWireRemote", &(&session_path, empty_opts))
        .map_err(|e| format!("portal OpenPipeWireRemote: {e}"))?;
    let pw_fd: OwnedFd = zfd.into();

    info!(
        "Wayland ScreenCast portal ready ({:?}, PipeWire node {node_id}, restore_token={})",
        source,
        restore_token.is_some()
    );
    Ok(PortalSession {
        _conn: conn,
        node_id,
        pw_fd: Some(pw_fd),
    })
}

/// Create a real 1920×1080 virtual monitor directly via GNOME Mutter's
/// `org.gnome.Mutter.ScreenCast` (`RecordVirtual`) D-Bus API — works on GNOME
/// Wayland 40+ (including Ubuntu 22.04 LTS) with zero picker dialog and zero
/// external packages.
pub fn open_mutter_virtual() -> Result<PortalSession, String> {
    let conn = Connection::session().map_err(|e| format!("D-Bus session: {e}"))?;
    let sc = Proxy::new(&conn, MUTTER_BUS, MUTTER_PATH, MUTTER_IFACE)
        .map_err(|e| format!("Mutter ScreenCast proxy: {e}"))?;

    let empty: HashMap<&str, Value<'_>> = HashMap::new();
    let session_path: OwnedObjectPath = sc
        .call("CreateSession", &(empty,))
        .map_err(|e| format!("Mutter CreateSession: {e}"))?;

    let session = Proxy::new(&conn, MUTTER_BUS, session_path.as_str(), MUTTER_SESSION_IFACE)
        .map_err(|e| format!("Mutter Session proxy: {e}"))?;

    // cursor-mode: 1 = embedded; is-platform = false
    let mut rec_opts: HashMap<&str, Value<'_>> = HashMap::new();
    rec_opts.insert("cursor-mode", Value::from(1u32));
    let stream_path: OwnedObjectPath = session
        .call("RecordVirtual", &(rec_opts,))
        .map_err(|e| format!("Mutter RecordVirtual: {e}"))?;

    let stream = Proxy::new(&conn, MUTTER_BUS, stream_path.as_str(), MUTTER_STREAM_IFACE)
        .map_err(|e| format!("Mutter Stream proxy: {e}"))?;
    let mut added = stream
        .receive_signal("PipeWireStreamAdded")
        .map_err(|e| format!("Mutter subscribe PipeWireStreamAdded: {e}"))?;

    let _: () = session
        .call("Start", &())
        .map_err(|e| format!("Mutter Session.Start: {e}"))?;

    let msg = added
        .next()
        .ok_or_else(|| "Mutter did not emit PipeWireStreamAdded".to_string())?;
    let node_id: u32 = msg
        .body()
        .deserialize()
        .map_err(|e| format!("Mutter PipeWireStreamAdded decode: {e}"))?;

    info!("GNOME Mutter virtual monitor ready (PipeWire node {node_id})");
    Ok(PortalSession {
        _conn: conn,
        node_id,
        pw_fd: None,
    })
}
