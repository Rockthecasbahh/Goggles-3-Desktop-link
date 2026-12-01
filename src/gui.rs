//! Glassmorphic Goggles-style HUD GUI (egui/eframe) for Goggles Link.
//!
//! Layout & design language:
//! - Full-bleed timed photographic slideshow backdrop (4 Pixabay scenic photos
//!   with smooth crossfade and small bottom-right author credits).
//! - Left vertical icon rail (Status / Display / Transmission / Settings) with
//!   active warm-amber highlight on a darker translucent plate.
//! - Responsive semi-transparent frosted-dark main panel with vertical-stack
//!   item cards inside a vertical ScrollArea so controls never overlap at any
//!   window size.
//! - Floating bottom-right status card + quick link status pill.
//! - Minimize-to-tray support on Linux (StatusNotifierItem) and Windows (notification area).
//! - 100% original procedural vector icons; no DJI logos or copyrighted assets.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, Margin, Pos2, Rect, RichText, Stroke, TextureHandle,
    TextureOptions, Vec2, ViewportCommand,
};

use crate::tray::TrayHandle;
#[cfg(target_os = "windows")]
use crate::virtual_display::is_virtual_driver_disabled;
use crate::virtual_display::{enumerate_monitors, is_virtual_driver_installed, MonitorInfo};
#[cfg(target_os = "windows")]
use crate::winpnp;
use crate::{live_stats, run_with_stop, set_live_stats, set_status, status, Cli, Status};

// ── Glassmorphism & Aviation Palette (4px spacing grid) ──────────────────────
const GLASS_PANEL: Color32 = Color32::from_rgba_premultiplied(28, 32, 40, 182);
const GLASS_ITEM: Color32 = Color32::from_rgba_premultiplied(18, 22, 30, 150);
const GLASS_ROW_ACTIVE: Color32 = Color32::from_rgba_premultiplied(12, 14, 18, 212);
const GLASS_ROW_HOVER: Color32 = Color32::from_rgba_premultiplied(24, 29, 38, 185);
const GLASS_BORDER: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 72);
const GLASS_SUB_BORDER: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 36);
const GLASS_DIVIDER: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 42);

const GOLD_ACCENT: Color32 = Color32::from_rgb(255, 193, 7);
const GREEN_OK: Color32 = Color32::from_rgb(46, 213, 115);
const RED_ALERT: Color32 = Color32::from_rgb(235, 68, 54);
const TEXT_WHITE: Color32 = Color32::from_rgb(245, 247, 250);
const TEXT_SOFT: Color32 = Color32::from_rgb(200, 208, 218);
const TEXT_MUTED: Color32 = Color32::from_rgb(155, 165, 178);

// ── Embedded Slideshow Backgrounds (Pixabay, with author credits) ────────────
struct SlideSpec {
    bytes: &'static [u8],
    credit: &'static str,
}

const SLIDES: &[SlideSpec] = &[
    SlideSpec {
        bytes: include_bytes!("../packaging/backgrounds/bg1_surf.jpg"),
        credit: "Photo by Kiril Dobrev · Pixabay",
    },
    SlideSpec {
        bytes: include_bytes!("../packaging/backgrounds/bg2_island.jpg"),
        credit: "Photo by Roberto Lee Cortes (Lenzatic) · Pixabay",
    },
    SlideSpec {
        bytes: include_bytes!("../packaging/backgrounds/bg3_tropez.jpg"),
        credit: "Photo by LAL23 · Pixabay",
    },
    SlideSpec {
        bytes: include_bytes!("../packaging/backgrounds/bg4_autumn.jpg"),
        credit: "Photo by Yunuscan Zeybek · Pixabay",
    },
];

