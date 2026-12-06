use std::sync::{Arc, Mutex};

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, DynRuntime};

use crate::commands::state::AppState;
use crate::models::player_state::PlayerSnapshot;
use crate::models::stream_models::RepeatMode;

/// Only menu-visible state: position ticks should not rebuild native menus.
#[derive(PartialEq, Eq)]
struct TrayState {
    title: String,
    loaded: bool,
    playing: bool,
    shuffle: bool,
    repeat: RepeatMode,
    muted: bool,
}

impl From<&PlayerSnapshot> for TrayState {
    fn from(snap: &PlayerSnapshot) -> Self {
        Self {
            title: if snap.current.is_some() {
                crate::audio::taskbar_controls::format_window_title(snap).replace('&', "&&")
            } else {
                "Nothing playing".into()
            },
            loaded: snap.current.is_some(),
            playing: snap.is_playing,
            shuffle: snap.shuffle_enabled,
            repeat: snap.repeat_mode,
            muted: snap.volume <= 0.0,
        }
    }
}

struct PlaybackItems {
    title: MenuItem<DynRuntime>,
    play: MenuItem<DynRuntime>,
    pause: MenuItem<DynRuntime>,
    previous: MenuItem<DynRuntime>,
    next: MenuItem<DynRuntime>,
    mute: CheckMenuItem<DynRuntime>,
    shuffle: CheckMenuItem<DynRuntime>,
    repeat: MenuItem<DynRuntime>,
}

impl PlaybackItems {
    fn update(&self, state: &TrayState) {
        let _ = self.title.set_text(&state.title);
        let _ = self.play.set_enabled(state.loaded && !state.playing);
        let _ = self.pause.set_enabled(state.loaded && state.playing);
        let _ = self.previous.set_enabled(state.loaded);
        let _ = self.next.set_enabled(state.loaded);
        let _ = self.mute.set_checked(state.muted);
        let _ = self.shuffle.set_checked(state.shuffle);
        let _ = self.repeat.set_text(match state.repeat {
            RepeatMode::Off => "Repeat: Off",
            RepeatMode::All => "Repeat: All",
            RepeatMode::One => "Repeat: One",
        });
    }
}

pub fn setup(app: &tauri::App) -> tauri::Result<()> {
    let item = |id, text| MenuItem::with_id(app, id, text, true, None::<&str>);
    let open = item("open", "Open LastWave")?;
    let quit = item("quit", "Quit LastWave")?;
    let items = PlaybackItems {
        title: MenuItem::with_id(app, "now-playing", "Nothing playing", false, None::<&str>)?,
        play: item("play", "Play")?,
        pause: item("pause", "Pause")?,
        previous: item("previous", "Previous")?,
        next: item("next", "Next")?,
        mute: CheckMenuItem::with_id(app, "mute", "Mute", true, false, None::<&str>)?,
        shuffle: CheckMenuItem::with_id(app, "shuffle", "Shuffle", true, false, None::<&str>)?,
        repeat: item("repeat", "Repeat: Off")?,
    };
    let separator1 = PredefinedMenuItem::separator(app)?;
    let separator2 = PredefinedMenuItem::separator(app)?;
    let separator3 = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(
        app,
        &[
            &open,
            &separator1,
            &items.title,
            &items.previous,
            &items.play,
            &items.pause,
            &items.next,
            &separator2,
            &items.mute,
            &items.shuffle,
            &items.repeat,
            &separator3,
            &quit,
        ],
    )?;

    let mut builder = TrayIconBuilder::with_id("main-tray")
        .tooltip("LastWave")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let id = event.id.as_ref();
            match id {
                "open" => crate::show_or_recreate_main_window(app),
                "quit" => crate::quit_application(app),
                "play" | "pause" | "previous" | "next" | "mute"
                | "shuffle" | "repeat" => {
                    let state = app.state::<AppState>();
                    let playback = Arc::clone(&state.playback);
                    let output = Arc::clone(&state.audio_output);
                    let id = id.to_owned();
                    tauri::async_runtime::spawn(async move {
                        match id.as_str() {
                            "play" => playback.play_resume().await,
                            "pause" => playback.pause().await,
                            "previous" => playback.previous().await,
                            "next" => playback.next().await,
                            "mute" => output.toggle_mute().await,
                            "shuffle" => playback.toggle_shuffle().await,
                            "repeat" => playback.cycle_repeat().await,
                            _ => {}
                        }
                    });
                }
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                crate::show_or_recreate_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    builder.build(app)?;

    let playback = &app.state::<AppState>().playback;
    let initial = TrayState::from(&playback.snapshot());
    items.update(&initial);
    let items = Arc::new(items);
    let handle = app.handle().clone();
    let previous = Mutex::new(initial);
    playback.add_snapshot_listener(Arc::new(move |snap| {
        let next = TrayState::from(snap);
        if let Ok(mut previous) = previous.lock() {
            if *previous != next {
                let items = Arc::clone(&items);
                let update = TrayState::from(snap);
                let _ = handle.run_on_main_thread(move || items.update(&update));
                *previous = next;
            }
        }
    }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::stream_models::PlayableTrack;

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
        assert!(before == TrayState::from(&snap));
        snap.is_playing = true;
        assert!(before != TrayState::from(&snap));
    }
}
