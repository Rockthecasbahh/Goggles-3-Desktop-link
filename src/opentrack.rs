//! Head-pose -> opentrack "UDP over network" input (6 doubles), UDP 4242.

use std::net::UdpSocket;

use crate::ep::Pose;

pub struct OpentrackForwarder {
    sock: Option<UdpSocket>,
}

impl OpentrackForwarder {
    pub fn new(port: u16) -> Self {
        if port == 0 {
            return OpentrackForwarder { sock: None };
        }
        // Opentrack's UDP-over-network input takes 6 little-endian doubles:
        // x, y, z, yaw, pitch, roll.
        let sock = UdpSocket::bind(("0.0.0.0", 0)).ok();
        if let Some(s) = &sock {
            let _ = s.connect(("127.0.0.1", port));
        }
        OpentrackForwarder { sock }
    }

    pub fn send(&self, pose: &Pose) {
        if let Some(s) = &self.sock {
            let mut pkt = [0u8; 48];
            pkt[0..8].copy_from_slice(&0f64.to_le_bytes()); // x
            pkt[8..16].copy_from_slice(&0f64.to_le_bytes()); // y
            pkt[16..24].copy_from_slice(&0f64.to_le_bytes()); // z
            pkt[24..32].copy_from_slice(&(pose.yaw as f64).to_le_bytes());
            pkt[32..40].copy_from_slice(&(pose.pitch as f64).to_le_bytes());
            pkt[40..48].copy_from_slice(&(pose.roll as f64).to_le_bytes());
            let _ = s.send(&pkt);
        }
    }
}
