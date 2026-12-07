//! Native canvas / motion-art video surface.
//!
//! A visual-only libmpv deck renders into a Win32 child window created inside
//! the GPUI window. Nothing is read back to the CPU and no frame ever enters
//! GPUI's sprite atlas, so a looping canvas costs one GPU surface instead of a
//! stream of `RenderImage`s.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{Bounds, Pixels, Window};
use lastwave_core::audio::{
    playback_service::{DeckConfig, LibmpvDeckFactory, MpvDeck, MpvDeckFactory},
    video_window::VideoWindow,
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
    pub fn new(parent: isize) -> Option<Self> {
        let child = VideoWindow::new(parent)?;
        let deck = LibmpvDeckFactory
            .create(DeckConfig::video(child.hwnd(), String::new()))
            .ok()?;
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
