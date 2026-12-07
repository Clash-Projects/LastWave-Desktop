//! Native canvas / motion-art video surface.
//!
//! A visual-only libmpv deck renders into a Win32 child window created inside
//! the GPUI window. Nothing is read back to the CPU and no frame ever enters
//! GPUI's sprite atlas, so a looping canvas costs one GPU surface instead of a
//! stream of `RenderImage`s.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{Bounds, Pixels, Window};

use lastwave_core::{
    audio::{
        playback_service::{DeckConfig, LibmpvDeckFactory, MpvDeck, MpvDeckFactory},
        video_window::VideoWindow,
    },
    integrations::artwork::animated_artwork_service::AnimatedArtworkQuery,
    models::stream_models::PlayableTrack,
    state::AppState,
};

/// Returns the raw Win32 HWND behind a GPUI window, if there is one.
pub fn window_hwnd(window: &Window) -> Option<isize> {
    // `Window` also has an inherent `window_handle()` returning an
    // `AnyWindowHandle`, so call the raw-window-handle trait explicitly.
    let handle = raw_window_handle::HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        raw_window_handle::RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
        _ => None,
    }
}

pub struct VideoSurface {
    deck: Arc<dyn MpvDeck>,
    child: VideoWindow,
    current_url: String,
    disposed: bool,
}

impl VideoSurface {
    /// Creates the child window and the visual-only mpv deck inside it.
    /// `with_audio` makes this the full music-video deck (it plays the video's
    /// soundtrack); otherwise it is a muted canvas loop.
    pub fn new(parent: isize, with_audio: bool) -> Option<Self> {
        let child = VideoWindow::new(parent)?;
        let config = if with_audio {
            // shortcut: plays on the default output device, not the user's picked one; pass the device if users report it.
            DeckConfig::music_video(child.hwnd(), String::new(), String::new())
        } else {
            DeckConfig::video(child.hwnd(), String::new())
        };
        let deck = LibmpvDeckFactory.create(config).ok()?;
        // GPUI composites above child windows and draws lyrics over the
        // video, so mouse input must fall through mpv's window to GPUI.
        let _ = deck.set_property("input-cursor-passthrough", "yes");
        Some(Self {
            deck,
            child,
            current_url: String::new(),
            disposed: false,
        })
    }

    /// Starts (or switches to) a muted video URL. `start` seeks into the
    /// stream (music videos start at the audio position); `looping` is for
    /// short canvas loops.
    pub fn play(
        &mut self,
        url: &str,
        headers: &HashMap<String, String>,
        start: Option<std::time::Duration>,
        looping: bool,
    ) {
        let url = url.trim();
        if url.is_empty() || self.current_url == url || self.disposed {
            return;
        }
        self.current_url = url.to_string();
        let _ = self
            .deck
            .set_property("loop-file", if looping { "inf" } else { "no" });
        let _ = self.deck.open(url, headers, start, true);
    }

    /// Positions the native surface over the GPUI placeholder.
    pub fn set_bounds(&mut self, bounds: Bounds<Pixels>, scale: f32, radius: f32) {
        if self.disposed {
            return;
        }
        let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
        let x = (f32::from(bounds.origin.x) * scale).round() as i32;
        let y = (f32::from(bounds.origin.y) * scale).round() as i32;
        let w = (f32::from(bounds.size.width) * scale).round() as i32;
        let h = (f32::from(bounds.size.height) * scale).round() as i32;
        if w <= 1 || h <= 1 {
            self.child.set_visible(false);
            return;
        }
        self.child.set_bounds(x, y, w, h, (radius * scale).round() as i32);
    }

    /// Current playback position of the video deck.
    pub fn position(&self) -> Option<std::time::Duration> {
        if self.disposed {
            return None;
        }
        let secs: f64 = self.deck.get_property("time-pos")?.trim().parse().ok()?;
        (secs.is_finite() && secs >= 0.0).then(|| std::time::Duration::from_secs_f64(secs))
    }

    /// Fill the surface and crop the overflow (CSS `object-fit: cover`)
    /// instead of letterboxing.
    pub fn set_cover(&self, cover: bool) {
        if !self.disposed {
            let _ = self.deck.set_property("panscan", if cover { "1.0" } else { "0.0" });
        }
    }

