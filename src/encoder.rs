//! Windows FFmpeg capture + H.264 encode command builder.
//!
//! Screen capture -> 1080p H.264 -> Annex-B access units -> Eyepiece protocol.
//! On Windows the capture backends are `ddagrab` (DXGI Desktop Duplication)
//! and `gdigrab` (GDI fallback), and the encoders are `h264_nvenc` (NVIDIA),
//! `h264_amf` (AMD), `h264_qsv` (Intel), and `libx264` (software fallback).
//! ffmpeg.exe is invoked as a separate process — mere aggregation under the GPL.

use std::path::Path;
use std::process::Command;

pub const WIDTH: u16 = 1920;
pub const HEIGHT: u16 = 1080;
pub const SOFTWARE_FPS: u16 = 60; // x264 on the CPU: 60 fps is what most machines keep up with

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoder {
    Nvenc,
    Amf,
    Qsv,
    Libx264,
}

impl Encoder {
    pub fn label(&self) -> &'static str {
        match self {
            Encoder::Nvenc => "NVIDIA (h264_nvenc)",
            Encoder::Amf => "AMD (h264_amf)",
            Encoder::Qsv => "Intel (h264_qsv)",
            Encoder::Libx264 => "CPU (libx264)",
        }
    }

    pub fn ffmpeg_name(&self) -> &'static str {
        match self {
            Encoder::Nvenc => "h264_nvenc",
            Encoder::Amf => "h264_amf",
            Encoder::Qsv => "h264_qsv",
            Encoder::Libx264 => "libx264",
        }
    }

    pub fn fps(&self) -> u16 {
        match self {
            Encoder::Libx264 => SOFTWARE_FPS,
            _ => 100,
        }
    }

    pub fn from_arg(s: &str) -> Option<Encoder> {
        match s.to_ascii_lowercase().as_str() {
            "nvenc" | "h264_nvenc" => Some(Encoder::Nvenc),
            "amf" | "h264_amf" => Some(Encoder::Amf),
            "qsv" | "h264_qsv" => Some(Encoder::Qsv),
            "libx264" | "x264" | "cpu" => Some(Encoder::Libx264),
            _ => None,
        }
    }
}

pub const ENCODERS: [Encoder; 4] = [Encoder::Nvenc, Encoder::Amf, Encoder::Qsv, Encoder::Libx264];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capture {
    DdaGrab,
    GdiGrab,
    Test,
}

impl Capture {
    pub fn label(&self) -> &'static str {
        match self {
            Capture::DdaGrab => "ddagrab",
            Capture::GdiGrab => "gdigrab",
            Capture::Test => "test",
        }
    }

    pub fn from_arg(s: &str) -> Option<Capture> {
        match s.to_ascii_lowercase().as_str() {
            "ddagrab" | "dda" | "dxgi" => Some(Capture::DdaGrab),
            "gdigrab" | "gdi" => Some(Capture::GdiGrab),
            _ => None,
        }
    }
}

pub const CAPTURES: [Capture; 2] = [Capture::DdaGrab, Capture::GdiGrab];

/// Target monitor coordinates for multi-monitor capture.
#[derive(Debug, Clone, Copy, Default)]
pub struct CaptureTarget {
    /// DXGI output index for `ddagrab` (0 = primary / first output).
    pub output_idx: usize,
    /// Optional desktop rectangle `(x, y, width, height)` for `gdigrab`.
    pub rect: Option<(i32, i32, i32, i32)>,
}

fn which_ffmpeg() -> Option<String> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for name in ["ffmpeg.exe", "ffmpeg"] {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand.to_string_lossy().to_string());
            }
        }
    }
    None
}

pub fn find_ffmpeg(explicit: Option<&str>) -> Result<String, String> {
    if let Some(e) = explicit {
        if Path::new(e).is_file() {
            return Ok(e.to_string());
        }
    }
    if let Ok(env) = std::env::var("SHRAMKO_FFMPEG") {
        if Path::new(&env).is_file() {
            return Ok(env);
        }
    }
    // A self-contained build bundles ffmpeg.exe next to the executable in lib\.
    if let Some(p) = crate::paths::bundled("ffmpeg") {
        return Ok(p.to_string_lossy().to_string());
    }
    if let Some(p) = which_ffmpeg() {
        return Ok(p);
    }
    Err("ffmpeg.exe not found; reinstall Goggles Link or set SHRAMKO_FFMPEG".to_string())
}

/// Scale + pad into 1920x1080 (the goggles panel has no scaler).
fn fit_filter() -> String {
    format!(
        "scale={WIDTH}:{HEIGHT}:force_original_aspect_ratio=decrease:flags=fast_bilinear,\
         pad={WIDTH}:{HEIGHT}:(ow-iw)/2:(oh-ih)/2"
    )
}