const SLIDE_HOLD_SECS: f32 = 9.0;
const SLIDE_FADE_SECS: f32 = 1.4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavTab {
    Status,
    Display,
    Transmission,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DisplayMode {
    Mirror,
    Extend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EncoderChoice {
    Auto,
    Nvenc,
    #[cfg(target_os = "windows")]
    Amf,
    #[cfg(target_os = "linux")]
    Vaapi,
    Qsv,
    Libx264,
}

impl EncoderChoice {
    fn label(self) -> &'static str {
        match self {
            Self::Auto => "Automatic (GPU Preferred)",
            Self::Nvenc => "NVIDIA NVENC (100 fps)",
            #[cfg(target_os = "windows")]
            Self::Amf => "AMD AMF (100 fps)",
            #[cfg(target_os = "linux")]
            Self::Vaapi => "VA-API GPU (100 fps)",
            Self::Qsv => "Intel Quick Sync (100 fps)",
            Self::Libx264 => "CPU Software x264 (60 fps)",
        }
    }

    fn as_arg(self) -> Option<String> {
        match self {
            Self::Auto => None,
            Self::Nvenc => Some("nvenc".to_string()),
            #[cfg(target_os = "windows")]
            Self::Amf => Some("amf".to_string()),
            #[cfg(target_os = "linux")]
            Self::Vaapi => Some("vaapi".to_string()),
            Self::Qsv => Some("qsv".to_string()),
            Self::Libx264 => Some("libx264".to_string()),
        }
    }

    fn from_opt(s: Option<&str>) -> Self {
        match s.map(|v| v.to_ascii_lowercase()).as_deref() {
            Some("nvenc" | "h264_nvenc") => Self::Nvenc,
            #[cfg(target_os = "windows")]
            Some("amf" | "h264_amf") => Self::Amf,
            #[cfg(target_os = "linux")]
            Some("vaapi" | "h264_vaapi") => Self::Vaapi,
            Some("qsv" | "h264_qsv") => Self::Qsv,
            Some("libx264" | "x264" | "cpu") => Self::Libx264,
            _ => Self::Auto,
        }
    }

    fn all() -> &'static [Self] {
        #[cfg(target_os = "windows")]
        {
            &[Self::Auto, Self::Nvenc, Self::Amf, Self::Qsv, Self::Libx264]
        }
        #[cfg(target_os = "linux")]
        {
            &[Self::Auto, Self::Nvenc, Self::Qsv, Self::Vaapi, Self::Libx264]
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UsbBadge {
    Absent,
    StockReady,
    #[allow(dead_code)]
    StockNeedsDriver,
    AdbReady,
    #[allow(dead_code)]
    AdbNeedsDriver,
}

impl UsbBadge {
    fn detect() -> Self {
        #[cfg(target_os = "windows")]
        {
            let nodes = winpnp::list_goggles_nodes();
            if nodes.is_empty() {
                return Self::Absent;
            }
            if winpnp::is_adb_mode(&nodes) {
                if winpnp::adb_node_needing_driver(&nodes).is_some() {
                    Self::AdbNeedsDriver
                } else {
                    Self::AdbReady
                }
            } else if winpnp::duml_node_needing_driver(&nodes).is_some() {
                Self::StockNeedsDriver
            } else {
                Self::StockReady
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            match crate::usb::Goggles::open() {
                Ok(g) if g.adb_mode => Self::AdbReady,
                Ok(_) => Self::StockReady,
                Err(_) => Self::Absent,
            }
        }
    }
}

pub struct GuiApp {
    base_cli: Cli,
    tab: NavTab,
    mode: DisplayMode,
    monitors: Vec<MonitorInfo>,
    selected_monitor: usize,
    vdd_installed: bool,
    vdd_disabled: bool,
    usb_badge: UsbBadge,
    last_usb_poll: Instant,
    headtrack: bool,
    mbit: u32,
    fps_choice: u16,
    encoder_choice: EncoderChoice,
    stop_flag: Option<Arc<AtomicBool>>,
    worker: Option<JoinHandle<()>>,
    slide_textures: Vec<TextureHandle>,
    slideshow_start: Instant,
    hidden_to_tray: bool,
    was_minimized: bool,
    tray: TrayHandle,
}

impl GuiApp {
    fn new(ctx: &egui::Context, cli: Cli) -> Self {
        let monitors = enumerate_monitors();
        let selected_monitor = if cli.monitor < monitors.len() {
            cli.monitor
        } else {
            0
        };
        let mode = if cli.extend {
            DisplayMode::Extend
        } else {
            DisplayMode::Mirror
        };
        let encoder_choice = EncoderChoice::from_opt(cli.encoder.as_deref());
        let headtrack = cli.headtrack;
        let mbit = cli.mbit;
        let fps_choice = cli.fps;

        let slide_textures = load_slide_textures(ctx);
        let tray = crate::tray::spawn(ctx.clone());
        #[cfg(target_os = "windows")]
        let vdd_disabled = is_virtual_driver_disabled();
        #[cfg(not(target_os = "windows"))]
        let vdd_disabled = false;

        GuiApp {
            base_cli: cli,
            tab: NavTab::Status,
            mode,
            monitors,
            selected_monitor,
            vdd_installed: is_virtual_driver_installed(),
            vdd_disabled,
            usb_badge: UsbBadge::detect(),
            last_usb_poll: Instant::now(),
            headtrack,
            mbit,
            fps_choice,
            encoder_choice,
            stop_flag: None,
            worker: None,
            slide_textures,
            slideshow_start: Instant::now(),
            hidden_to_tray: false,
            was_minimized: false,
            tray,
        }
    }

    fn refresh_monitors(&mut self) {
        self.monitors = enumerate_monitors();
        self.vdd_installed = is_virtual_driver_installed();
        #[cfg(target_os = "windows")]
        {
            self.vdd_disabled = is_virtual_driver_disabled();
        }
        if self.selected_monitor >= self.monitors.len() {
            self.selected_monitor = 0;
        }
    }

    fn is_active(&self) -> bool {
        matches!(
            status(),
            Status::PreparingDisplay
                | Status::InstallingDriver
                | Status::WaitingForGoggles
                | Status::Deploying
                | Status::Streaming(_)
                | Status::Reconnecting(_)
        )
    }

    fn poll_worker(&mut self) {
        if let Some(handle) = &self.worker {
            if handle.is_finished() {
                if let Some(h) = self.worker.take() {
                    let _ = h.join();
                }
                self.stop_flag = None;
            }
        }
    }

    fn connect(&mut self) {
        self.poll_worker();
        if self.worker.is_some() {
            return;
        }
        let mut cli = self.base_cli.clone();
        cli.extend = self.mode == DisplayMode::Extend;
        cli.monitor = self.selected_monitor;
        cli.headtrack = self.headtrack;
        cli.mbit = self.mbit;
        cli.fps = self.fps_choice;
        cli.encoder = self.encoder_choice.as_arg();

        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        set_live_stats(None);
        #[cfg(target_os = "windows")]
        set_status(Status::WaitingForGoggles);
        #[cfg(not(target_os = "windows"))]
        set_status(if cli.extend {
            Status::PreparingDisplay
        } else {
            Status::WaitingForGoggles
        });

        let handle = std::thread::spawn(move || {
            let res = run_with_stop(cli, Arc::clone(&worker_stop));
            set_live_stats(None);
            match res {
                Ok(()) => {
                    if worker_stop.load(Ordering::Relaxed) {
                        set_status(Status::Idle);
                    } else {
                        set_status(Status::Done);
                    }
                }
                Err(e) => {
                    if worker_stop.load(Ordering::Relaxed) {
                        set_status(Status::Idle);
                    } else {
                        set_status(Status::Error(e));
                    }
                }
            }
        });
        self.stop_flag = Some(stop);
        self.worker = Some(handle);
    }

    fn disconnect(&mut self) {
        if let Some(stop) = &self.stop_flag {
            stop.store(true, Ordering::Relaxed);
        }
    }

    fn shutdown(&mut self) {
        self.disconnect();
        if let Some(handle) = self.worker.take() {
            let deadline = Instant::now() + Duration::from_secs(3);
            while !handle.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
        self.stop_flag = None;
    }

    fn handle_tray_events(&mut self, ctx: &egui::Context) {
        if self.tray.quit_requested.swap(false, Ordering::Relaxed) {
            self.shutdown();
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        if self.tray.show_requested.swap(false, Ordering::Relaxed) {
            self.hidden_to_tray = false;
            self.was_minimized = true;
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            return;
        }
        let minimized = ctx.input(|i| i.viewport().minimized == Some(true));
        if !minimized {
            self.was_minimized = false;
        } else if !self.was_minimized && !self.hidden_to_tray && self.tray.is_available() {
            self.was_minimized = true;
            self.hidden_to_tray = true;
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
    }

    /// Paint the timed crossfading Pixabay slideshow across the full window rect,
    /// returning the current photo's author credit string.
    fn paint_slideshow_backdrop(&self, painter: &egui::Painter, rect: Rect) -> &'static str {
        if self.slide_textures.is_empty() {
            painter.rect_filled(rect, 0.0, Color32::from_rgb(18, 22, 30));
            return "";
        }

        let n = self.slide_textures.len();
        let cycle = SLIDE_HOLD_SECS + SLIDE_FADE_SECS;
        let elapsed = self.slideshow_start.elapsed().as_secs_f32();
        let total = elapsed / cycle;
        let idx = (total.floor() as usize) % n;
        let next_idx = (idx + 1) % n;
        let in_slide = elapsed % cycle;

        paint_cover_image(painter, &self.slide_textures[idx], rect, Color32::WHITE);

        let credit_idx = if in_slide > SLIDE_HOLD_SECS && n > 1 {
            let t = ((in_slide - SLIDE_HOLD_SECS) / SLIDE_FADE_SECS).clamp(0.0, 1.0);
            let alpha = (t * 255.0).round() as u8;
            paint_cover_image(
                painter,
                &self.slide_textures[next_idx],
                rect,
                Color32::from_white_alpha(alpha),
            );
            if t > 0.5 { next_idx } else { idx }
        } else {
            idx
        };

        painter.rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(8, 12, 18, 78));
        SLIDES.get(credit_idx).map(|s| s.credit).unwrap_or("")
    }

    /// Left Vertical Navigation Rail (fixed 94px, clean icon + label stack).
    fn render_nav_rail(&mut self, ui: &mut egui::Ui, height: f32) {
        egui::Frame::NONE
            .fill(GLASS_PANEL)
            .stroke(Stroke::new(1.0, GLASS_BORDER))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(0, 8))
            .show(ui, |ui| {
                let inner_h = (height - 16.0).max(160.0);
                ui.set_min_size(Vec2::new(92.0, inner_h));
                ui.set_max_size(Vec2::new(92.0, inner_h));
                egui::ScrollArea::vertical()
                    .id_salt("nav_rail_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            for (tab, label) in [
                                (NavTab::Status, "Status"),
                                (NavTab::Display, "Display"),
                                (NavTab::Transmission, "Transmission"),
                                (NavTab::Settings, "Settings"),
                            ] {
                                let selected = self.tab == tab;
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(90.0, 74.0),
                                    egui::Sense::click(),
                                );
                                let hovered = resp.hovered();

                                if selected {
                                    ui.painter().rect_filled(rect, 0.0, GLASS_ROW_ACTIVE);
                                    let bar = Rect::from_min_max(
                                        rect.left_top(),
                                        Pos2::new(rect.left() + 3.0, rect.bottom()),
                                    );
                                    ui.painter().rect_filled(bar, 0.0, GOLD_ACCENT);
                                } else if hovered {
                                    ui.painter().rect_filled(rect, 0.0, GLASS_ROW_HOVER);
                                }

                                let col = if selected { GOLD_ACCENT } else { TEXT_WHITE };
                                let icon_center = Pos2::new(rect.center().x, rect.top() + 26.0);
                                paint_nav_icon(ui.painter(), tab, icon_center, col);

                                ui.painter().text(
                                    Pos2::new(rect.center().x, rect.bottom() - 16.0),
                                    egui::Align2::CENTER_CENTER,
                                    label,
                                    egui::FontId::proportional(12.0),
                                    col,
                                );

                                if resp.clicked() {
                                    self.tab = tab;
                                }
                            }
                        });
                    });
            });
    }

    /// Responsive Semi-Transparent Frosted Glass Main Panel with strict vertical stack & ScrollArea.
    fn render_main_panel(
        &mut self,
        ui: &mut egui::Ui,
        cur_status: &Status,
        active: bool,
        width: f32,
        height: f32,
    ) {
        let title = match self.tab {
            NavTab::Status => "Status",
            NavTab::Display => "Display",
            NavTab::Transmission => "Transmission",
            NavTab::Settings => "Settings",
        };

        egui::Frame::NONE
            .fill(GLASS_PANEL)
            .stroke(Stroke::new(1.0, GLASS_BORDER))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(14, 12))
            .show(ui, |ui| {
                let inner_w = (width - 28.0).max(200.0);
                let inner_h = (height - 24.0).max(160.0);
                ui.set_min_size(Vec2::new(inner_w, inner_h));
                ui.set_max_size(Vec2::new(inner_w, inner_h));
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);

                ui.vertical(|ui| {
                    ui.set_width(inner_w);
                    // Centered section title + subtle divider
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new(title).size(15.5).strong().color(TEXT_WHITE));
                    });
                    ui.add_space(6.0);
                    let div_rect = ui.allocate_space(Vec2::new(inner_w, 1.0)).1;
                    ui.painter().rect_filled(div_rect, 0.0, GLASS_DIVIDER);
                    ui.add_space(10.0);

                    // Vertical ScrollArea guarantees every card stacks top-to-bottom and scrolls cleanly
                    egui::ScrollArea::vertical()
                        .id_salt(("main_panel_scroll", title))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let content_w = ui.available_width();
                            ui.vertical(|ui| {
                                ui.set_width(content_w);
                                ui.spacing_mut().item_spacing.y = 8.0;
                                match self.tab {
                                    NavTab::Status => self.render_status_tab(ui, cur_status, active),
                                    NavTab::Display => self.render_display_tab(ui, active),
                                    NavTab::Transmission => self.render_transmission_tab(ui, active),
                                    NavTab::Settings => self.render_settings_tab(ui),
                                }
                            });
                        });
                });
            });
    }

    fn render_status_tab(&mut self, ui: &mut egui::Ui, cur_status: &Status, active: bool) {
        let can_connect = self.mode == DisplayMode::Mirror || self.vdd_installed;
        let disconnecting = self
            .stop_flag
            .as_ref()
            .map(|s| s.load(Ordering::Relaxed))
            .unwrap_or(false);

        // Card 1: Primary Video Link Toggle (gold-bordered active card)
        let mut link_on = active;
        glass_card(ui, true, |ui| {
            let label = if disconnecting {
                "Disconnecting Link..."
            } else if active {
                "Video Link Active"
            } else {
                "Start Goggles Link"
            };
            ui.label(RichText::new(label).size(14.0).strong().color(TEXT_WHITE));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if paint_pill_toggle(ui, &mut link_on, can_connect && !disconnecting) {
                    if link_on {
                        self.connect();
                    } else {
                        self.disconnect();
                    }
                }
                ui.add_space(8.0);
                let sub = if active {
                    "Streaming enabled — toggle off to stop"
                } else {
                    "Toggle on to connect over USB-C"
                };
                ui.label(RichText::new(sub).size(12.0).color(TEXT_SOFT));
            });
        });

        // Card 2: Headset USB & Display Mode summary (clean vertical layout)
        glass_card(ui, false, |ui| {
            ui.label(RichText::new("HEADSET USB").size(10.5).strong().monospace().color(TEXT_MUTED));
            let (usb_text, usb_col) = match self.usb_badge {
                UsbBadge::AdbReady => ("Service Mode Ready (ADB)", GREEN_OK),
                UsbBadge::StockReady => ("Goggles 3 Connected (USB-C)", GREEN_OK),
                UsbBadge::StockNeedsDriver | UsbBadge::AdbNeedsDriver => {
                    #[cfg(target_os = "windows")]
                    {
                        ("WinUSB Driver Required (auto-binds on Start)", GOLD_ACCENT)
                    }
                    #[cfg(not(target_os = "windows"))]
                    {
                        ("USB Driver Required", GOLD_ACCENT)
                    }
                }
                UsbBadge::Absent => ("Not Detected — Check USB-C Cable", TEXT_MUTED),
            };
            ui.label(RichText::new(usb_text).size(13.5).strong().color(usb_col));

            ui.add_space(6.0);
            ui.label(RichText::new("ACTIVE DISPLAY MODE").size(10.5).strong().monospace().color(TEXT_MUTED));
            let mode_label = match self.mode {
                DisplayMode::Mirror => "Mirror Screen",
                DisplayMode::Extend => "Extend Screen",
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(mode_label).size(13.5).color(GOLD_ACCENT));
                ui.add_space(8.0);
                if ui.small_button("Change ›").clicked() {
                    self.tab = NavTab::Display;
                }
            });
        });

        // Card 3: Live Telemetry / Progress / Error
        match cur_status {
            Status::Streaming(pipe) => {
                let st = live_stats().unwrap_or_default();
                let decode_ms = st.decode_us as f64 / 1000.0;
                glass_card(ui, false, |ui| {
                    ui.label(RichText::new("LIVE TELEMETRY").size(10.5).strong().monospace().color(GREEN_OK));
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "Frame Rate:  {:.1} / {} fps",
                            st.fps,
                            st.target_fps.max(60)
                        ))
                        .size(13.0)
                        .monospace()
                        .color(GREEN_OK),
                    );
                    ui.label(
                        RichText::new(format!("Bitrate:     {:.1} Mbit/s", st.mbit))
                            .size(13.0)
                            .monospace()
                            .color(TEXT_WHITE),
                    );
                    ui.label(
                        RichText::new(format!("Decode:      {:.1} ms", decode_ms))
                            .size(13.0)
                            .monospace()
                            .color(TEXT_WHITE),
                    );
                    ui.label(
                        RichText::new(format!("Frames:      {} shown ({} dropped)", st.shown, st.dropped))
                            .size(12.5)
                            .monospace()
                            .color(if st.dropped == 0 { GREEN_OK } else { GOLD_ACCENT }),
                    );
                    ui.add_space(4.0);
                    ui.label(RichText::new(pipe).size(11.5).monospace().color(TEXT_MUTED));
                });
            }
            Status::PreparingDisplay
            | Status::InstallingDriver
            | Status::WaitingForGoggles
            | Status::Deploying
            | Status::Reconnecting(_) => {
                let msg = match cur_status {
                    Status::PreparingDisplay => {
                        #[cfg(target_os = "windows")]
                        {
                            "Activating 1920×1080 @ 100 Hz virtual extended display..."
                        }
                        #[cfg(not(target_os = "windows"))]
                        {
                            "Opening screen capture / virtual display..."
                        }
                    }
                    Status::InstallingDriver => {
                        #[cfg(target_os = "windows")]
                        {
                            "Binding Windows WinUSB driver (accept UAC prompt)..."
                        }
                        #[cfg(not(target_os = "windows"))]
                        {
                            "Binding USB driver..."
                        }
                    }
                    Status::WaitingForGoggles => "Waiting for Goggles 3 over USB-C...",
                    Status::Deploying => "Deploying on-goggles receiver & starting stream...",
                    Status::Reconnecting(reason) => reason.as_str(),
                    _ => "",
                };
                glass_card(ui, false, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.add_space(6.0);
                        ui.label(RichText::new(msg).size(13.0).color(GOLD_ACCENT));
                    });
                });
            }
            Status::Error(err) => {
                egui::Frame::NONE
                    .fill(Color32::from_rgba_premultiplied(80, 20, 20, 200))
                    .stroke(Stroke::new(1.0, RED_ALERT))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new("LINK ERROR").size(11.0).strong().monospace().color(RED_ALERT));
                        ui.add_space(2.0);
                        ui.label(RichText::new(err).size(12.5).color(TEXT_WHITE));
                    });
            }
            Status::Idle | Status::Done => {
                glass_card(ui, false, |ui| {
                    let hint = if matches!(cur_status, Status::Done) {
                        "Session ended cleanly. Toggle Start Goggles Link to reconnect."
                    } else {
                        "Connect Goggles 3 via USB-C and toggle Start Goggles Link above."
                    };
                    ui.label(RichText::new(hint).size(12.5).color(TEXT_SOFT));
                });
            }
        }
    }

    fn render_display_tab(&mut self, ui: &mut egui::Ui, active: bool) {
        ui.add_enabled_ui(!active, |ui| {
            // Card 1: Display Mode Selection (clean vertical stack)
            glass_card(ui, self.mode == DisplayMode::Mirror, |ui| {
                ui.label(RichText::new("Mirror Screen").size(14.0).strong().color(TEXT_WHITE));
                ui.label(
                    RichText::new("Stream an existing desktop monitor directly into the goggles.")
                        .size(12.0)
                        .color(TEXT_SOFT),
                );
                ui.add_space(4.0);
                if ui
                    .selectable_label(
                        self.mode == DisplayMode::Mirror,
                        RichText::new(if self.mode == DisplayMode::Mirror {
                            "● Selected"
                        } else {
                            "Select Mirror Screen"
                        })
                        .color(if self.mode == DisplayMode::Mirror {
                            GOLD_ACCENT
                        } else {
                            TEXT_WHITE
                        }),
                    )
                    .clicked()
                {
                    self.mode = DisplayMode::Mirror;
                }
            });

            glass_card(ui, self.mode == DisplayMode::Extend, |ui| {
                ui.label(RichText::new("Extend Screen").size(14.0).strong().color(TEXT_WHITE));
                ui.label(
                    RichText::new("Create a second virtual monitor in your desktop so you can drag windows into the goggles.")
                        .size(12.0)
                        .color(TEXT_SOFT),
                );
                #[cfg(target_os = "linux")]
                if self.vdd_installed {
                    ui.label(
                        RichText::new(format!("Backend: {}", crate::virtual_display::backend_summary()))
                            .size(11.0)
                            .monospace()
                            .color(TEXT_MUTED),
                    );
                }
                #[cfg(target_os = "windows")]
                if self.vdd_installed {
                    ui.label(
                        RichText::new("Backend: MttVDD Virtual Display (1920×1080 @ 100 Hz)")
                            .size(11.0)
                            .monospace()
                            .color(TEXT_MUTED),
                    );
                }
                ui.add_space(4.0);
                if self.vdd_installed {
                    if ui
                        .selectable_label(
                            self.mode == DisplayMode::Extend,
                            RichText::new(if self.mode == DisplayMode::Extend {
                                "● Selected"
                            } else {
                                "Select Extend Screen"
                            })
                            .color(if self.mode == DisplayMode::Extend {
                                GOLD_ACCENT
                            } else {
                                TEXT_WHITE
                            }),
                        )
                        .clicked()
                    {
                        self.mode = DisplayMode::Extend;
                    }
                } else {
                    #[cfg(target_os = "windows")]
                    {
                        if self.vdd_disabled {
                            ui.label(
                                RichText::new(
                                    "Install via GogglesLink-Setup.exe once to enable automatic zero-prompt Extend Screen.",
                                )
                                .size(12.0)
                                .color(GOLD_ACCENT),
                            );
                        } else {
                            ui.label(
                                RichText::new("Virtual Display Driver not detected. Run GogglesLink-Setup.exe to enable Extend Screen.")
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                            );
                        }
                        if ui.small_button("↻ Refresh").on_hover_text("Re-check Virtual Display Driver status").clicked() {
                            self.refresh_monitors();
                        }
                    }
                    #[cfg(not(target_os = "windows"))]
                    ui.label(RichText::new("Virtual display unavailable on this system").size(12.0).color(TEXT_MUTED));
                }
            });

            // Card 2: Monitor Picker (only in Mirror mode)
            if self.mode == DisplayMode::Mirror {
                glass_card(ui, false, |ui| {
                    ui.label(RichText::new("SOURCE MONITOR").size(10.5).strong().monospace().color(TEXT_MUTED));
                    ui.add_space(4.0);
                    let combo_w = (ui.available_width() - 38.0).max(120.0);
                    ui.horizontal(|ui| {
                        let selected_label = self
                            .monitors
                            .get(self.selected_monitor)
                            .map(|m| m.label.as_str())
                            .unwrap_or("Primary Display");
                        egui::ComboBox::from_id_salt("monitor_picker")
                            .selected_text(selected_label)
                            .width(combo_w)
                            .show_ui(ui, |ui| {
                                for m in &self.monitors {
                                    ui.selectable_value(
                                        &mut self.selected_monitor,
                                        m.index,
                                        &m.label,
                                    );
                                }
                            });
                        if ui.button("↻").on_hover_text("Refresh displays").clicked() {
                            self.refresh_monitors();
                        }
                    });
                });
            }

            // Card 3: Head Tracking
            let mut ht = self.headtrack;
            glass_card(ui, false, |ui| {
                ui.label(RichText::new("Head Tracking (Opentrack)").size(13.5).strong().color(TEXT_WHITE));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if paint_pill_toggle(ui, &mut ht, !active) {
                        self.headtrack = ht;
                    }
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(format!("Forward IMU pose to UDP :{}", self.base_cli.opentrack_port))
                            .size(12.0)
                            .color(TEXT_SOFT),
                    );
                });
            });
        });
    }

    fn render_transmission_tab(&mut self, ui: &mut egui::Ui, active: bool) {
        ui.add_enabled_ui(!active, |ui| {
            // Card 1: Video Encoder
            glass_card(ui, true, |ui| {
                ui.label(RichText::new("VIDEO ENCODER").size(10.5).strong().monospace().color(TEXT_MUTED));
                ui.add_space(4.0);
                let combo_w = ui.available_width().max(140.0);
                egui::ComboBox::from_id_salt("enc_picker")
                    .selected_text(self.encoder_choice.label())
                    .width(combo_w)
                    .show_ui(ui, |ui| {
                        for &choice in EncoderChoice::all() {
                            ui.selectable_value(&mut self.encoder_choice, choice, choice.label());
                        }
                    });
            });

            // Card 2: Bitrate
            glass_card(ui, false, |ui| {
                ui.label(
                    RichText::new(format!("BITRATE — {} Mbit/s", self.mbit))
                        .size(10.5)
                        .strong()
                        .monospace()
                        .color(TEXT_MUTED),
                );
                ui.add_space(4.0);
                ui.spacing_mut().slider_width = (ui.available_width() - 80.0).max(120.0);
                ui.add(
                    egui::Slider::new(&mut self.mbit, 10..=80)
                        .suffix(" Mbps")
                        .clamping(egui::SliderClamping::Always),
                );
            });

            // Card 3: Target Frame Rate
            glass_card(ui, false, |ui| {
                ui.label(RichText::new("TARGET FRAME RATE").size(10.5).strong().monospace().color(TEXT_MUTED));
                ui.add_space(4.0);
                let combo_w = ui.available_width().max(140.0);
                egui::ComboBox::from_id_salt("fps_picker")
                    .selected_text(match self.fps_choice {
                        0 => "Automatic (100 GPU / 60 CPU)".to_string(),
                        n => format!("{n} fps"),
                    })
                    .width(combo_w)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.fps_choice, 0, "Automatic (100 GPU / 60 CPU)");
                        ui.selectable_value(&mut self.fps_choice, 100, "100 fps");
                        ui.selectable_value(&mut self.fps_choice, 90, "90 fps");
                        ui.selectable_value(&mut self.fps_choice, 60, "60 fps");
                    });
            });

            // Card 4: Output Stream Format
            glass_card(ui, false, |ui| {
                ui.label(RichText::new("OUTPUT STREAM").size(10.5).strong().monospace().color(TEXT_MUTED));
                ui.label(RichText::new("1920 × 1080 · H.264 Annex-B Low-Latency").size(13.0).monospace().color(TEXT_WHITE));
            });
        });
    }

    fn render_settings_tab(&mut self, ui: &mut egui::Ui) {
        glass_card(ui, false, |ui| {
            ui.label(RichText::new("OPENTRACK UDP PORT").size(10.5).strong().monospace().color(TEXT_MUTED));
            ui.label(
                RichText::new(format!("127.0.0.1:{}", self.base_cli.opentrack_port))
                    .size(13.5)
                    .monospace()
                    .color(TEXT_WHITE),
            );
        });

        glass_card(ui, false, |ui| {
            ui.label(RichText::new("WINDOW BEHAVIOR").size(10.5).strong().monospace().color(TEXT_MUTED));
            ui.label(
                RichText::new("Minimizing the window hides Goggles Link to the system tray. Click the tray icon to restore.")
                    .size(12.0)
                    .color(TEXT_SOFT),
            );
        });

        glass_card(ui, false, |ui| {
            ui.label(RichText::new("ABOUT").size(10.5).strong().monospace().color(TEXT_MUTED));
            ui.label(
                RichText::new(format!("Goggles Link v{} · AGPL-3.0-or-later", env!("CARGO_PKG_VERSION")))
                    .size(13.0)
                    .color(TEXT_WHITE),
            );
            ui.add_space(2.0);
            ui.label(
                RichText::new("Independent open-source desktop mirroring utility. Not affiliated with DJI.")
                    .size(11.5)
                    .color(TEXT_MUTED),
            );
        });
    }

    /// Floating bottom-right status pill & quick action card.
    fn render_floating_status_card(&mut self, ui: &mut egui::Ui, cur_status: &Status, active: bool) {
        let (badge_text, badge_col) = match cur_status {
            Status::Streaming(_) => ("Live Video Link", GREEN_OK),
            Status::Reconnecting(_) => ("Reconnecting...", GOLD_ACCENT),
            Status::Error(_) => ("Link Error", RED_ALERT),
            Status::PreparingDisplay
            | Status::InstallingDriver
            | Status::WaitingForGoggles
            | Status::Deploying => ("Connecting...", GOLD_ACCENT),
            _ => match self.usb_badge {
                UsbBadge::AdbReady | UsbBadge::StockReady => ("Goggles Ready", GREEN_OK),
                UsbBadge::StockNeedsDriver | UsbBadge::AdbNeedsDriver => ("Driver Setup", GOLD_ACCENT),
                UsbBadge::Absent => ("No Headset", RED_ALERT),
            },
        };

        ui.vertical(|ui| {
            egui::Frame::NONE
                .fill(GLASS_PANEL)
                .stroke(Stroke::new(1.0, GLASS_BORDER))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(176.0);
                    let mode_s = match self.mode {
                        DisplayMode::Mirror => "Mirror Screen",
                        DisplayMode::Extend => "Extend Screen",
                    };
                    ui.label(RichText::new("Goggles Link").size(13.0).strong().color(TEXT_WHITE));
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(format!("{mode_s} · {} Mbps", self.mbit))
                            .size(11.5)
                            .color(TEXT_SOFT),
                    );
                    if let Some(st) = live_stats() {
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(format!("{:.0} fps · {:.1} Mbps", st.fps, st.mbit))
                                .size(11.5)
                                .monospace()
                                .color(GREEN_OK),
                        );
                    }
                });

            ui.add_space(8.0);

            let can_connect = self.mode == DisplayMode::Mirror || self.vdd_installed;
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(200.0, 34.0), egui::Sense::click());
            let fill = Color32::from_rgba_unmultiplied(badge_col.r(), badge_col.g(), badge_col.b(), 220);
            ui.painter().rect_filled(rect, 6.0, fill);
            let notch = Rect::from_min_max(
                Pos2::new(rect.left() + 7.0, rect.top() + 7.0),
                Pos2::new(rect.left() + 10.5, rect.bottom() - 7.0),
            );
            ui.painter().rect_filled(notch, 1.5, Color32::WHITE);
            ui.painter().text(
                Pos2::new(rect.left() + 19.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                badge_text,
                egui::FontId::proportional(13.0),
                Color32::WHITE,
            );
            if resp.clicked() && can_connect {
                if active {
                    self.disconnect();
                } else {
                    self.connect();
                }
            }
        });
    }
}

