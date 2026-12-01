//! DJI DUML protocol for the Goggles 3 (pure, no I/O).
//!
//! Ported from `orchestrator/duml.py` of shramko-goggles-link, which is itself
//! ported from grom-labs/toolya `core/src/lib.rs` + `contract.rs` (AGPL-3.0).
//!
//! Frame: `0x55 | len | ver/flags | crc8(hdr) | HOST dst seq ack cmd_set cmd_id payload | crc16(LE)`.
//! Device: VID 0x2CA3 / PID 0x0020, bulk EP_OUT 0x04 / EP_IN 0x85.
//! WMS target 0x1B, cmd_set 0x07; ADB-enable cmd_id 0x64 (scan 0x60-0x6F fallback).
//!
//! The CRC8 (reflected poly 0x8C, init 0x77) and CRC16 (reflected poly 0x8408,
//! init 0x3692) tables are derived from these polynomials and checked against the
//! known enable packet `550e04662a1b112740076401349d` in the unit tests.

pub const HOST: u8 = 0x2A;
pub const WMS: u8 = 0x1B;
pub const CMDSET_WMS: u8 = 0x07;
pub const VID: u16 = 0x2CA3;
pub const PID: u16 = 0x0020;
/// Interface number of the DUML control (MI_04) on stock goggles.
pub const DUML_MI: u8 = 4;

/// The handshake is considered complete once this marker appears in the reply.
pub const EXPECT: &[u8] = b"</dji>";

pub fn crc8(data: &[u8]) -> u8 {
    const T: [u8; 256] = {
        // build at compile time so crc8 needs no runtime table
        let mut t = [0u8; 256];
        let mut i = 0usize;
        while i < 256 {
            let mut c = i as u8;
            let mut _j = 0;
            while _j < 8 {
                c = if c & 1 != 0 { (c >> 1) ^ 0x8C } else { c >> 1 };
                _j += 1;
            }
            t[i] = c;
            i += 1;
        }
        t
    };
    let mut c: u8 = 0x77;
    for &b in data {
        c = T[(c ^ b) as usize];
    }
    c
}

pub fn crc16(data: &[u8]) -> u16 {
    const T: [u16; 256] = {
        let mut t = [0u16; 256];
        let mut i = 0usize;
        while i < 256 {
            let mut c = i as u16;
            let mut _j = 0;
            while _j < 8 {
                c = if c & 1 != 0 { (c >> 1) ^ 0x8408 } else { c >> 1 };
                _j += 1;
            }
            t[i] = c;
            i += 1;
        }
        t
    };
    let mut c: u16 = 0x3692;
    for &b in data {
        c = T[((c ^ b as u16) & 0xFF) as usize] ^ (c >> 8);
    }
    c
}

/// Wrap a DUML body into a full frame (header + body + trailing CRC16).
pub fn frame(body: &[u8]) -> Vec<u8> {
    let n = body.len() + 6;
    let mut hdr = vec![0x55, (n & 0xFF) as u8, (((n >> 8) & 3) | 4) as u8];
    hdr.push(crc8(&hdr));
    let mut f = hdr;
    f.extend_from_slice(body);
    let crc = crc16(&f);
    f.push((crc & 0xFF) as u8);
    f.push((crc >> 8) as u8);
    f
}

/// Build a DUML packet: `HOST dst seq_lo seq_hi ack cmd_set cmd_id payload`.
pub fn make_pkt(dst: u8, cmd_set: u8, cmd_id: u8, payload: &[u8], ack: u8, seq: u16) -> Vec<u8> {
    let mut body = vec![HOST, dst, (seq & 0xFF) as u8, (seq >> 8) as u8, ack, cmd_set, cmd_id];
    body.extend_from_slice(payload);
    frame(&body)
}

/// The primary ADB-enable packet (WMS, cmd_id 0x64).
pub fn adb_enable_pkt(seq: u16) -> Vec<u8> {
    make_pkt(WMS, CMDSET_WMS, 0x64, &[0x01], 0x40, seq)
}

#[derive(Debug, Clone, Copy)]
pub struct DumlPort {
    #[allow(dead_code)] // informational; the live link uses the interface it was found on
    pub iface: u8,
    pub ep_out: u8,
    /// Low nibble; OR 0x80 for the IN address.
    pub ep_in: u8,
}

#[derive(Debug, Clone)]
pub struct EnablePlan {
    pub handshake: Vec<Vec<u8>>,
    pub enable: Vec<u8>,
    pub candidates: Vec<Vec<u8>>,
    pub ports: Vec<DumlPort>,
}

