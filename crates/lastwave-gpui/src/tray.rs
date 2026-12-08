//! System tray icon (Show / Quit) for close-to-tray.
//!
//! GPUI has no tray API, but `tray-icon` (already in the workspace lock via
//! the Tauri app) only needs a thread with a Win32 message loop - which the
//! GPUI main thread already runs. The icon is created on the UI thread and
//! kept alive by `LastWaveApp`; menu events arrive on a global channel and are
//! forwarded to the app through a tokio channel.

use gpui::Context;
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem},
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};

use crate::LastWaveApp;

#[derive(Clone, Copy, Debug)]
enum TrayCommand {
    Show,
    Quit,
}

/// Installs the tray icon. Returns `None` (harmlessly) when the platform has
/// no tray or the icon cannot be created.
pub fn install(main_hwnd: Option<isize>, cx: &mut Context<LastWaveApp>) -> Option<TrayIcon> {
    // GPUI uses its own Linux event loop and does not initialize GTK.
    // AppIndicator's menu must be initialized and serviced on this UI thread.
    #[cfg(target_os = "linux")]
    if let Err(err) = gtk::init() {
        eprintln!("system tray unavailable: failed to initialize GTK: {err}");
        return None;
    }

    let menu = Menu::new();
    let show = MenuItem::with_id("lastwave-show", "Show LastWave", true, None);
    let quit = MenuItem::with_id("lastwave-quit", "Quit LastWave", true, None);
    menu.append_items(&[&show, &quit]).ok()?;

    let icon = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("LastWave")
        .with_icon(app_tray_icon()?)
        // Left click restores the window; the menu stays on right click.
        .with_menu_on_left_click(false)
        .build()
        .ok()?;

    #[cfg(target_os = "linux")]
    cx.spawn(async move |this, cx| {
        let context = gtk::glib::MainContext::default();
        loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(16))
                .await;
            if this.upgrade().is_none() {
                break;
            }
            // Never block GPUI while waiting for GTK events.
            while context.pending() {
                context.iteration(false);
            }
        }
    })
    .detach();

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<TrayCommand>();
    let menu_tx = tx.clone();
    let menu_handler: std::sync::Arc<dyn Fn(MenuEvent) + Send + Sync> =
        std::sync::Arc::new(move |event: MenuEvent| {
            let command = match event.id.0.as_str() {
                "lastwave-show" => TrayCommand::Show,
                "lastwave-quit" => TrayCommand::Quit,
                _ => return,
            };
            let _ = menu_tx.send(command);
        });
    MenuEvent::set_event_handler(Some(menu_handler));
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            let _ = tx.send(TrayCommand::Show);
        }
    }));

    cx.spawn(async move |this, cx| {
        while let Some(command) = rx.recv().await {
            match command {
                TrayCommand::Show => {
                    if let Some(hwnd) = main_hwnd {
                        lastwave_core::audio::video_window::set_window_visible(hwnd, true);
                        lastwave_core::audio::video_window::restore_and_focus(hwnd);
                    }
                }
                TrayCommand::Quit => {
                    let _ = this.update(cx, |_, cx| cx.quit());
                    break;
                }
            }
        }
    })
    .detach();

    Some(icon)
}

/// Tray icon scaled from the bundled app icon, with the drawn glyph as fallback.
fn app_tray_icon() -> Option<Icon> {
    const PNG: &[u8] = include_bytes!("../../../assets/icons/app_icon.png");
    let decoded = image::load_from_memory(PNG).ok().map(|img| {
        img.resize_exact(32, 32, image::imageops::FilterType::Lanczos3)
            .to_rgba8()
            .into_raw()
    });
    Icon::from_rgba(decoded.unwrap_or_else(tray_icon_rgba), 32, 32).ok()
}

/// 32x32 RGBA tray icon: violet disc with three white equalizer bars.
fn tray_icon_rgba() -> Vec<u8> {
    const SIZE: i32 = 32;
    let mut out = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    let bar = |x: f32, y: f32, center: f32, half_height: f32| {
        (x - center).abs() <= 1.5 && (y - 15.5).abs() <= half_height
    };
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (fx, fy) = (x as f32, y as f32);
            let (dx, dy) = (fx - 15.5, fy - 15.5);
            let inside = (dx * dx + dy * dy).sqrt() <= 15.5;
            let pixel = if !inside {
                [0u8, 0, 0, 0]
            } else if bar(fx, fy, 10.5, 5.0) || bar(fx, fy, 15.5, 8.0) || bar(fx, fy, 20.5, 4.0) {
                [255, 255, 255, 255]
            } else {
                [124, 58, 237, 255]
            };
            out.extend_from_slice(&pixel);
        }
    }
    out
}
