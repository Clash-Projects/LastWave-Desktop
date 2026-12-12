//! System tray playback controls and close-to-tray host.
//!
//! Linux uses tray-icon's KSNI D-Bus backend and its worker thread, without
//! GTK or AppIndicator. Windows and macOS use the native UI event loop.
//! `LastWaveApp` keeps the icon alive; menu events reach GPUI through a channel.

use gpui::{Context, Window};
use lastwave_core::{
    audio::taskbar_controls::format_window_title,
    models::{player_state::PlayerSnapshot, stream_models::RepeatMode},
};
use std::sync::Arc;
use tray_icon::{
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};

use crate::LastWaveApp;

#[derive(Clone, Debug)]
enum TrayCommand {
    Show(Option<String>),
    Play,
    Pause,
    Previous,
    Next,
    Mute,
    Shuffle,
    Repeat,
    Quit,
}

/// Only state visible in the menu: position ticks must not refresh it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TrayState {
    title: String,
    loaded: bool,
    playing: bool,
    shuffle: bool,
    repeat: RepeatMode,
    muted: bool,
}

impl From<&PlayerSnapshot> for TrayState {
    fn from(snapshot: &PlayerSnapshot) -> Self {
        Self {
            title: if snapshot.current.is_some() {
                format_window_title(snapshot).replace('&', "&&")
            } else {
                "Nothing playing".into()
            },
            loaded: snapshot.current.is_some(),
            playing: snapshot.is_playing,
            shuffle: snapshot.shuffle_enabled,
            repeat: snapshot.repeat_mode,
            muted: snapshot.volume <= 0.0,
        }
    }
}

struct PlaybackItems {
    title: MenuItem,
    play: MenuItem,
    pause: MenuItem,
    previous: MenuItem,
    next: MenuItem,
    mute: CheckMenuItem,
    shuffle: CheckMenuItem,
    repeat: MenuItem,
}

impl PlaybackItems {
    fn update(&self, state: &TrayState) {
        self.title.set_text(&state.title);
        self.play.set_enabled(state.loaded && !state.playing);
        self.pause.set_enabled(state.loaded && state.playing);
        self.previous.set_enabled(state.loaded);
        self.next.set_enabled(state.loaded);
        self.mute.set_checked(state.muted);
        self.shuffle.set_checked(state.shuffle);
        self.repeat.set_text(match state.repeat {
            RepeatMode::Off => "Repeat: Off",
            RepeatMode::All => "Repeat: All",
            RepeatMode::One => "Repeat: One",
        });
    }
}