impl eframe::App for GuiApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_tray_events(ctx);
        self.poll_worker();
        if ctx.input(|i| i.viewport().close_requested()) {
            self.shutdown();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.last_usb_poll.elapsed() >= Duration::from_secs(1) {
            self.usb_badge = UsbBadge::detect();
            self.last_usb_poll = Instant::now();
        }

        let active = self.is_active();
        let cur_status = status();

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let full_rect = ui.max_rect();

                // 1. Timed full-bleed Pixabay slideshow background
                let credit = self.paint_slideshow_backdrop(ui.painter(), full_rect);

                // 2. Responsive frosted-glass HUD layout using explicit top-down column rects
                let margin = 16.0;
                let gap = 12.0;
                let content_rect = Rect::from_min_max(
                    Pos2::new(full_rect.left() + margin, full_rect.top() + margin),
                    Pos2::new(full_rect.right() - margin, full_rect.bottom() - 28.0),
                );
                let panel_h = content_rect.height().max(220.0);
                let rail_w = 94.0;
                let show_right_card = content_rect.width() >= 680.0;
                let right_w = if show_right_card { 208.0 } else { 0.0 };
                let main_w = (content_rect.width() - rail_w - right_w - if show_right_card { gap * 2.0 } else { gap })
                    .max(220.0);

                // Left rail column (explicit top-down layout)
                let rail_rect = Rect::from_min_size(content_rect.min, Vec2::new(rail_w, panel_h));
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(rail_rect)
                        .layout(egui::Layout::top_down(egui::Align::LEFT)),
                    |ui| {
                        self.render_nav_rail(ui, panel_h);
                    },
                );

                // Center main panel column (explicit top-down layout, fills remaining width)
                let main_rect = Rect::from_min_size(
                    Pos2::new(rail_rect.right() + gap, content_rect.top()),
                    Vec2::new(main_w, panel_h),
                );
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(main_rect)
                        .layout(egui::Layout::top_down(egui::Align::LEFT)),
                    |ui| {
                        self.render_main_panel(ui, &cur_status, active, main_w, panel_h);
                    },
                );

                // Right floating status card column (bottom-aligned when window is wide enough)
                if show_right_card {
                    let right_rect = Rect::from_min_size(
                        Pos2::new(main_rect.right() + gap, content_rect.top()),
                        Vec2::new(right_w, panel_h),
                    );
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(right_rect)
                            .layout(egui::Layout::bottom_up(egui::Align::RIGHT)),
                        |ui| {
                            ui.add_space(4.0);
                            self.render_floating_status_card(ui, &cur_status, active);
                        },
                    );
                }

                // 3. Small author credit in the bottom-right corner
                if !credit.is_empty() {
                    let pos = Pos2::new(full_rect.right() - 12.0, full_rect.bottom() - 8.0);
                    ui.painter().text(
                        pos + Vec2::new(1.0, 1.0),
                        egui::Align2::RIGHT_BOTTOM,
                        credit,
                        egui::FontId::proportional(10.0),
                        Color32::from_rgba_unmultiplied(0, 0, 0, 195),
                    );
                    ui.painter().text(
                        pos,
                        egui::Align2::RIGHT_BOTTOM,
                        credit,
                        egui::FontId::proportional(10.0),
                        Color32::from_rgba_unmultiplied(255, 255, 255, 200),
                    );
                }
            });

        let cycle = SLIDE_HOLD_SECS + SLIDE_FADE_SECS;
        let in_slide = self.slideshow_start.elapsed().as_secs_f32() % cycle;
        let delay = if in_slide > SLIDE_HOLD_SECS - 0.1 {
            Duration::from_millis(33)
        } else {
            Duration::from_millis(200)
        };
        ui.ctx().request_repaint_after(delay);
    }
}

