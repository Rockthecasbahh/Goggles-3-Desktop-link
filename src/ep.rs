//! Eyepiece wire protocol (PC side).
//!
//! One TCP connection on 127.0.0.1:42420, carried over USB by
//! `adb forward tcp:42420 tcp:42420`. Video goes PC -> goggles; head pose and
//! stats come back on the same socket. Every message is an 8-byte little-endian
//! header (`'E' 'P' type flags u32 len`) followed by the payload.
//!
//! Grounded in grom-labs/natartos PR #5 `mods/eyepiece/bridge/proto.h` (AGPL-3.0).
#![allow(dead_code)] // protocol completeness: constants/parsers for the full EP wire protocol

pub const EP_PORT: u16 = 42420;
pub const EP_VERSION: u8 = 1;
pub const EP_MAX_PAYLOAD: usize = 4 << 20;

// PC -> goggles
pub const EP_VIDEO: u8 = 0x01; // ep_video_t + Annex-B AU; flags bit0 = keyframe
pub const EP_PING: u8 = 0x02; // u64 t_pc_us
pub const EP_CTRL: u8 = 0x03; // u8 op
pub const EP_STREAM: u8 = 0x04; // ep_stream_t: width,height,codec,fps (before any video)
// goggles -> PC
pub const EP_POSE: u8 = 0x81; // ep_pose_t
pub const EP_PONG: u8 = 0x82; // u64 t_pc_us, u64 t_dev_us
pub const EP_LOG: u8 = 0x83; // UTF-8 text
pub const EP_FRAME: u8 = 0x84; // ep_frame_t
pub const EP_INFO: u8 = 0x85; // ep_info_t

pub const EP_FLAG_KEY: u8 = 0x01;

pub const EP_CODEC_H264: u8 = 0;
pub const EP_CODEC_HEVC: u8 = 1;

pub const EP_OP_RECENTER: u8 = 1;
pub const EP_OP_QUIT: u8 = 2;
pub const EP_OP_HEADTRACK: u8 = 3;

fn header(msg_type: u8, len: usize, flags: u8) -> Vec<u8> {
    let mut v = Vec::with_capacity(8);
    v.extend_from_slice(b"EP");
    v.push(msg_type);
    v.push(flags);
    v.extend_from_slice(&(len as u32).to_le_bytes());
    v
}

pub fn stream_msg(width: u16, height: u16, fps: u8, codec: u8) -> Vec<u8> {
    let mut body = Vec::with_capacity(8);
    body.extend_from_slice(&width.to_le_bytes());
    body.extend_from_slice(&height.to_le_bytes());
    body.push(codec);
    body.push(fps);
    body.extend_from_slice(&0u16.to_le_bytes()); // rsv
    let mut m = header(EP_STREAM, body.len(), 0);
    m.extend_from_slice(&body);
    m
}

pub fn video_msg(access_unit: &[u8], pts_us: u64, keyframe: bool, codec: u8) -> Vec<u8> {
    let mut body = Vec::with_capacity(12 + access_unit.len());
    body.extend_from_slice(&pts_us.to_le_bytes());
    body.push(codec);
    body.extend_from_slice(&[0u8; 3]); // rsv
    body.extend_from_slice(access_unit);
    let flags = if keyframe { EP_FLAG_KEY } else { 0 };
    let mut m = header(EP_VIDEO, body.len(), flags);
    m.extend_from_slice(&body);
    m
}

pub fn ping_msg(t_pc_us: u64) -> Vec<u8> {
    let body = t_pc_us.to_le_bytes();
    let mut m = header(EP_PING, body.len(), 0);
    m.extend_from_slice(&body);
    m
}

pub fn ctrl_msg(op: u8, arg: Option<u8>) -> Vec<u8> {
    let mut body = vec![op];
    if let Some(a) = arg {
        body.push(a);
    }
    let mut m = header(EP_CTRL, body.len(), 0);
    m.extend_from_slice(&body);
    m
}

/// Incremental parser for the goggles -> PC direction.
#[derive(Default)]
pub struct Reader {
    buf: Vec<u8>,
}

impl Reader {
    pub fn new() -> Self {
        Reader { buf: Vec::new() }
    }

