use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::pcm_format::PcmFormat;
use super::stream_models::{PlayableTrack, RepeatMode, ResolvedStream};

/// Immutable playback snapshot consumed by the UI.
/// Mirrors Android `MusicPlayerState` (tracker-friendly subset).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerSnapshot {
    #[serde(default)]
    pub current: Option<PlayableTrack>,
    #[serde(default)]
    pub queue: Arc<Vec<PlayableTrack>>,
    #[serde(default)]
    pub queue_version: u64,
    #[serde(default = "default_current_index")]
    pub current_index: i32,
    /// Queue indices in the order shuffle plays them.
    #[serde(default)]
    pub shuffle_order: Arc<Vec<usize>>,
    #[serde(default)]
    pub source_label: String,
    #[serde(default)]
    pub is_playing: bool,
    #[serde(default)]
    pub is_buffering: bool,
    #[serde(default)]
    pub position_ms: u64,
    #[serde(default)]
    pub buffered_ms: u64,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub shuffle_enabled: bool,
    #[serde(default)]
    pub repeat_mode: RepeatMode,
    #[serde(default = "default_unity")]
    pub speed: f64,
    /// Independent of [`Self::speed`]. `1.0` is concert pitch. Range used by
    /// the dock is `0.5–1.5`.
    #[serde(default = "default_unity")]
    pub pitch: f64,
    #[serde(default)]
    pub stream: Option<ResolvedStream>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub sleep_remaining_ms: Option<u64>,
    /// Length the user picked, in minutes. `None` while the timer is off.
    /// Stays put as [`Self::sleep_remaining_ms`] counts down so the menu can
    /// keep the chosen row checked.
    #[serde(default)]
    pub sleep_minutes: Option<i32>,
    #[serde(default)]
    pub bitrate_kbps: i32,
    #[serde(default = "default_unity")]
    pub volume: f64,
    #[serde(default)]
    pub output_format: Option<PcmFormat>,
    #[serde(default)]
    pub output_is_float: bool,
}

const fn default_current_index() -> i32 {
    -1
}

const fn default_unity() -> f64 {
    1.0
}

impl Default for PlayerSnapshot {
    fn default() -> Self {
        Self {
            current: None,
            queue: Arc::new(Vec::new()),
            queue_version: 0,
            current_index: default_current_index(),
            shuffle_order: Arc::new(Vec::new()),
            source_label: String::new(),
            is_playing: false,
            is_buffering: false,
            position_ms: 0,
            buffered_ms: 0,
            duration_ms: 0,
            shuffle_enabled: false,
            repeat_mode: RepeatMode::Off,
            speed: 1.0,
            pitch: 1.0,
            stream: None,
            error: None,
            sleep_remaining_ms: None,
            sleep_minutes: None,
            bitrate_kbps: 0,
            volume: 1.0,
            output_format: None,
            output_is_float: false,
        }
    }
}

impl PlayerSnapshot {
    pub fn position(&self) -> Duration {
        Duration::from_millis(self.position_ms)
    }

    pub fn buffered(&self) -> Duration {
        Duration::from_millis(self.buffered_ms)
    }

    pub fn duration(&self) -> Duration {
        Duration::from_millis(self.duration_ms)
    }

    pub fn sleep_remaining(&self) -> Option<Duration> {
        self.sleep_remaining_ms.map(Duration::from_millis)
    }

    pub fn set_queue(&mut self, queue: Vec<PlayableTrack>) {
        self.queue = Arc::new(queue);
        self.queue_version = self.queue_version.wrapping_add(1);
    }

    pub fn queue_mut(&mut self) -> &mut Vec<PlayableTrack> {
        self.queue_version = self.queue_version.wrapping_add(1);
        Arc::make_mut(&mut self.queue)
    }

    /// Clones metadata and playback transport fields while leaving `queue` empty,
    /// avoiding O(queue.len()) track clones on high-frequency position ticks.
    pub fn clone_without_queue(&self) -> Self {
        Self {
            current: self.current.clone(),
            queue: Arc::new(Vec::new()),
            queue_version: self.queue_version,
            current_index: self.current_index,
            shuffle_order: Arc::clone(&self.shuffle_order),
            source_label: self.source_label.clone(),
            is_playing: self.is_playing,
            is_buffering: self.is_buffering,
            position_ms: self.position_ms,
            buffered_ms: self.buffered_ms,
            duration_ms: self.duration_ms,
            shuffle_enabled: self.shuffle_enabled,
            repeat_mode: self.repeat_mode,
            speed: self.speed,
            pitch: self.pitch,
            stream: self.stream.clone(),
            error: self.error.clone(),
            sleep_remaining_ms: self.sleep_remaining_ms,
            sleep_minutes: self.sleep_minutes,
            bitrate_kbps: self.bitrate_kbps,
            volume: self.volume,
            output_format: self.output_format.clone(),
            output_is_float: self.output_is_float,
        }
    }
}
