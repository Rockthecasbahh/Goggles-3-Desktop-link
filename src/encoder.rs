//! Cross-platform FFmpeg capture + H.264 encode command builder.
//!
//! Screen capture -> 1080p H.264 -> Annex-B access units -> Eyepiece protocol.
//! - Windows: `ddagrab` / `gdigrab` + `h264_nvenc`, `h264_amf`, `h264_qsv`, `libx264`
//! - Linux:   `pipewire` (Wayland via gst-launch-1.0) / `x11grab` / `kmsgrab`
//!            + `h264_nvenc`, `h264_vaapi`, `h264_qsv`, `libx264`
//! ffmpeg is invoked as a separate process — mere aggregation under the GPL.

use std::path::Path;
use std::process::Command;

pub const WIDTH: u16 = 1920;
pub const HEIGHT: u16 = 1080;
pub const SOFTWARE_FPS: u16 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoder {
    Nvenc,
    #[cfg(target_os = "windows")]
    Amf,
    #[cfg(target_os = "linux")]
    Vaapi,
    Qsv,
    Libx264,
}

impl Encoder {
    pub fn label(&self) -> &'static str {
        match self {
            Encoder::Nvenc => "NVIDIA (h264_nvenc)",
            #[cfg(target_os = "windows")]
            Encoder::Amf => "AMD (h264_amf)",
            #[cfg(target_os = "linux")]
            Encoder::Vaapi => "VA-API (h264_vaapi)",
            Encoder::Qsv => "Intel (h264_qsv)",
            Encoder::Libx264 => "CPU (libx264)",
        }
    }

    pub fn ffmpeg_name(&self) -> &'static str {
        match self {
            Encoder::Nvenc => "h264_nvenc",
            #[cfg(target_os = "windows")]
            Encoder::Amf => "h264_amf",
            #[cfg(target_os = "linux")]
            Encoder::Vaapi => "h264_vaapi",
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
            #[cfg(target_os = "windows")]
            "amf" | "h264_amf" => Some(Encoder::Amf),
            #[cfg(target_os = "linux")]
            "vaapi" | "h264_vaapi" => Some(Encoder::Vaapi),
            "qsv" | "h264_qsv" => Some(Encoder::Qsv),
            "libx264" | "x264" | "cpu" => Some(Encoder::Libx264),
            _ => None,
        }
    }
}

#[cfg(target_os = "windows")]
pub const ENCODERS: [Encoder; 4] = [Encoder::Nvenc, Encoder::Amf, Encoder::Qsv, Encoder::Libx264];

#[cfg(target_os = "linux")]
pub const ENCODERS: [Encoder; 4] = [Encoder::Nvenc, Encoder::Qsv, Encoder::Vaapi, Encoder::Libx264];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capture {
    #[cfg(target_os = "windows")]
    DdaGrab,
    #[cfg(target_os = "windows")]
    GdiGrab,
    #[cfg(target_os = "linux")]
    PipeWire,
    #[cfg(target_os = "linux")]
    X11Grab,
    #[cfg(target_os = "linux")]
    KmsGrab,
    Test,
}

impl Capture {
    pub fn label(&self) -> &'static str {
        match self {
            #[cfg(target_os = "windows")]
            Capture::DdaGrab => "ddagrab",
            #[cfg(target_os = "windows")]
            Capture::GdiGrab => "gdigrab",
            #[cfg(target_os = "linux")]
            Capture::PipeWire => "pipewire",
            #[cfg(target_os = "linux")]
            Capture::X11Grab => "x11grab",
            #[cfg(target_os = "linux")]
            Capture::KmsGrab => "kmsgrab",
            Capture::Test => "test",
        }
    }

    pub fn from_arg(s: &str) -> Option<Capture> {
        match s.to_ascii_lowercase().as_str() {
            #[cfg(target_os = "windows")]
            "ddagrab" | "dda" | "dxgi" => Some(Capture::DdaGrab),
            #[cfg(target_os = "windows")]
            "gdigrab" | "gdi" => Some(Capture::GdiGrab),
            #[cfg(target_os = "linux")]
            "pipewire" | "wayland" | "portal" => Some(Capture::PipeWire),
            #[cfg(target_os = "linux")]
            "x11grab" | "x11" => Some(Capture::X11Grab),
            #[cfg(target_os = "linux")]
            "kmsgrab" | "kms" => Some(Capture::KmsGrab),
            _ => None,
        }
    }
}

#[cfg(target_os = "windows")]
pub const CAPTURES: [Capture; 2] = [Capture::DdaGrab, Capture::GdiGrab];

#[cfg(target_os = "linux")]
pub const CAPTURES: [Capture; 2] = [Capture::X11Grab, Capture::KmsGrab];