    pub fn seek(&self, to: std::time::Duration) {
        if !self.disposed {
            let _ = self.deck.seek(to);
        }
    }

    pub fn set_paused(&self, paused: bool) {
        if !self.disposed {
            let _ = self.deck.set_property("pause", if paused { "yes" } else { "no" });
        }
    }

    pub fn set_volume(&self, volume: f64) {
        if !self.disposed {
            let _ = self.deck.set_volume(volume);
        }
    }

    pub fn dispose(&mut self) {
        if self.disposed {
            return;
        }
        self.disposed = true;
        self.child.set_visible(false);
        self.deck.dispose();
        self.current_url.clear();
    }
}

impl Drop for VideoSurface {
    fn drop(&mut self) {
        self.dispose();
    }
}

/// A resolved motion source for a track.
pub struct MotionSource {
    pub url: String,
    pub label: &'static str,
    pub headers: HashMap<String, String>,
    /// Short canvas loops repeat; a music video plays once.
    pub looping: bool,
}

/// Fallback ladder: music video (when asked) -> canvas / animated artwork ->
/// `None` (the caller shows static artwork).
pub async fn resolve_motion(
    state: Arc<AppState>,
    track: PlayableTrack,
    include_music_video: bool,
) -> Option<MotionSource> {
    let spotify_enabled = state.prefs.spotify_canvas_enabled();
    let prefer_spotify = state.prefs.prefer_spotify_canvas();
    let query = AnimatedArtworkQuery::new(&track.artist, &track.album, &track.title);
    let album_opt = (!track.album.trim().is_empty()).then(|| track.album.clone());
    let duration_ms = track.duration_ms;
    let duration_secs = (duration_ms > 0).then_some(duration_ms / 1000);

    let music_video_fut = async {
        if !include_music_video {
            return Vec::new();
        }
        state
            .tube
            .resolve_music_video_for_track(
                &track.video_id,
                Some(&track.title),
                Some(&track.artist),
                duration_secs,
            )
            .await
    };
    let canvas_fut = async {
        let (animated, spotify) = if spotify_enabled {
            let (a, s) = tokio::join!(
                state.animated_artwork.lookup(&query),
                state
                    .spotify_api
                    .canvas(&track.title, &track.artist, duration_ms, album_opt.as_deref())
            );
            (a, Some(s))
        } else {
            (state.animated_artwork.lookup(&query).await, None)
        };
        let anim_url = animated
            .as_ref()
            .map(|a| a.url.trim().to_string())
            .filter(|u| !u.is_empty());
        let sp_url = spotify
            .as_ref()
            .and_then(|r| r.clip.as_ref())
            .map(|c| c.url.trim().to_string())
            .filter(|u| !u.is_empty());
        if prefer_spotify {
            match (sp_url, anim_url) {
                (Some(u), _) => Some((u, "Spotify Canvas")),
                (None, Some(a)) => Some((a, "Motion Art")),
                _ => None,
            }
        } else {
            match (anim_url, sp_url) {
                (Some(a), _) => Some((a, "Motion Art")),
                (None, Some(u)) => Some((u, "Spotify Canvas")),
                _ => None,
            }
        }
    };

    let (video_streams, canvas) = tokio::join!(music_video_fut, canvas_fut);
    // Highest stream within the chosen quality (0 = Auto, the highest);
    // the lowest one if every stream is above the cap.
    let cap = state.prefs.video_quality();
    let streams: Vec<_> = video_streams
        .into_iter()
        .filter(|s| !s.url.trim().is_empty())
        .collect();
    let within = streams
        .iter()
        .filter(|s| cap <= 0 || i64::from(s.height) <= cap)
        .max_by_key(|s| s.height)
        .or_else(|| streams.iter().min_by_key(|s| s.height))
        .cloned();
    if let Some(stream) = within {
        return Some(MotionSource {
            url: stream.url,
            label: "Music Video",
            headers: stream.request_headers,
            looping: false,
        });
    }
    canvas.map(|(url, label)| MotionSource {
        url,
        label,
        headers: HashMap::new(),
        looping: true,
    })
}
