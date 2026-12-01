//! The streaming session: screen capture -> H.264 -> Eyepiece over TCP.
//!
//! One connection to the goggles per (capture, encoder) pair. Video is read
//! from ffmpeg.exe's stdout, split into Annex-B access units, and sent over the
//! adb-forwarded TCP socket; head pose and frame stats come back on the same
//! socket.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use log::{info, warn};

use crate::annexb::{is_idr, AccessUnitSplitter};
use crate::encoder::{self, Capture, CaptureTarget, Encoder};
use crate::ep::{self, Pose};
use crate::opentrack::OpentrackForwarder;

const CONNECTING_SPLASH_H264: &[u8] = include_bytes!("../packaging/splash/connecting.h264");

#[derive(Debug, thiserror::Error)]
pub enum StreamError {
    #[error("the goggles stopped answering ({0})")]
    GogglesLost(String),
    #[error("{0}")]
    Stream(String),
    #[error("{0}")]
    Ffmpeg(String),
}

/// Live telemetry snapshot exposed to the GUI / CLI.
#[derive(Debug, Clone, Default)]
pub struct LiveStats {
    pub capture: String,
    pub encoder: String,
    pub target_fps: u16,
    pub fps: f64,
    pub mbit: f64,
    pub keys: u64,
    pub shown: u64,
    pub dropped: u64,
    pub decode_us: u64,
}

impl LiveStats {
    pub fn format_line(&self) -> String {
        format!(
            "send {:5.1} fps avg | {:5.1} Mbit/s | keys {} | shown {} dropped {} decode {}us",
            self.fps, self.mbit, self.keys, self.shown, self.dropped, self.decode_us
        )
    }
}

/// Shared counters written by the reader thread, read by the sender.
pub struct Stats {
    pub shown: AtomicU64,
    pub dropped: AtomicU64,
    pub decode_us: AtomicU64,
    pub lost: AtomicBool,
    pub pose: Mutex<Option<Pose>>,
}

impl Stats {
    fn new() -> Self {
        Stats {
            shown: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            decode_us: AtomicU64::new(0),
            lost: AtomicBool::new(false),
            pose: Mutex::new(None),
        }
    }
}

pub struct StreamConfig {
    pub host: String,
    pub port: u16,
    pub source_test: bool,
    pub target: CaptureTarget,
    pub fps: u16,
    pub mbit: u32,
    pub keyframe_seconds: u16,
    pub frames: u32,
    pub headtrack: bool,
    pub opentrack_port: u16,
    pub blind_seconds: f64,
    pub ffmpeg: Option<String>,
    pub encoder: Option<Encoder>,
    pub capture: Option<Capture>,
}

#[derive(Debug, Default)]
pub struct Totals {
    pub sent: u64,
    pub shown: u64,
    pub sessions: u32,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum SessionReason {
    Stopped,
    Ended,
    Lost,
    Blind,
}

struct SessionResult {
    reason: SessionReason,
    shown: u64,
    sent: u64,
    err: String,
}

fn reader_loop(
    mut sock: TcpStream,
    stats: Arc<Stats>,
    opentrack: Arc<OpentrackForwarder>,
    stop: Arc<AtomicBool>,
) {
    let mut rd = ep::Reader::new();
    let mut buf = vec![0u8; 65536];
    while !stop.load(Ordering::Relaxed) {
        match sock.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if let Ok(msgs) = rd.feed(&buf[..n]) {
                    for (mtype, _flags, payload) in msgs {
                        match mtype {
                            ep::EP_POSE => {
                                if let Some(p) = ep::parse_pose(&payload) {
                                    opentrack.send(&p);
                                    *stats.pose.lock().unwrap() = Some(p);
                                }
                            }
                            ep::EP_FRAME => {
                                if let Some(fr) = ep::parse_frame(&payload) {
                                    stats.shown.fetch_add(1, Ordering::Relaxed);
                                    stats.dropped.store(fr.dropped as u64, Ordering::Relaxed);
                                    stats.decode_us.store(fr.decode_us as u64, Ordering::Relaxed);
                                }
                            }
                            ep::EP_INFO => {
                                let _ = ep::parse_info(&payload);
                            }
                            ep::EP_LOG => {
                                info!("[goggles] {}", String::from_utf8_lossy(&payload).trim_end());
                            }
                            _ => {}
                        }
                    }
                }
            }
            Err(e)
                if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(_) => break,
        }
    }
    stats.lost.store(true, Ordering::Relaxed);
    stop.store(true, Ordering::Relaxed);
}