    /// Append bytes, return `(msg_type, flags, payload)` for each complete message.
    pub fn feed(&mut self, data: &[u8]) -> Result<Vec<(u8, u8, Vec<u8>)>, String> {
        self.buf.extend_from_slice(data);
        let mut out = Vec::new();
        loop {
            if self.buf.len() < 8 {
                break;
            }
            let m0 = self.buf[0];
            let m1 = self.buf[1];
            let mtype = self.buf[2];
            let flags = self.buf[3];
            let length = u32::from_le_bytes([self.buf[4], self.buf[5], self.buf[6], self.buf[7]])
                as usize;
            if m0 != b'E' || m1 != b'P' {
                self.buf.remove(0); // resync: drop one byte and retry
                continue;
            }
            if length > EP_MAX_PAYLOAD {
                return Err(format!("EP payload too large: {}", length));
            }
            if self.buf.len() < 8 + length {
                break;
            }
            let payload = self.buf[8..8 + length].to_vec();
            self.buf.drain(..8 + length);
            out.push((mtype, flags, payload));
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Pose {
    pub t_dev_us: u64,
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
    pub active: u8,
    pub source: u8,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FrameStat {
    pub pts: u64,
    pub t_recv: u64,
    pub t_shown: u64,
    pub decode_us: u32,
    pub convert_us: u32,
    pub queue_depth: u32,
    pub dropped: u32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Info {
    pub version: u32,
    pub fb_w: u16,
    pub fb_h: u16,
    pub decoder: u8,
    pub headtrack: u8,
}

fn u64le(p: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(p[at..at + 8].try_into().unwrap())
}
fn u32le(p: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(p[at..at + 4].try_into().unwrap())
}
fn f32le(p: &[u8], at: usize) -> f32 {
    f32::from_le_bytes(p[at..at + 4].try_into().unwrap())
}

pub fn parse_pose(p: &[u8]) -> Option<Pose> {
    if p.len() < 24 {
        return None;
    }
    Some(Pose {
        t_dev_us: u64le(p, 0),
        yaw: f32le(p, 8),
        pitch: f32le(p, 12),
        roll: f32le(p, 16),
        active: p[20],
        source: p[21],
    })
}

pub fn parse_frame(p: &[u8]) -> Option<FrameStat> {
    if p.len() < 40 {
        return None;
    }
    Some(FrameStat {
        pts: u64le(p, 0),
        t_recv: u64le(p, 8),
        t_shown: u64le(p, 16),
        decode_us: u32le(p, 24),
        convert_us: u32le(p, 28),
        queue_depth: u32le(p, 32),
        dropped: u32le(p, 36),
    })
}

pub fn parse_info(p: &[u8]) -> Option<Info> {
    if p.len() < 12 {
        return None;
    }
    Some(Info {
        version: u32le(p, 0),
        fb_w: u16::from_le_bytes([p[4], p[5]]),
        fb_h: u16::from_le_bytes([p[6], p[7]]),
        decoder: p[8],
        headtrack: p[9],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_msg_layout() {
        let m = stream_msg(1920, 1080, 100, EP_CODEC_H264);
        assert_eq!(&m[0..4], b"EP\x04\x00");
        let len = u32::from_le_bytes([m[4], m[5], m[6], m[7]]) as usize;
        assert_eq!(len, 8);
        assert_eq!(u16::from_le_bytes([m[8], m[9]]), 1920);
        assert_eq!(u16::from_le_bytes([m[10], m[11]]), 1080);
        assert_eq!(m[12], EP_CODEC_H264);
        assert_eq!(m[13], 100);
    }

    #[test]
    fn video_msg_keyframe_flag() {
        let au = [0x00u8, 0x00, 0x00, 0x01, 0x65];
        let m = video_msg(&au, 12345, true, EP_CODEC_H264);
        assert_eq!(&m[0..4], b"EP\x01\x01"); // type 1, key flag set
        // pts_us
        assert_eq!(u64::from_le_bytes(m[8..16].try_into().unwrap()), 12345);
        // codec then payload
        assert_eq!(m[16], EP_CODEC_H264);
        assert_eq!(&m[20..], &au);
    }

    #[test]
    fn reader_resync_and_roundtrip() {
        let mut r = Reader::new();
        let msg = stream_msg(1920, 1080, 100, EP_CODEC_H264);
        // Prepend a garbage byte; the reader must resync.
        let mut stream = vec![0xFFu8];
        stream.extend_from_slice(&msg);
        let out = r.feed(&stream).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, EP_STREAM);
    }

    #[test]
    fn pose_roundtrip() {
        let pose = Pose { t_dev_us: 42, yaw: 1.5, pitch: -0.5, roll: 0.25, active: 1, source: 2 };
        let mut body = Vec::new();
        body.extend_from_slice(&pose.t_dev_us.to_le_bytes());
        body.extend_from_slice(&pose.yaw.to_le_bytes());
        body.extend_from_slice(&pose.pitch.to_le_bytes());
        body.extend_from_slice(&pose.roll.to_le_bytes());
        body.push(pose.active);
        body.push(pose.source);
        body.extend_from_slice(&0u16.to_le_bytes());
        let got = parse_pose(&body).unwrap();
        assert!((got.yaw - 1.5).abs() < 1e-6);
        assert_eq!(got.active, 1);
        assert_eq!(got.source, 2);
    }
}