/// Target monitor coordinates / display for capture.
#[derive(Debug, Clone, Default)]
pub struct CaptureTarget {
    /// DXGI output index (Windows) or monitor index (Linux).
    #[allow(dead_code)]
    pub output_idx: usize,
    /// Optional desktop rectangle `(x, y, width, height)`.
    pub rect: Option<(i32, i32, i32, i32)>,
    /// X11 display string on Linux (e.g. `:0` or `:12`).
    #[cfg(target_os = "linux")]
    pub x11_display: Option<String>,
    /// Wayland PipeWire node ID from `xdg-desktop-portal`.
    #[cfg(target_os = "linux")]
    pub pipewire_node: Option<u32>,
    /// Permission-scoped PipeWire remote fd from `OpenPipeWireRemote`.
    #[cfg(target_os = "linux")]
    pub pipewire_fd: Option<i32>,
}

fn which_bin(names: &[&str]) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for name in names {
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
    if let Some(p) = crate::paths::bundled("ffmpeg") {
        return Ok(p.to_string_lossy().to_string());
    }
    if let Some(p) = which_bin(&["ffmpeg.exe", "ffmpeg"]) {
        return Ok(p);
    }
    Err("ffmpeg not found; reinstall Goggles Link or set SHRAMKO_FFMPEG".to_string())
}

#[cfg(target_os = "linux")]
fn has_system_gst_pipewire() -> bool {
    const DIRS: &[&str] = &[
        "/usr/lib/gstreamer-1.0",
        "/usr/lib/x86_64-linux-gnu/gstreamer-1.0",
        "/usr/lib64/gstreamer-1.0",
    ];
    DIRS.iter()
        .any(|d| Path::new(d).join("libgstpipewire.so").is_file())
}

/// Locate `gst-launch-1.0` and return `(path, is_bundled)`.
///
/// Prefers the host's system `gst-launch-1.0` when `libgstpipewire.so` is
/// installed on the host so the PipeWire client matches the host compositor's
/// PipeWire daemon (avoiding `error alloc buffers: Invalid argument` between
/// older bundled PipeWire 0.3.65 and modern PipeWire 1.x / KWin 6). Falls back
/// to the bundled copy on minimal systems without system GStreamer PipeWire.
#[cfg(target_os = "linux")]
pub fn find_gst_launch() -> Option<(String, bool)> {
    if has_system_gst_pipewire() {
        if let Some(p) = which_bin(&["gst-launch-1.0"]) {
            return Some((p, false));
        }
    }
    if let Some(p) = crate::paths::bundled("gst-launch-1.0") {
        return Some((p.to_string_lossy().to_string(), true));
    }
    which_bin(&["gst-launch-1.0"]).map(|p| (p, false))
}

/// Scale + pad into 1920x1080 (the goggles panel has no scaler).
fn fit_filter() -> String {
    format!(
        "scale={WIDTH}:{HEIGHT}:force_original_aspect_ratio=decrease:flags=fast_bilinear,\
         pad={WIDTH}:{HEIGHT}:(ow-iw)/2:(oh-ih)/2"
    )
}