#[allow(clippy::too_many_arguments)]
fn session(
    cfg: &StreamConfig,
    cmd: &[String],
    #[cfg(target_os = "linux")] gst_cmd: Option<(&[String], bool)>,
    capture_label: &str,
    encoder_label: &str,
    fps: u16,
    user_stop: &Arc<AtomicBool>,
    on_picture: &mut impl FnMut(&str, &str, u16, u64),
    on_stats: &mut impl FnMut(LiveStats),
) -> Result<SessionResult, StreamError> {
    if user_stop.load(Ordering::Relaxed) {
        return Ok(SessionResult {
            reason: SessionReason::Stopped,
            shown: 0,
            sent: 0,
            err: String::new(),
        });
    }

    let mut sock = TcpStream::connect((cfg.host.as_str(), cfg.port))
        .map_err(|e| StreamError::GogglesLost(format!("cannot reach the receiver in the goggles ({e})")))?;
    sock.set_nodelay(true).ok();
    sock.set_read_timeout(Some(Duration::from_millis(250))).ok();
    sock.write_all(&ep::stream_msg(encoder::WIDTH, encoder::HEIGHT, fps as u8, ep::EP_CODEC_H264))
        .map_err(|e| StreamError::GogglesLost(e.to_string()))?;
    if cfg.headtrack {
        sock.write_all(&ep::ctrl_msg(ep::EP_OP_HEADTRACK, Some(1)))
            .map_err(|e| StreamError::GogglesLost(e.to_string()))?;
    }
    // Immediately display the animated orange "Connecting" splash inside the goggles
    // while desktop capture & H.264 encoder warm up (VC8000D decodes on the first IDR).
    {
        let mut sp = AccessUnitSplitter::new(4 << 20);
        if let Ok(mut aus) = sp.feed(CONNECTING_SPLASH_H264) {
            aus.extend(sp.flush());
            for (i, au) in aus.iter().take(12).enumerate() {
                let _ = sock.write_all(&ep::video_msg(
                    au,
                    (i as u64) * 50_000,
                    is_idr(au),
                    ep::EP_CODEC_H264,
                ));
            }
        }
    }

    let opentrack = Arc::new(OpentrackForwarder::new(cfg.opentrack_port));
    let stats = Arc::new(Stats::new());
    let reader_stop = Arc::new(AtomicBool::new(false));
    let reader_sock = sock.try_clone().map_err(|e| StreamError::Stream(e.to_string()))?;
    let reader = std::thread::spawn({
        let stats = Arc::clone(&stats);
        let reader_stop = Arc::clone(&reader_stop);
        let opentrack = Arc::clone(&opentrack);
        move || reader_loop(reader_sock, stats, opentrack, reader_stop)
    });

    #[cfg(target_os = "linux")]
    let mut gst_child: Option<std::process::Child> = None;

    let mut command = Command::new(&cmd[0]);
    command
        .args(&cmd[1..])
        .envs(crate::paths::bundled_env())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::paths::hide_console(&mut command);

    #[cfg(target_os = "linux")]
    if let Some((gcmd, is_bundled)) = gst_cmd {
        use std::os::unix::process::CommandExt;
        let mut g = Command::new(&gcmd[0]);
        g.args(&gcmd[1..])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if is_bundled {
            g.envs(crate::paths::bundled_env());
        }
        if let Some(pw_fd) = cfg.target.pipewire_fd {
            // Clear FD_CLOEXEC in the child right before exec so pipewiresrc can use fd=<pw_fd>.
            unsafe {
                g.pre_exec(move || {
                    let flags = libc::fcntl(pw_fd, libc::F_GETFD);
                    if flags >= 0 {
                        libc::fcntl(pw_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
                    }
                    Ok(())
                });
            }
        }
        let mut spawned = g
            .spawn()
            .map_err(|e| StreamError::Stream(format!("gst-launch-1.0: {e}")))?;
        if let Some(gout) = spawned.stdout.take() {
            command.stdin(Stdio::from(gout));
        }
        gst_child = Some(spawned);
    }

    let mut child = command
        .spawn()
        .map_err(|e| StreamError::Stream(e.to_string()))?;
    let mut stdout = child.stdout.take().expect("stdout piped");

    // Watchdog thread so user_stop unblocks stdout.read() promptly by killing ffmpeg.
    let child_killed = Arc::new(AtomicBool::new(false));
    let mut splitter = AccessUnitSplitter::new(4 << 20);
    let t0 = Instant::now();
    let mut last = t0;
    let mut confirmed = false;
    let mut sent = 0u64;
    let mut keys = 0u64;
    let mut bytes_since_last = 0u64;
    let mut result = SessionResult {
        reason: SessionReason::Ended,
        shown: 0,
        sent: 0,
        err: String::new(),
    };

    // Spawn a lightweight watcher that kills the child + shuts down the socket if user_stop fires.
    let sock_for_watch = sock.try_clone().ok();
    let watcher_done = Arc::new(AtomicBool::new(false));
    let watcher = {
        let user_stop = Arc::clone(user_stop);
        let reader_stop = Arc::clone(&reader_stop);
        let watcher_done = Arc::clone(&watcher_done);
        let child_killed = Arc::clone(&child_killed);
        let child_id = child.id();
        #[cfg(target_os = "linux")]
        let gst_pid = gst_child.as_ref().map(|c| c.id());
        std::thread::spawn(move || {
            while !watcher_done.load(Ordering::Relaxed) {
                if user_stop.load(Ordering::Relaxed) {
                    reader_stop.store(true, Ordering::Relaxed);
                    if let Some(s) = &sock_for_watch {
                        let _ = s.shutdown(Shutdown::Both);
                    }
                    #[cfg(target_os = "windows")]
                    {
                        let mut kill_cmd = Command::new("taskkill");
                        kill_cmd.args(["/F", "/PID", &child_id.to_string()]);
                        crate::paths::hide_console(&mut kill_cmd);
                        let _ = kill_cmd.output();
                    }
                    #[cfg(not(target_os = "windows"))]
                    {
                        let _ = Command::new("kill")
                            .args(["-9", &child_id.to_string()])
                            .output();
                        if let Some(gpid) = gst_pid {
                            let _ = Command::new("kill")
                                .args(["-9", &gpid.to_string()])
                                .output();
                        }
                    }
                    child_killed.store(true, Ordering::Relaxed);
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    };

    let mut buf = vec![0u8; 65536];
    'outer: loop {
        if user_stop.load(Ordering::Relaxed) {
            result.reason = SessionReason::Stopped;
            break;
        }
        if reader_stop.load(Ordering::Relaxed) {
            break;
        }
        let n = match stdout.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => break,
        };
        if user_stop.load(Ordering::Relaxed) {
            result.reason = SessionReason::Stopped;
            break;
        }
        let aus = match splitter.feed(&buf[..n]) {
            Ok(a) => a,
            Err(e) => {
                result.err = e;
                break;
            }
        };
        for au in aus {
            let key = is_idr(&au);
            let pts = t0.elapsed().as_micros() as u64;
            if let Err(e) = sock.write_all(&ep::video_msg(&au, pts, key, ep::EP_CODEC_H264)) {
                stats.lost.store(true, Ordering::Relaxed);
                result.err = e.to_string();
                break 'outer;
            }
            sent += 1;
            keys += u64::from(key);
            bytes_since_last += au.len() as u64;
        }
        let now = Instant::now();
        let shown = stats.shown.load(Ordering::Relaxed);
        if !confirmed && shown >= 30 {
            confirmed = true;
            on_picture(capture_label, encoder_label, fps, shown);
        }
        if !confirmed
            && now.duration_since(t0).as_secs_f64() > cfg.blind_seconds
            && sent > u64::from(fps) * 3
        {
            result.reason = SessionReason::Blind;
            break;
        }
        if now.duration_since(last) >= Duration::from_secs(1) {
            let dt = now.duration_since(last).as_secs_f64().max(1e-6);
            let elapsed = now.duration_since(t0).as_secs_f64().max(1e-6);
            let snapshot = LiveStats {
                capture: capture_label.to_string(),
                encoder: encoder_label.to_string(),
                target_fps: fps,
                fps: sent as f64 / elapsed,
                mbit: bytes_since_last as f64 * 8.0 / dt / 1e6,
                keys,
                shown,
                dropped: stats.dropped.load(Ordering::Relaxed),
                decode_us: stats.decode_us.load(Ordering::Relaxed),
            };
            on_stats(snapshot);
            bytes_since_last = 0;
            last = now;
        }
    }

    watcher_done.store(true, Ordering::Relaxed);
    let _ = watcher.join();

    if !child_killed.load(Ordering::Relaxed) {
        let _ = child.kill();
    }
    let _ = child.wait();
    #[cfg(target_os = "linux")]
    if let Some(mut gc) = gst_child {
        let _ = gc.kill();
        let _ = gc.wait();
        if !user_stop.load(Ordering::Relaxed) {
            if let Some(mut gerr) = gc.stderr.take() {
                let mut e = String::new();
                let _ = gerr.read_to_string(&mut e);
                let trimmed = e.trim();
                if !trimmed.is_empty() {
                    warn!("gst-launch-1.0 stderr: {trimmed}");
                }
            }
        }
    }
    if !user_stop.load(Ordering::Relaxed) {
        if let Some(mut err) = child.stderr.take() {
            let mut e = String::new();
            let _ = err.read_to_string(&mut e);
            let tail: String = e
                .trim_end()
                .chars()
                .rev()
                .take(800)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            if !tail.is_empty() {
                warn!("capture process stderr: {tail}");
                result.err = format!("{} {}", result.err, tail).trim().to_string();
            }
        }
    }
    reader_stop.store(true, Ordering::Relaxed);
    let _ = sock.shutdown(Shutdown::Both);
    let _ = reader.join();

    result.shown = stats.shown.load(Ordering::Relaxed);
    result.sent = sent;
    if user_stop.load(Ordering::Relaxed) {
        result.reason = SessionReason::Stopped;
    } else if stats.lost.load(Ordering::Relaxed) && result.reason != SessionReason::Blind {
        result.reason = SessionReason::Lost;
    }
    Ok(result)
}

pub fn run(
    cfg: &StreamConfig,
    stop: &Arc<AtomicBool>,
    mut on_picture: impl FnMut(&str, &str, u16, u64),
    mut on_stats: impl FnMut(LiveStats),
) -> Result<Totals, StreamError> {
    let ffmpeg = encoder::find_ffmpeg(cfg.ffmpeg.as_deref()).map_err(StreamError::Ffmpeg)?;
    info!("Choosing how to grab and encode the screen on this PC...");
    let pipelines = encoder::working_pipelines(
        &ffmpeg,
        cfg.source_test,
        &cfg.target,
        cfg.encoder,
        cfg.capture,
        |l| info!("{l}"),
    );
    let mut totals = Totals::default();
    let mut tried = Vec::new();
    for (capture, enc) in pipelines {
        if stop.load(Ordering::Relaxed) {
            return Ok(totals);
        }
        let fps = if cfg.fps > 0 { cfg.fps } else { enc.fps() };
        tried.push(format!("{}+{}", capture.label(), enc.ffmpeg_name()));
        info!(
            "Streaming with {} ({}), {} frames per second.",
            enc.label(),
            capture.label(),
            fps
        );
        let mut quick_fails = 0;
        let cmd = encoder::encoder_command(
            &ffmpeg,
            cfg.source_test,
            fps,
            cfg.mbit,
            &cfg.target,
            cfg.keyframe_seconds,
            cfg.frames,
            enc,
            capture,
            "pipe:1",
        );
        #[cfg(target_os = "linux")]
        let gst_cmd: Option<(Vec<String>, bool)> = if !cfg.source_test && capture == Capture::PipeWire {
            match (encoder::find_gst_launch(), cfg.target.pipewire_node) {
                (Some((gst, is_bundled)), Some(node_id)) => Some((
                    encoder::gst_pipewire_command(&gst, node_id, cfg.target.pipewire_fd, fps),
                    is_bundled,
                )),
                _ => None,
            }
        } else {
            None
        };
        loop {
            let r = session(
                cfg,
                &cmd,
                #[cfg(target_os = "linux")]
                gst_cmd.as_ref().map(|(c, b)| (c.as_slice(), *b)),
                capture.label(),
                enc.label(),
                fps,
                stop,
                &mut on_picture,
                &mut on_stats,
            )?;
            totals.sent += r.sent;
            totals.shown += r.shown;
            totals.sessions += 1;
            if r.reason == SessionReason::Stopped || cfg.frames > 0 {
                return Ok(totals);
            }
            match r.reason {
                SessionReason::Stopped => return Ok(totals),
                SessionReason::Lost => return Err(StreamError::GogglesLost(r.err)),
                SessionReason::Blind => {
                    info!(
                        "The goggles received {} frames but showed none with this encoder - trying the next one.",
                        r.sent
                    );
                    break;
                }
                SessionReason::Ended => {
                    if r.shown >= 30 {
                        quick_fails = 0;
                        info!("Screen capture stopped ({}). Starting it again...", r.err);
                    } else {
                        quick_fails += 1;
                        info!("Capture ended after {} frames ({}).", r.sent, r.err);
                        if quick_fails >= 3 {
                            break;
                        }
                    }
                }
            }
            for _ in 0..10 {
                if stop.load(Ordering::Relaxed) {
                    return Ok(totals);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    if stop.load(Ordering::Relaxed) {
        return Ok(totals);
    }
    Err(StreamError::Stream(format!(
        "could not get a picture into the goggles with any encoder (tried: {})",
        if tried.is_empty() {
            "none worked on this PC".to_string()
        } else {
            tried.join(", ")
        }
    )))
}