/// Encoder settings the goggles' VC8000D hardware decoder accepts: 1 reference frame,
/// no B-frames, real IDRs on a fixed period, an access-unit delimiter before
/// each picture, constant bitrate, low latency.
pub fn encoder_args(enc: Encoder, fps: u16, mbit: u32, keyframe_s: u16) -> Vec<String> {
    let bitrate = (mbit as u64) * 1_000_000;
    let vbv = std::cmp::max(bitrate * 2 / fps.max(1) as u64, 200_000);
    let period = fps.max(1) as u64 * keyframe_s.max(1) as u64;
    let mut v: Vec<String> = Vec::new();

    let rate = |v: &mut Vec<String>| {
        v.push("-b:v".into());
        v.push(bitrate.to_string());
        v.push("-maxrate".into());
        v.push(bitrate.to_string());
        v.push("-bufsize".into());
        v.push(vbv.to_string());
    };
    let gop = |v: &mut Vec<String>| {
        v.push("-g".into());
        v.push(period.to_string());
        v.push("-force_key_frames".into());
        v.push(format!("expr:not(mod(n,{period}))"));
    };

    match enc {
        Encoder::Nvenc => {
            v.extend(
                [
                    "-c:v", "h264_nvenc", "-preset", "p1", "-tune", "ull", "-rc", "cbr",
                    "-zerolatency", "1", "-delay", "0", "-profile:v", "high", "-level:v", "5.1",
                ]
                .map(String::from),
            );
            rate(&mut v);
            v.extend(["-bf", "0", "-refs", "1", "-forced-idr", "1", "-aud", "1"].map(String::from));
            gop(&mut v);
        }
        Encoder::Amf => {
            v.extend(
                [
                    "-c:v", "h264_amf", "-usage", "ultralowlatency", "-quality", "speed",
                    "-rc", "cbr", "-latency", "1", "-async_depth", "1",
                    "-profile", "high", "-level", "5.1",
                ]
                .map(String::from),
            );
            rate(&mut v);
            v.extend(["-bf", "0", "-forced_idr", "1", "-aud", "1"].map(String::from));
            gop(&mut v);
        }
        Encoder::Qsv => {
            v.extend(
                [
                    "-c:v", "h264_qsv", "-preset", "veryfast", "-async_depth", "1",
                    "-look_ahead", "0", "-low_delay_brc", "1", "-profile:v", "high",
                ]
                .map(String::from),
            );
            rate(&mut v);
            v.extend(
                ["-bf", "0", "-refs", "1", "-forced-idr", "1", "-aud", "1", "-idr_interval", "0"]
                    .map(String::from),
            );
            gop(&mut v);
        }
        Encoder::Libx264 => {
            let x264 = format!(
                "aud=1:keyint={period}:min-keyint={period}:scenecut=0:ref=1:bframes=0:\
                 nal-hrd=cbr:force-cfr=1:repeat-headers=1"
            );
            v.extend(
                [
                    "-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency",
                    "-pix_fmt", "yuv420p", "-profile:v", "high", "-level:v", "5.1",
                ]
                .map(String::from),
            );
            rate(&mut v);
            v.push("-x264-params".into());
            v.push(x264);
            gop(&mut v);
        }
    }
    v
}

/// Full ffmpeg command: grab the Windows screen, fit into 1920x1080, encode, write raw
/// H.264 Annex-B to `out` (usually `pipe:1`).
#[allow(clippy::too_many_arguments)]
pub fn encoder_command(
    ffmpeg: &str,
    test_source: bool,
    fps: u16,
    mbit: u32,
    target: CaptureTarget,
    keyframe_s: u16,
    frames: u32,
    enc: Encoder,
    capture: Capture,
    out: &str,
) -> Vec<String> {
    let mut cmd: Vec<String> = vec![
        ffmpeg.to_string(),
        "-hide_banner".into(),
        "-nostdin".into(),
        "-loglevel".into(),
        "error".into(),
    ];
    let fit = fit_filter();
    if test_source {
        cmd.extend([
            "-re".into(),
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            format!("testsrc2=size={WIDTH}x{HEIGHT}:rate={fps}"),
            "-vf".into(),
            "format=nv12".into(),
        ]);
    } else {
        match capture {
            Capture::DdaGrab => {
                cmd.extend([
                    "-filter_complex".into(),
                    format!(
                        "ddagrab=output_idx={}:framerate={fps}:draw_mouse=1,hwdownload,format=bgra,{fit},format=nv12",
                        target.output_idx
                    ),
                ]);
            }
            Capture::GdiGrab => {
                cmd.extend([
                    "-f".into(),
                    "gdigrab".into(),
                    "-framerate".into(),
                    fps.to_string(),
                    "-draw_mouse".into(),
                    "1".into(),
                ]);
                if let Some((x, y, w, h)) = target.rect {
                    if w > 0 && h > 0 {
                        cmd.extend([
                            "-offset_x".into(),
                            x.to_string(),
                            "-offset_y".into(),
                            y.to_string(),
                            "-video_size".into(),
                            format!("{w}x{h}"),
                        ]);
                    }
                }
                cmd.extend([
                    "-i".into(),
                    "desktop".into(),
                    "-vf".into(),
                    format!("{fit},format=nv12"),
                ]);
            }
            Capture::Test => unreachable!(),
        }
    }
    cmd.extend([
        "-r".into(),
        fps.to_string(),
        "-fps_mode".into(),
        "cfr".into(),
        "-an".into(),
    ]);
    cmd.extend(encoder_args(enc, fps, mbit, keyframe_s));
    cmd.extend(["-flush_packets".into(), "1".into()]);
    if frames > 0 {
        cmd.extend(["-frames:v".into(), frames.to_string()]);
    }
    if out == "null" {
        cmd.extend(["-f".into(), "null".into(), "-".into()]);
    } else {
        cmd.extend(["-f".into(), "h264".into(), out.to_string()]);
    }
    cmd
}

