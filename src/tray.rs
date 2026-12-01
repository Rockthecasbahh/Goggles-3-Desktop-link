//! Cross-platform system tray icon.
//!
//! - Linux: StatusNotifierItem via `ksni` / D-Bus (KDE Plasma, GNOME, XFCE, Hyprland, Sway).
//! - Windows: Notification area icon via `tray-icon` (Win32 Shell_NotifyIcon + `muda` menu).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use eframe::egui;

#[cfg(target_os = "linux")]
pub struct TrayHandle {
    pub show_requested: Arc<AtomicBool>,
    pub quit_requested: Arc<AtomicBool>,
    _handle: Option<ksni::blocking::Handle<linux_impl::GogglesTray>>,
}

#[cfg(target_os = "windows")]
pub struct TrayHandle {
    pub show_requested: Arc<AtomicBool>,
    pub quit_requested: Arc<AtomicBool>,
    _tray: Option<tray_icon::TrayIcon>,
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub struct TrayHandle {
    pub show_requested: Arc<AtomicBool>,
    pub quit_requested: Arc<AtomicBool>,
}

impl TrayHandle {
    pub fn is_available(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self._handle.is_some()
        }
        #[cfg(target_os = "windows")]
        {
            self._tray.is_some()
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            false
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_impl {
    use super::*;
    use ksni::blocking::TrayMethods;

    pub(super) struct GogglesTray {
        show_requested: Arc<AtomicBool>,
        quit_requested: Arc<AtomicBool>,
        egui_ctx: egui::Context,
        icon_argb: Vec<u8>,
        icon_w: i32,
        icon_h: i32,
    }

    impl ksni::Tray for GogglesTray {
        fn id(&self) -> String {
            "goggles-link".into()
        }

        fn title(&self) -> String {
            "Goggles Link".into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            if self.icon_argb.is_empty() {
                Vec::new()
            } else {
                vec![ksni::Icon {
                    width: self.icon_w,
                    height: self.icon_h,
                    data: self.icon_argb.clone(),
                }]
            }
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            self.show_requested.store(true, Ordering::Relaxed);
            self.egui_ctx.request_repaint();
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::*;
            vec![
                StandardItem {
                    label: "Show Goggles Link".into(),
                    activate: Box::new(|this: &mut Self| {
                        this.show_requested.store(true, Ordering::Relaxed);
                        this.egui_ctx.request_repaint();
                    }),
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
                StandardItem {
                    label: "Quit".into(),
                    activate: Box::new(|this: &mut Self| {
                        this.quit_requested.store(true, Ordering::Relaxed);
                        this.egui_ctx.request_repaint();
                    }),
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    fn load_tray_icon_argb() -> (Vec<u8>, i32, i32) {
        let bytes = include_bytes!("../packaging/icon/goggles-link-32.png");
        let Ok(img) = image::load_from_memory(bytes) else {
            return (Vec::new(), 0, 0);
        };
        let rgba = img.into_rgba8();
        let (w, h) = rgba.dimensions();
        let mut argb = Vec::with_capacity((w * h * 4) as usize);
        for px in rgba.pixels() {
            // StatusNotifierItem expects ARGB32 in network byte order (A, R, G, B).
            argb.push(px[3]);
            argb.push(px[0]);
            argb.push(px[1]);
            argb.push(px[2]);
        }
        (argb, w as i32, h as i32)
    }

    pub(super) fn spawn(egui_ctx: egui::Context) -> TrayHandle {
        let show_requested = Arc::new(AtomicBool::new(false));
        let quit_requested = Arc::new(AtomicBool::new(false));
        let (icon_argb, icon_w, icon_h) = load_tray_icon_argb();

        let tray = GogglesTray {
            show_requested: Arc::clone(&show_requested),
            quit_requested: Arc::clone(&quit_requested),
            egui_ctx,
            icon_argb,
            icon_w,
            icon_h,
        };

        let handle = match tray.spawn() {
            Ok(h) => Some(h),
            Err(e) => {
                log::warn!("System tray unavailable ({e}); continuing without tray icon");
                None
            }
        };

        TrayHandle {
            show_requested,
            quit_requested,
            _handle: handle,
        }
    }
}

#[cfg(target_os = "windows")]
mod windows_impl {
    use super::*;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    fn load_tray_icon() -> Option<Icon> {
        let bytes = include_bytes!("../packaging/icon/goggles-link-32.png");
        let img = image::load_from_memory(bytes).ok()?.into_rgba8();
        let (w, h) = img.dimensions();
        Icon::from_rgba(img.into_raw(), w, h).ok()
    }

    pub(super) fn spawn(egui_ctx: egui::Context) -> TrayHandle {
        let show_requested = Arc::new(AtomicBool::new(false));
        let quit_requested = Arc::new(AtomicBool::new(false));

        let menu = Menu::new();
        let show_item = MenuItem::new("Show Goggles Link", true, None);
        let quit_item = MenuItem::new("Quit", true, None);
        let show_id = show_item.id().clone();
        let quit_id = quit_item.id().clone();

        if let Err(e) = menu.append_items(&[
            &show_item,
            &PredefinedMenuItem::separator(),
            &quit_item,
        ]) {
            log::warn!("Failed to build system tray menu ({e}); continuing without tray icon");
            return TrayHandle {
                show_requested,
                quit_requested,
                _tray: None,
            };
        }

        let show_flag = Arc::clone(&show_requested);
        let ctx_tray = egui_ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |event| match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
            | TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } => {
                show_flag.store(true, Ordering::Relaxed);
                ctx_tray.request_repaint();
            }
            _ => {}
        }));

        let show_flag = Arc::clone(&show_requested);
        let quit_flag = Arc::clone(&quit_requested);
        let ctx_menu = egui_ctx;
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            if event.id == show_id {
                show_flag.store(true, Ordering::Relaxed);
                ctx_menu.request_repaint();
            } else if event.id == quit_id {
                quit_flag.store(true, Ordering::Relaxed);
                ctx_menu.request_repaint();
            }
        }));

        let mut builder = TrayIconBuilder::new()
            .with_tooltip("Goggles Link")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false);
        if let Some(icon) = load_tray_icon() {
            builder = builder.with_icon(icon);
        }

        let tray = match builder.build() {
            Ok(t) => Some(t),
            Err(e) => {
                log::warn!("System tray unavailable ({e}); continuing without tray icon");
                None
            }
        };

        TrayHandle {
            show_requested,
            quit_requested,
            _tray: tray,
        }
    }
}

pub fn spawn(egui_ctx: egui::Context) -> TrayHandle {
    #[cfg(target_os = "linux")]
    {
        linux_impl::spawn(egui_ctx)
    }
    #[cfg(target_os = "windows")]
    {
        windows_impl::spawn(egui_ctx)
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = egui_ctx;
        TrayHandle {
            show_requested: Arc::new(AtomicBool::new(false)),
            quit_requested: Arc::new(AtomicBool::new(false)),
        }
    }
}