// ── Reusable Vertical Glass Card & Procedural Icon Helpers ───────────────────

/// Semi-transparent vertical-layout item card. Scales to 100% of available width
/// and wraps child text cleanly so elements never overlap.
fn glass_card(ui: &mut egui::Ui, highlighted: bool, content: impl FnOnce(&mut egui::Ui)) {
    let fill = if highlighted {
        GLASS_ROW_ACTIVE
    } else {
        GLASS_ITEM
    };
    let stroke = if highlighted {
        Stroke::new(2.0, GOLD_ACCENT)
    } else {
        Stroke::new(1.0, GLASS_SUB_BORDER)
    };
    let card_inner_w = (ui.available_width() - 24.0).max(160.0);
    egui::Frame::NONE
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(card_inner_w);
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            ui.vertical(|ui| {
                ui.set_width(card_inner_w);
                ui.spacing_mut().item_spacing.y = 4.0;
                content(ui);
            });
        });
}

/// Crisp pill toggle switch.
fn paint_pill_toggle(ui: &mut egui::Ui, on: &mut bool, enabled: bool) -> bool {
    let desired = Vec2::new(42.0, 22.0);
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(desired, sense);
    let mut changed = false;
    if enabled && resp.clicked() {
        *on = !*on;
        changed = true;
    }

    let bg = if *on {
        GOLD_ACCENT
    } else {
        Color32::from_rgba_unmultiplied(150, 160, 175, 160)
    };
    let radius = rect.height() * 0.5;
    ui.painter().rect_filled(rect, radius, bg);

    let knob_r = radius - 2.5;
    let cx = if *on {
        rect.right() - radius
    } else {
        rect.left() + radius
    };
    ui.painter()
        .circle_filled(Pos2::new(cx, rect.center().y), knob_r, Color32::WHITE);
    changed
}