/// Encode a few real frames with this grabber + encoder. Returns `(ok, error)`.
pub fn probe(
    ffmpeg: &str,
    test_source: bool,
    capture: Capture,
    enc: Encoder,
    fps: u16,
    target: CaptureTarget,
) -> (bool, String) {
    let args = encoder_command(ffmpeg, test_source, fps, 20, target, 1, 6, enc, capture, "null");
    let mut cmd = Command::new(&args[0]);
    cmd.args(&args[1..]).envs(crate::paths::bundled_env());
    crate::paths::hide_console(&mut cmd);
    match cmd.output() {
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            let last: String = err.lines().rev().take(3).collect::<Vec<_>>().join(" | ");
            (o.status.success(), last)
        }
        Err(e) => (false, e.to_string()),
    }
}

/// Yield `(capture, encoder)` pairs that really produce frames, best first.
pub fn working_pipelines(
    ffmpeg: &str,
    test_source: bool,
    target: CaptureTarget,
    want_encoder: Option<Encoder>,
    want_capture: Option<Capture>,
    mut log: impl FnMut(String),
) -> Vec<(Capture, Encoder)> {
    let encoders: Vec<Encoder> = want_encoder.map(|e| vec![e]).unwrap_or_else(|| ENCODERS.to_vec());
    let captures: Vec<Capture> = want_capture
        .map(|c| vec![c])
        .unwrap_or_else(|| CAPTURES.to_vec());
    let captures: Vec<Capture> = if test_source { vec![Capture::Test] } else { captures };
    let mut out = Vec::new();
    let mut found = false;
    for capture in &captures {
        for enc in &encoders {
            let fps = if *enc == Encoder::Libx264 { SOFTWARE_FPS } else { 100 };
            let (ok, err) = probe(ffmpeg, test_source, *capture, *enc, fps, target);
            log(format!(
                "  try {:8} + {:10}: {}",
                capture.label(),
                enc.ffmpeg_name(),
                if ok { "ok".into() } else { format!("no ({})", &err[..err.len().min(160)]) }
            ));
            if ok {
                found = true;
                out.push((*capture, *enc));
            }
        }
        if found && want_capture.is_none() {
            break; // the first grabber that works is enough
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annexb::{is_idr, AccessUnitSplitter};

    /// End-to-end (no goggles): encode a synthetic pattern with the real ffmpeg.exe,
    /// split the Annex-B stream, and confirm the first access unit is an IDR.
    #[test]
    fn encodes_valid_h264_from_test_source() {
        let ffmpeg = match find_ffmpeg(None) {
            Ok(f) => f,
            Err(_) => {
                eprintln!("skipping: ffmpeg not found");
                return;
            }
        };
        let out = std::env::temp_dir().join(format!("goggles-link-test-{}.h264", std::process::id()));
        let args = encoder_command(
            &ffmpeg,
            true,
            60,
            20,
            CaptureTarget::default(),
            1,
            12,
            Encoder::Libx264,
            Capture::Test,
            out.to_str().unwrap(),
        );
        let mut cmd = Command::new(&args[0]);
        cmd.args(&args[1..]);
        crate::paths::hide_console(&mut cmd);
        let status = cmd.status();
        assert!(status.map(|s| s.success()).unwrap_or(false), "ffmpeg encode failed");
        let data = std::fs::read(&out).expect("encoded file readable");
        let _ = std::fs::remove_file(&out);
        assert!(data.len() > 100, "encoded output too small ({})", data.len());

        let mut sp = AccessUnitSplitter::new(4 << 20);
        let mut aus = sp.feed(&data).expect("valid Annex-B with AUDs");
        aus.extend(sp.flush());
        assert!(!aus.is_empty(), "no access units produced");
        assert!(is_idr(&aus[0]), "first access unit should be an IDR");
    }
}