/// Installs the tray icon. Returns `None` (harmlessly) when the platform has
/// no tray or the icon cannot be created.
pub fn install(
    window: &Window,
    app_state: Arc<lastwave_core::state::AppState>,
    cx: &mut Context<LastWaveApp>,
) -> Option<TrayIcon> {
    let main_hwnd = crate::components::video_surface::window_hwnd(window);
    let window_handle = window.window_handle();
    let menu = Menu::new();
    let show = MenuItem::with_id("lastwave-show", "Show LastWave", true, None);
    let quit = MenuItem::with_id("lastwave-quit", "Quit LastWave", true, None);
    let items = PlaybackItems {
        title: MenuItem::with_id("now-playing", "Nothing playing", false, None),
        play: MenuItem::with_id("play", "Play", true, None),
        pause: MenuItem::with_id("pause", "Pause", true, None),
        previous: MenuItem::with_id("previous", "Previous", true, None),
        next: MenuItem::with_id("next", "Next", true, None),
        mute: CheckMenuItem::with_id("mute", "Mute", true, false, None),
        shuffle: CheckMenuItem::with_id("shuffle", "Shuffle", true, false, None),
        repeat: MenuItem::with_id("repeat", "Repeat: Off", true, None),
    };
    menu.append_items(&[
        &show,
        &PredefinedMenuItem::separator(),
        &items.title,
        &items.previous,
        &items.play,
        &items.pause,
        &items.next,
        &PredefinedMenuItem::separator(),
        &items.mute,
        &items.shuffle,
        &items.repeat,
        &PredefinedMenuItem::separator(),
        &quit,
    ])
    .ok()?;
    items.update(&TrayState::from(&app_state.playback.snapshot()));

    let icon = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("LastWave")
        .with_icon(app_tray_icon()?)
        // Left click restores the window; the menu stays on right click.
        .with_menu_on_left_click(false)
        .build()
        .ok()?;

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<TrayCommand>();
    let menu_tx = tx.clone();
    let menu_handler: std::sync::Arc<dyn Fn(MenuEvent) + Send + Sync> =
        std::sync::Arc::new(move |event: MenuEvent| {
            let command = match event.id.0.as_str() {
                "lastwave-show" => TrayCommand::Show(activation_token()),
                "lastwave-quit" => TrayCommand::Quit,
                "play" => TrayCommand::Play,
                "pause" => TrayCommand::Pause,
                "previous" => TrayCommand::Previous,
                "next" => TrayCommand::Next,
                "mute" => TrayCommand::Mute,
                "shuffle" => TrayCommand::Shuffle,
                "repeat" => TrayCommand::Repeat,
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
            let _ = tx.send(TrayCommand::Show(activation_token()));
        }
    }));

    let initial = TrayState::from(&app_state.playback.snapshot());
    let (state_tx, mut state_rx) = tokio::sync::watch::channel(initial);
    app_state
        .playback
        .add_snapshot_listener(Arc::new(move |snap| {
            let next = TrayState::from(snap);
            state_tx.send_if_modified(|previous| {
                if *previous == next {
                    false
                } else {
                    *previous = next;
                    true
                }
            });
        }));
    cx.spawn(async move |this, cx| {
        items.update(&state_rx.borrow_and_update().clone());
        while state_rx.changed().await.is_ok() {
            let state = state_rx.borrow_and_update().clone();
            // Native menu handles stay on GPUI's UI thread.
            if this.update(cx, |_, _| items.update(&state)).is_err() {
                break;
            }
        }
    })
    .detach();

    cx.spawn(async move |this, cx| {
        while let Some(command) = rx.recv().await {
            match command {
                TrayCommand::Show(token) => {
                    if let Some(hwnd) = main_hwnd {
                        lastwave_core::audio::video_window::set_window_visible(hwnd, true);
                        lastwave_core::audio::video_window::restore_and_focus(hwnd);
                    } else {
                        let _ = window_handle.update(cx, |_, window, _| {
                            #[cfg(target_os = "linux")]
                            if let Some(token) = token.as_deref() {
                                if let Err(err) = wayland_activation::activate(window, token) {
                                    eprintln!("tray window activation failed: {err}");
                                } else {
                                    return;
                                }
                            }
                            #[cfg(not(target_os = "linux"))]
                            let _ = token;
                            window.activate_window();
                        });
                    }
                }
                TrayCommand::Quit => {
                    let _ = this.update(cx, |_, cx| cx.quit());
                    break;
                }
                command => {
                    let playback = Arc::clone(&app_state.playback);
                    let output = Arc::clone(&app_state.audio_output);
                    tokio::spawn(async move {
                        match command {
                            TrayCommand::Play => playback.play_resume().await,
                            TrayCommand::Pause => playback.pause().await,
                            TrayCommand::Previous => playback.previous().await,
                            TrayCommand::Next => playback.next().await,
                            TrayCommand::Mute => output.toggle_mute().await,
                            TrayCommand::Shuffle => playback.toggle_shuffle().await,
                            TrayCommand::Repeat => playback.cycle_repeat().await,
                            _ => {}
                        }
                    });
                }
            }
        }
    })
    .detach();

    Some(icon)
}

/// Capture the desktop's user-action token on the KSNI event thread, before
/// forwarding to GPUI. KDE may deliver it just after the activation event.
fn activation_token() -> Option<String> {
    #[cfg(target_os = "linux")]
    for _ in 0..20 {
        if let Some(token) = ksni::current_xdg_activation_token() {
            return Some(token);
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    None
}

#[cfg(target_os = "linux")]
mod wayland_activation;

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

#[cfg(test)]
mod tests {
    use super::*;
    use lastwave_core::models::stream_models::PlayableTrack;

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires a session bus; run under dbus-run-session"]
    fn blocking_tray_shuts_down_when_created_inside_tokio() {
        use ksni::blocking::TrayMethods;
        struct TestTray;
        impl ksni::Tray for TestTray {
            fn id(&self) -> String {
                "lastwave-runtime-regression".into()
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            let _guard = rt.enter();
            for _ in 0..2 {
                let handle = TestTray
                    .disable_dbus_name(true)
                    .assume_sni_available(true)
                    .spawn()
                    .unwrap();
                assert!(handle.update(|_| ()).is_some());
                handle.shutdown().wait();
            }
            tx.send(()).unwrap();
        });
        rx.recv_timeout(std::time::Duration::from_secs(10))
            .expect("tray initialization or shutdown stalled");
    }

    #[test]
    fn menu_tracks_playback_modes_and_escapes_track_mnemonics() {
        let mut snap = PlayerSnapshot::default();
        let idle = TrayState::from(&snap);
        assert_eq!(idle.title, "Nothing playing");
        assert!(!idle.loaded);

        snap.current = Some(PlayableTrack::new("Rock & Roll", "Artist"));
        snap.is_playing = true;
        snap.shuffle_enabled = true;
        snap.repeat_mode = RepeatMode::One;
        snap.volume = 0.0;
        let playing = TrayState::from(&snap);
        assert_eq!(playing.title, "Rock && Roll - Artist");
        assert!(playing.loaded && playing.playing && playing.shuffle && playing.muted);
        assert_eq!(playing.repeat, RepeatMode::One);
    }

    #[test]
    fn position_and_nonzero_volume_changes_do_not_refresh_menu() {
        let mut snap = PlayerSnapshot::default();
        let before = TrayState::from(&snap);
        snap.position_ms = 1000;
        snap.volume = 0.5;
        assert_eq!(before, TrayState::from(&snap));
        snap.is_playing = true;
        assert_ne!(before, TrayState::from(&snap));
    }
}