/// 100% original procedural vector icons for the left navigation rail.
fn paint_nav_icon(p: &egui::Painter, tab: NavTab, c: Pos2, col: Color32) {
    match tab {
        NavTab::Status => {
            let specs = [(-9.0, 10.0), (0.0, 18.0), (9.0, 13.0)];
            for (dx, h) in specs {
                let r = Rect::from_min_max(
                    Pos2::new(c.x + dx - 2.5, c.y + 9.0 - h),
                    Pos2::new(c.x + dx + 2.5, c.y + 9.0),
                );
                p.rect_filled(r, 1.0, col);
            }
        }
        NavTab::Display => {
            let screen = Rect::from_center_size(Pos2::new(c.x, c.y - 2.0), Vec2::new(22.0, 15.0));
            p.rect_stroke(screen, 2.0, Stroke::new(2.0, col), egui::StrokeKind::Inside);
            p.line_segment(
                [Pos2::new(c.x, c.y + 5.5), Pos2::new(c.x, c.y + 9.5)],
                Stroke::new(2.0, col),
            );
            p.line_segment(
                [Pos2::new(c.x - 6.0, c.y + 9.5), Pos2::new(c.x + 6.0, c.y + 9.5)],
                Stroke::new(2.0, col),
            );
        }
        NavTab::Transmission => {
            let s = Stroke::new(2.2, col);
            p.line_segment([Pos2::new(c.x - 10.0, c.y - 4.0), Pos2::new(c.x + 9.0, c.y - 4.0)], s);
            p.line_segment([Pos2::new(c.x + 4.0, c.y - 9.0), Pos2::new(c.x + 10.0, c.y - 4.0)], s);
            p.line_segment([Pos2::new(c.x + 4.0, c.y + 1.0), Pos2::new(c.x + 10.0, c.y - 4.0)], s);
            p.line_segment([Pos2::new(c.x + 10.0, c.y + 5.0), Pos2::new(c.x - 9.0, c.y + 5.0)], s);
            p.line_segment([Pos2::new(c.x - 4.0, c.y), Pos2::new(c.x - 10.0, c.y + 5.0)], s);
            p.line_segment([Pos2::new(c.x - 4.0, c.y + 10.0), Pos2::new(c.x - 10.0, c.y + 5.0)], s);
        }
        NavTab::Settings => {
            let r = 10.5_f32;
            let pts: Vec<Pos2> = (0..6)
                .map(|i| {
                    let a = (i as f32) * std::f32::consts::FRAC_PI_3 - std::f32::consts::FRAC_PI_6;
                    Pos2::new(c.x + r * a.cos(), c.y + r * a.sin())
                })
                .collect();
            p.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
            p.circle_filled(c, 3.6, GLASS_ROW_ACTIVE);
        }
    }
}

