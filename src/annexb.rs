//! Split an H.264 Annex-B elementary stream into access units.
//!
//! The encoder is asked to emit an access-unit delimiter (AUD, NAL type 9)
//! before every picture (`-aud 1`). Each yielded access unit starts with its
//! AUD and keeps every following NAL (SPS/PPS on keyframes, then the slice) —
//! a complete, standard Annex-B access unit the goggles' hardware decoder
//! accepts. Adapted from goggles-bridge `annexb.py` (GPL-3.0); here the AUD is
//! kept, not stripped.

const AUD_4: &[u8] = b"\x00\x00\x01\x09"; // 3-byte start code + AUD
const AUD_5: &[u8] = b"\x00\x00\x00\x01\x09"; // 4-byte start code + AUD
const SC_4: &[u8] = b"\x00\x00\x00\x01";
const SC_3: &[u8] = b"\x00\x00\x01";

/// Positions where an AUD starts, longest (4-byte) start code first, as the
/// Python `_AUD.finditer` would match.
fn aud_positions(buf: &[u8]) -> Vec<usize> {
    let mut pos = Vec::new();
    let mut i = 0usize;
    while i < buf.len() {
        if buf.len() - i >= 5 && &buf[i..i + 5] == AUD_5 {
            pos.push(i);
            i += 5;
        } else if buf.len() - i >= 4 && &buf[i..i + 4] == AUD_4 {
            pos.push(i);
            i += 4;
        } else {
            i += 1;
        }
    }
    pos
}

/// NAL unit types found in an access unit, in order.
pub fn nal_types(au: &[u8]) -> Vec<u8> {
    let mut types = Vec::new();
    let mut i = 0usize;
    while i < au.len() {
        let (pos, len) = if au.len() - i >= 4 && &au[i..i + 4] == SC_4 {
            (i, 4)
        } else if au.len() - i >= 3 && &au[i..i + 3] == SC_3 {
            (i, 3)
        } else {
            i += 1;
            continue;
        };
        let after = pos + len;
        if after < au.len() {
            types.push(au[after] & 0x1F);
        }
        i = after;
    }
    types
}

/// True if the access unit holds an IDR picture (NAL type 5).
pub fn is_idr(au: &[u8]) -> bool {
    nal_types(au).contains(&5)
}

/// Feed raw encoder bytes, get back whole access units.
pub struct AccessUnitSplitter {
    max: usize,
    buf: Vec<u8>,
}

impl AccessUnitSplitter {
    pub fn new(max_au_bytes: usize) -> Self {
        AccessUnitSplitter { max: max_au_bytes, buf: Vec::new() }
    }

    /// Append bytes, return every complete access unit.
    pub fn feed(&mut self, data: &[u8]) -> Result<Vec<Vec<u8>>, String> {
        self.buf.extend_from_slice(data);
        let starts = aud_positions(&self.buf);
        if starts.is_empty() {
            if self.buf.len() > self.max {
                return Err("no AUD found; is -aud 1 set?".to_string());
            }
            return Ok(Vec::new());
        }
        // Bytes before the first AUD cannot start an AU; drop them.
        if starts[0] > 0 {
            self.buf.drain(..starts[0]);
        }
        let starts = aud_positions(&self.buf);
        let mut units = Vec::new();
        for w in starts.windows(2) {
            let au = self.buf[w[0]..w[1]].to_vec();
            if au.len() > self.max {
                return Err(format!("access unit exceeds {} bytes", self.max));
            }
            units.push(au);
        }
        // Keep the last (possibly incomplete) AU in the buffer.
        if starts.len() > 1 {
            self.buf.drain(..starts[starts.len() - 1]);
        }
        Ok(units)
    }

    /// Drain the trailing access unit at end of stream, if it started with an AUD.
    #[allow(dead_code)] // used by the round-trip / self-test flows, not the live stream
    pub fn flush(&mut self) -> Vec<Vec<u8>> {
        if self.buf.is_empty() {
            self.buf.clear();
            return Vec::new();
        }
        if aud_positions(&self.buf).first() == Some(&0) {
            return vec![std::mem::take(&mut self.buf)];
        }
        self.buf.clear();
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idr_detection() {
        // AUD (9) + SPS (7) + PPS (8) + IDR slice (5)
        let au = b"\x00\x00\x00\x01\x09\x10\x00\x00\x00\x01\x67\x00\x00\x00\x01\x68\x00\x00\x00\x01\x65\x88";
        assert!(is_idr(au));
        assert_eq!(nal_types(au), vec![9, 7, 8, 5]);
    }

    #[test]
    fn non_idr_detection() {
        // AUD (9) + non-IDR slice (1)
        let au = b"\x00\x00\x00\x01\x09\x10\x00\x00\x00\x01\x41\x88";
        assert!(!is_idr(au));
        assert_eq!(nal_types(au), vec![9, 1]);
    }

    #[test]
    fn split_two_units() {
        let mut sp = AccessUnitSplitter::new(1 << 20);
        let au1 = b"\x00\x00\x00\x01\x09\x10\x00\x00\x00\x01\x65\x88";
        let au2 = b"\x00\x00\x00\x01\x09\x10\x00\x00\x00\x01\x41\x88";
        let mut stream = Vec::new();
        stream.extend_from_slice(au1);
        stream.extend_from_slice(au2);
        // Feed one byte at a time to exercise incremental buffering.
        let mut got = Vec::new();
        for b in &stream {
            got.extend(sp.feed(&[*b]).unwrap());
        }
        got.extend(sp.flush());
        assert_eq!(got.len(), 2);
        assert_eq!(got[0], au1);
        assert_eq!(got[1], au2);
    }
}