#[cfg(target_os = "linux")]
fn vaapi_device() -> String {
    std::env::var("SHRAMKO_VAAPI_DEV").unwrap_or_else(|_| "/dev/dri/renderD128".to_string())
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
        #[cfg(target_os = "windows")]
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
        #[cfg(target_os = "linux")]
        Encoder::Vaapi => {
            v.extend(
                [
                    "-c:v", "h264_vaapi", "-rc_mode", "CBR", "-profile:v", "high",
                    "-level:v", "5.1", "-aud", "1", "-bf", "0", "-refs", "1",
                ]
                .map(String::from),
            );
            rate(&mut v);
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

/// Build the `gst-launch-1.0` command for Linux Wayland PipeWire capture,
/// outputting raw `NV12` 1920x1080 frames to stdout for FFmpeg stdin.
#[cfg(target_os = "linux")]
pub fn gst_pipewire_command(gst_launch: &str, node_id: u32, pw_fd: Option<i32>, fps: u16) -> Vec<String> {
    let mut cmd = vec![
        gst_launch.to_string(),
        "-q".into(),
        "pipewiresrc".into(),
    ];
    if let Some(fd) = pw_fd {
        cmd.push(format!("fd={fd}"));
    }
    cmd.extend([
        format!("path={node_id}"),
        "do-timestamp=true".into(),
        "keepalive-time=1000".into(),
        "!".into(),
        "video/x-raw".into(),
        "!".into(),
        "queue".into(),
        "max-size-buffers=2".into(),
        "leaky=downstream".into(),
        "!".into(),
        "videoconvert".into(),
        "!".into(),
        "videoscale".into(),
        "add-borders=true".into(),
        "!".into(),
        "videorate".into(),
        "!".into(),
        format!("video/x-raw,format=NV12,width={WIDTH},height={HEIGHT},framerate={fps}/1"),
        "!".into(),
        "fdsink".into(),
        "fd=1".into(),
    ]);
    cmd
}

/// Full ffmpeg command: grab the screen (or read rawvideo from stdin on PipeWire),
/// fit into 1920x1080, encode, write raw H.264 Annex-B to `out` (usually `pipe:1`).
#[allow(clippy::too_many_arguments)]
pub fn encoder_command(
    ffmpeg: &str,
    test_source: bool,
    fps: u16,
    mbit: u32,
    target: &CaptureTarget,
    keyframe_s: u16,
    frames: u32,
    enc: Encoder,
    capture: Capture,
    out: &str,
) -> Vec<String> {
    let mut cmd: Vec<String> = vec![
        ffmpeg.to_string(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
    ];

    #[cfg(target_os = "linux")]
    let is_pipewire = !test_source && capture == Capture::PipeWire;
    #[cfg(not(target_os = "linux"))]
    let is_pipewire = false;

    if !is_pipewire {
        cmd.push("-nostdin".into());
    }

    #[cfg(target_os = "linux")]
    if enc == Encoder::Vaapi {
        cmd.extend(["-vaapi_device".into(), vaapi_device()]);
    }

    let fit = fit_filter();
    #[cfg(target_os = "linux")]
    let fmt_tail = if enc == Encoder::Vaapi {
        "format=nv12,hwupload"
    } else {
        "format=nv12"
    };
    #[cfg(not(target_os = "linux"))]
    let fmt_tail = "format=nv12";

    if test_source {
        cmd.extend([
            "-re".into(),
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            format!("testsrc2=size={WIDTH}x{HEIGHT}:rate={fps}"),
            "-vf".into(),
            fmt_tail.into(),
        ]);
    } else {
        match capture {
            #[cfg(target_os = "windows")]
            Capture::DdaGrab => {
                cmd.extend([
                    "-filter_complex".into(),
                    format!(
                        "ddagrab=output_idx={}:framerate={fps}:draw_mouse=1,hwdownload,format=bgra,{fit},format=nv12",
                        target.output_idx
                    ),
                ]);
            }
            #[cfg(target_os = "windows")]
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
            #[cfg(target_os = "linux")]
            Capture::PipeWire => {
                cmd.extend([
                    "-f".into(),
                    "rawvideo".into(),
                    "-pix_fmt".into(),
                    "nv12".into(),
                    "-video_size".into(),
                    format!("{WIDTH}x{HEIGHT}"),
                    "-framerate".into(),
                    fps.to_string(),
                    "-i".into(),
                    "pipe:0".into(),
                ]);
                if enc == Encoder::Vaapi {
                    cmd.extend(["-vf".into(), "format=nv12,hwupload".into()]);
                }
            }
            #[cfg(target_os = "linux")]
            Capture::X11Grab => {
                let disp = target
                    .x11_display
                    .clone()
                    .or_else(|| std::env::var("DISPLAY").ok())
                    .unwrap_or_else(|| ":0".to_string());
                cmd.extend([
                    "-f".into(),
                    "x11grab".into(),
                    "-framerate".into(),
                    fps.to_string(),
                    "-draw_mouse".into(),
                    "1".into(),
                ]);
                let input = if let Some((x, y, w, h)) = target.rect {
                    if w > 0 && h > 0 {
                        cmd.extend(["-video_size".into(), format!("{w}x{h}")]);
                        format!("{disp}+{x},{y}")
                    } else {
                        disp
                    }
                } else {
                    disp
                };
                cmd.extend([
                    "-i".into(),
                    input,
                    "-vf".into(),
                    format!("{fit},{fmt_tail}"),
                ]);
            }
            #[cfg(target_os = "linux")]
            Capture::KmsGrab => {
                cmd.extend([
                    "-f".into(),
                    "kmsgrab".into(),
                    "-framerate".into(),
                    fps.to_string(),
                    "-i".into(),
                    "-".into(),
                    "-vf".into(),
                    format!("hwdownload,format=bgr0,{fit},{fmt_tail}"),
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
    target: &CaptureTarget,
) -> (bool, String) {
    // For PipeWire on Linux, probe the encoder using test_source so we don't
    // open a second PipeWire consumer during probing.
    #[cfg(target_os = "linux")]
    let probe_test = test_source || capture == Capture::PipeWire;
    #[cfg(not(target_os = "linux"))]
    let probe_test = test_source;

    let args = encoder_command(ffmpeg, probe_test, fps, 20, target, 1, 6, enc, capture, "null");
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
    target: &CaptureTarget,
    want_encoder: Option<Encoder>,
    want_capture: Option<Capture>,
    mut log: impl FnMut(String),
) -> Vec<(Capture, Encoder)> {
    let encoders: Vec<Encoder> = want_encoder.map(|e| vec![e]).unwrap_or_else(|| ENCODERS.to_vec());
    let captures: Vec<Capture> = if test_source {
        vec![Capture::Test]
    } else if let Some(c) = want_capture {
        vec![c]
    } else {
        #[cfg(target_os = "linux")]
        {
            if target.pipewire_node.is_some() && find_gst_launch().is_some() {
                vec![Capture::PipeWire, Capture::X11Grab]
            } else {
                CAPTURES.to_vec()
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            CAPTURES.to_vec()
        }
    };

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
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annexb::{is_idr, AccessUnitSplitter};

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
        let target = CaptureTarget::default();
        let args = encoder_command(
            &ffmpeg,
            true,
            60,
            20,
            &target,
            1,
            12,
            Encoder::Libx264,
            Capture::Test,
            out.to_str().unwrap(),
        );
        let mut cmd = Command::new(&args[0]);
        cmd.args(&args[1..]).envs(crate::paths::bundled_env());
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