fn paint_cover_image(painter: &egui::Painter, tex: &TextureHandle, rect: Rect, tint: Color32) {
    let img_sz = tex.size_vec2();
    if img_sz.x <= 0.0 || img_sz.y <= 0.0 || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let img_aspect = img_sz.x / img_sz.y;
    let rect_aspect = rect.width() / rect.height();
    let uv = if img_aspect > rect_aspect {
        let keep = rect_aspect / img_aspect;
        let pad = (1.0 - keep) * 0.5;
        Rect::from_min_max(Pos2::new(pad, 0.0), Pos2::new(1.0 - pad, 1.0))
    } else {
        let keep = img_aspect / rect_aspect;
        let pad = (1.0 - keep) * 0.5;
        Rect::from_min_max(Pos2::new(0.0, pad), Pos2::new(1.0, 1.0 - pad))
    };
    painter.image(tex.id(), rect, uv, tint);
}

fn load_slide_textures(ctx: &egui::Context) -> Vec<TextureHandle> {
    SLIDES
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let img = image::load_from_memory(s.bytes).ok()?.into_rgba8();
            let (w, h) = img.dimensions();
            let color_img = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &img.into_raw());
            Some(ctx.load_texture(format!("slide_{i}"), color_img, TextureOptions::LINEAR))
        })
        .collect()
}

fn apply_glass_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = Color32::from_rgba_premultiplied(24, 28, 36, 235);
    visuals.widgets.inactive.bg_fill = Color32::from_rgba_premultiplied(24, 28, 36, 195);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, GLASS_BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_WHITE);
    visuals.widgets.hovered.bg_fill = GLASS_ROW_ACTIVE;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.5, GOLD_ACCENT);
    visuals.widgets.active.bg_fill = GLASS_ROW_ACTIVE;
    visuals.selection.bg_fill = GOLD_ACCENT;
    visuals.selection.stroke = Stroke::new(1.0, Color32::BLACK);
    ctx.set_visuals(visuals);
}

fn load_app_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../packaging/icon/goggles-link-128.png");
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

pub fn launch(cli: Cli) -> Result<(), eframe::Error> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([780.0, 480.0])
        .with_min_inner_size([520.0, 380.0])
        .with_title("Goggles Link");
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Goggles Link",
        options,
        Box::new(move |cc| {
            apply_glass_theme(&cc.egui_ctx);
            Ok(Box::new(GuiApp::new(&cc.egui_ctx, cli)))
        }),
    )
}