pub fn enable_plan() -> EnablePlan {
    let init: [&[u8]; 4] = [
        &[0x2A, 0x1F, 0x10, 0x27, 0x40, 0x00, 0x01],
        &[0x2A, 0x5C, 0x11, 0x27, 0x40, 0x00, 0x51, 0x04],
        &[0x2A, 0x9C, 0x12, 0x27, 0x42, 0x00, 0x32, 0x00],
        &[0x2A, 0x9C, 0x13, 0x27, 0x42, 0x00, 0x32, 0x31, 0x31, 0x00, 0x00, 0x00],
    ];
    let mut handshake: Vec<Vec<u8>> = init.iter().map(|b| frame(b)).collect();
    for i in 0..24u16 {
        let body: [u8; 16] = [
            0x2A, 0xBC, 0x14 + i as u8, 0x27, 0x40, 0x00, 0x4F, 0x01, 0x00, (i & 0xFF) as u8, 0x00,
            0x00, 0xE8, 0x03, 0x00, 0x00,
        ];
        handshake.push(frame(&body));
    }
    let cand_ids: [u8; 16] = [
        0x64, 0x65, 0x66, 0x63, 0x67, 0x60, 0x61, 0x62, 0x68, 0x69, 0x6A, 0x6B, 0x6C, 0x6D, 0x6E,
        0x6F,
    ];
    let candidates: Vec<Vec<u8>> = cand_ids
        .iter()
        .enumerate()
        .map(|(i, &cid)| make_pkt(WMS, CMDSET_WMS, cid, &[0x01], 0x40, 0x2711 + i as u16))
        .collect();
    EnablePlan {
        handshake,
        enable: adb_enable_pkt(0x2711),
        candidates,
        ports: vec![
            DumlPort { iface: 4, ep_out: 0x04, ep_in: 0x05 },
            DumlPort { iface: 1, ep_out: 0x01, ep_in: 0x01 },
        ],
    }
}

/// Concatenate DUML frame payloads, dropping the 0x55 header + CRC16.
pub fn reassemble(blob: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + 4 <= blob.len() {
        if blob[i] != 0x55 {
            i += 1;
            continue;
        }
        let length = blob[i + 1] as usize | ((blob[i + 2] as usize & 0x03) << 8);
        if length < 6 || i + length > blob.len() {
            i += 1;
            continue;
        }
        out.extend_from_slice(&blob[i + 4..i + length - 2]);
        i += length;
    }
    out
}

fn printable(b: &[u8]) -> String {
    b.iter()
        .map(|&c| if (0x20..0x7F).contains(&c) { c as char } else { ' ' })
        .collect()
}

fn attr(s: &str, key: &str) -> Option<String> {
    let i = s.find(key)? + key.len();
    let end = s[i..].find('"')? + i;
    let v = s[i..end].trim();
    if v.is_empty() { None } else { Some(v.to_string()) }
}

/// Return `(device_id, firmware)` from a `</dji>` handshake reply.
pub fn parse_version(blob: &[u8]) -> (Option<String>, Option<String>) {
    let reassembled = reassemble(blob);
    for src in [&reassembled, blob] {
        let text = printable(src);
        let dev = attr(&text, "id=\"");
        let fw = attr(&text, "formal=\"").or_else(|| attr(&text, "version=\""));
        if dev.is_some() || fw.is_some() {
            return (dev, fw);
        }
    }
    (None, None)
}

/// Map a device id (e.g. `E3T ZV902`) to a model name.
pub fn model_name(device_id: &str) -> Option<&'static str> {
    let low = device_id.to_ascii_lowercase();
    for (code, name) in [
        ("zv900", "DJI Goggles 2"),
        ("zv901", "DJI Goggles Integra"),
        ("zv902", "DJI Goggles 3"),
    ] {
        if low.contains(code) {
            return Some(name);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn known_enable_packet() {
        // The reference packet the CRC tables were checked against.
        assert_eq!(hex(&adb_enable_pkt(0x2711)), "550e04662a1b112740076401349d");
    }

    #[test]
    fn crc8_known() {
        // crc8 over the three-byte header of the known packet -> 0x66
        assert_eq!(crc8(&[0x55, 0x0E, 0x04]), 0x66);
    }

    #[test]
    fn crc16_known() {
        // crc16 over header+body of the known packet -> 0x9d34 (LE: 34 9d)
        let hdr = [0x55u8, 0x0E, 0x04, 0x66];
        let body = [0x2Au8, 0x1B, 0x11, 0x27, 0x40, 0x07, 0x64, 0x01];
        let mut all = hdr.to_vec();
        all.extend_from_slice(&body);
        assert_eq!(crc16(&all), 0x9d34);
    }

    #[test]
    fn plan_shape() {
        let p = enable_plan();
        assert_eq!(p.handshake.len(), 28);
        assert_eq!(p.candidates.len(), 16);
        assert_eq!(p.ports.len(), 2);
        assert_eq!(p.enable, adb_enable_pkt(0x2711));
    }

    #[test]
    fn model_name_map() {
        assert_eq!(model_name("E3T ZV902"), Some("DJI Goggles 3"));
        assert_eq!(model_name("E3T ZV901"), Some("DJI Goggles Integra"));
        assert_eq!(model_name("E3T ZV900"), Some("DJI Goggles 2"));
        assert_eq!(model_name("unknown"), None);
    }

    #[test]
    fn parse_version_extracts_attrs() {
        // A minimal handshake blob with an id= and formal= pair.
        let blob = b"<dji id=\"ZV902\" formal=\"01.00.1400\"></dji>";
        let (dev, fw) = parse_version(blob);
        assert_eq!(dev.as_deref(), Some("ZV902"));
        assert_eq!(fw.as_deref(), Some("01.00.1400"));
    }
}
