//! One-click Windows GUI (egui/eframe) for Goggles Link.
//!
//! Lets the user pick Mirror Display (any monitor) or Extend Display (100 Hz
//! virtual monitor), toggle head tracking, and connect/disconnect with one click.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::virtual_display::{enumerate_monitors, is_virtual_driver_installed, MonitorInfo};
use crate::winpnp;
use crate::{live_stats, run_with_stop, set_live_stats, set_status, status, Cli, Status};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DisplayMode {
    Mirror,
    Extend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EncoderChoice {
    Auto,
    Nvenc,
    Amf,
    Qsv,
    Libx264,
}

impl EncoderChoice {
    fn label(self) -> &'static str {
        match self {
            Self::Auto => "Automatic (GPU preferred)",
            Self::Nvenc => "NVIDIA NVENC (100 fps)",
            Self::Amf => "AMD AMF (100 fps)",
            Self::Qsv => "Intel Quick Sync (100 fps)",
            Self::Libx264 => "CPU Software x264 (60 fps)",
        }
    }

    fn as_arg(self) -> Option<String> {
        match self {
            Self::Auto => None,
            Self::Nvenc => Some("nvenc".to_string()),
            Self::Amf => Some("amf".to_string()),
            Self::Qsv => Some("qsv".to_string()),
            Self::Libx264 => Some("libx264".to_string()),
        }
    }

    fn from_opt(s: Option<&str>) -> Self {
        match s.map(|v| v.to_ascii_lowercase()).as_deref() {
            Some("nvenc" | "h264_nvenc") => Self::Nvenc,
            Some("amf" | "h264_amf") => Self::Amf,
            Some("qsv" | "h264_qsv") => Self::Qsv,
            Some("libx264" | "x264" | "cpu") => Self::Libx264,
            _ => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UsbBadge {
    Absent,
    StockReady,
    StockNeedsWinUsb,
    AdbReady,
    AdbNeedsWinUsb,
}

impl UsbBadge {
    fn detect() -> Self {
        let nodes = winpnp::list_goggles_nodes();
        if nodes.is_empty() {
            return Self::Absent;
        }
        if winpnp::is_adb_mode(&nodes) {
            if winpnp::adb_node_needing_driver(&nodes).is_some() {
                Self::AdbNeedsWinUsb
            } else {
                Self::AdbReady
            }
        } else if winpnp::duml_node_needing_driver(&nodes).is_some() {
            Self::StockNeedsWinUsb
        } else {
            Self::StockReady
        }
    }
}

pub struct GuiApp {
    base_cli: Cli,
    mode: DisplayMode,
    monitors: Vec<MonitorInfo>,
    selected_monitor: usize,
    vdd_installed: bool,
    usb_badge: UsbBadge,
    last_usb_poll: Instant,
    headtrack: bool,
    mbit: u32,
    fps_choice: u16,
    encoder_choice: EncoderChoice,
    stop_flag: Option<Arc<AtomicBool>>,
    worker: Option<JoinHandle<()>>,
}

impl GuiApp {
    fn new(cli: Cli) -> Self {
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

        GuiApp {
            base_cli: cli,
            mode,
            monitors,
            selected_monitor,
            vdd_installed: is_virtual_driver_installed(),
            usb_badge: UsbBadge::detect(),
            last_usb_poll: Instant::now(),
            headtrack,
            mbit,
            fps_choice,
            encoder_choice,
            stop_flag: None,
            worker: None,
        }
    }

    fn refresh_monitors(&mut self) {
        self.monitors = enumerate_monitors();
        self.vdd_installed = is_virtual_driver_installed();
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
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while !handle.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
        self.stop_flag = None;
    }
}

impl eframe::App for GuiApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_worker();
        if self.last_usb_poll.elapsed() >= Duration::from_secs(1) {
            self.usb_badge = UsbBadge::detect();
            self.last_usb_poll = Instant::now();
        }
        if ui.ctx().input(|i| i.viewport().close_requested()) {
            self.shutdown();
        }

        let active = self.is_active();
        let cur_status = status();

        egui::CentralPanel::default().show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.heading("Goggles Link");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.weak(format!("v{} · DJI Goggles 3", env!("CARGO_PKG_VERSION")));
                });
            });
            ui.label("One-click USB-C screen mirroring & 100 Hz display extension.");
            match self.usb_badge {
                UsbBadge::StockReady => {
                    ui.colored_label(
                        egui::Color32::from_rgb(90, 220, 120),
                        "● USB: DJI Goggles 3 detected (ready)",
                    );
                }
                UsbBadge::AdbReady => {
                    ui.colored_label(
                        egui::Color32::from_rgb(90, 220, 120),
                        "● USB: DJI Goggles 3 detected (service mode ready)",
                    );
                }
                UsbBadge::StockNeedsWinUsb | UsbBadge::AdbNeedsWinUsb => {
                    ui.colored_label(
                        egui::Color32::from_rgb(240, 195, 85),
                        "● USB: DJI Goggles 3 detected (WinUSB driver will bind on Connect)",
                    );
                }
                UsbBadge::Absent => {
                    ui.colored_label(
                        egui::Color32::from_rgb(160, 165, 175),
                        "○ USB: DJI Goggles 3 not detected — power on & check USB-C data cable",
                    );
                }
            }
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(6.0);

            // Display Mode selector
            ui.add_enabled_ui(!active, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Display Mode:");
                    ui.selectable_value(&mut self.mode, DisplayMode::Mirror, "Mirror Screen");
                    ui.selectable_value(
                        &mut self.mode,
                        DisplayMode::Extend,
                        "Extend Display (100 Hz Virtual)",
                    );
                });

                ui.add_space(4.0);

                match self.mode {
                    DisplayMode::Mirror => {
                        ui.horizontal(|ui| {
                            ui.label("Monitor:");
                            let selected_label = self
                                .monitors
                                .get(self.selected_monitor)
                                .map(|m| m.label.as_str())
                                .unwrap_or("Primary Display");
                            egui::ComboBox::from_id_salt("monitor_picker")
                                .selected_text(selected_label)
                                .width(270.0)
                                .show_ui(ui, |ui| {
                                    for m in &self.monitors {
                                        ui.selectable_value(&mut self.selected_monitor, m.index, &m.label);
                                    }
                                });
                            if ui.button("↻").on_hover_text("Refresh monitor list").clicked() {
                                self.refresh_monitors();
                            }
                        });
                    }
                    DisplayMode::Extend => {
                        if self.vdd_installed {
                            ui.colored_label(
                                egui::Color32::from_rgb(130, 210, 150),
                                "Virtual 1920x1080 @ 100 Hz monitor will activate on Connect.",
                            );
                        } else {
                            ui.colored_label(
                                egui::Color32::from_rgb(240, 185, 80),
                                "Virtual Display Driver not detected. Reinstall Goggles Link to enable Extend Mode.",
                            );
                        }
                    }
                }

                ui.add_space(4.0);
                ui.checkbox(&mut self.headtrack, "Forward head tracking to Opentrack (UDP 4242)");

                ui.add_space(4.0);
                egui::CollapsingHeader::new("Advanced Settings").show(ui, |ui| {
                    egui::Grid::new("adv_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                        ui.label("Encoder:");
                        egui::ComboBox::from_id_salt("enc_picker")
                            .selected_text(self.encoder_choice.label())
                            .show_ui(ui, |ui| {
                                for choice in [
                                    EncoderChoice::Auto,
                                    EncoderChoice::Nvenc,
                                    EncoderChoice::Amf,
                                    EncoderChoice::Qsv,
                                    EncoderChoice::Libx264,
                                ] {
                                    ui.selectable_value(&mut self.encoder_choice, choice, choice.label());
                                }
                            });
                        ui.end_row();

                        ui.label("Bitrate:");
                        ui.add(egui::Slider::new(&mut self.mbit, 10..=80).suffix(" Mbit/s"));
                        ui.end_row();

                        ui.label("Target FPS:");
                        egui::ComboBox::from_id_salt("fps_picker")
                            .selected_text(match self.fps_choice {
                                0 => "Automatic (100 GPU / 60 CPU)".to_string(),
                                n => format!("{n} fps"),
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut self.fps_choice, 0, "Automatic (100 GPU / 60 CPU)");
                                ui.selectable_value(&mut self.fps_choice, 100, "100 fps");
                                ui.selectable_value(&mut self.fps_choice, 90, "90 fps");
                                ui.selectable_value(&mut self.fps_choice, 60, "60 fps");
                            });
                        ui.end_row();
                    });
                });
            });

            ui.add_space(10.0);

            // Primary One-Click Connect / Disconnect Button
            let btn_size = egui::vec2(ui.available_width(), 42.0);
            if !active {
                let can_connect = self.mode == DisplayMode::Mirror || self.vdd_installed;
                let btn = egui::Button::new(
                    egui::RichText::new("▶  Connect to DJI Goggles 3")
                        .size(16.0)
                        .strong()
                        .color(egui::Color32::WHITE),
                )
                .fill(if can_connect {
                    egui::Color32::from_rgb(34, 139, 84)
                } else {
                    egui::Color32::from_rgb(90, 95, 100)
                });
                if ui.add_enabled(can_connect, btn.min_size(btn_size)).clicked() {
                    self.connect();
                }
            } else {
                let disconnecting = self
                    .stop_flag
                    .as_ref()
                    .map(|s| s.load(Ordering::Relaxed))
                    .unwrap_or(false);
                let label = if disconnecting {
                    "Disconnecting..."
                } else {
                    "■  Disconnect"
                };
                let btn = egui::Button::new(
                    egui::RichText::new(label)
                        .size(16.0)
                        .strong()
                        .color(egui::Color32::WHITE),
                )
                .fill(egui::Color32::from_rgb(185, 55, 55))
                .min_size(btn_size);
                if ui.add_enabled(!disconnecting, btn).clicked() {
                    self.disconnect();
                }
            }

            ui.add_space(10.0);

            // Status / Telemetry Card
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                match &cur_status {
                    Status::Idle => {
                        ui.label("Plug DJI Goggles 3 in over USB-C, power them on, and click Connect.");
                    }
                    Status::PreparingDisplay => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Activating 1920x1080 @ 100 Hz virtual extended display...");
                        });
                    }
                    Status::InstallingDriver => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Binding Windows WinUSB driver for DJI Goggles 3 (accept UAC prompt)...");
                        });
                    }
                    Status::WaitingForGoggles => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Waiting for DJI Goggles 3 over USB-C...");
                        });
                    }
                    Status::Deploying => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Goggles detected — enabling temporary service mode & receiver...");
                        });
                    }
                    Status::Streaming(info) => {
                        ui.colored_label(
                            egui::Color32::from_rgb(90, 220, 120),
                            format!("● Streaming — {info}"),
                        );
                        if let Some(st) = live_stats() {
                            ui.add_space(4.0);
                            ui.monospace(format!(
                                "{:.1} fps  |  {:.1} Mbit/s  |  shown {}  |  dropped {}  |  decode {} us",
                                st.fps, st.mbit, st.shown, st.dropped, st.decode_us
                            ));
                        }
                    }
                    Status::Done => {
                        ui.label("Disconnected cleanly.");
                    }
                    Status::Error(e) => {
                        ui.colored_label(egui::Color32::from_rgb(245, 95, 95), format!("Error: {e}"));
                    }
                }
            });
        });

        ui.ctx().request_repaint_after(Duration::from_millis(200));
    }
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
        .with_inner_size([470.0, 415.0])
        .with_min_inner_size([430.0, 360.0])
        .with_title("Goggles Link — DJI Goggles 3");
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
        Box::new(move |_cc| Ok(Box::new(GuiApp::new(cli)))),
    )
}
