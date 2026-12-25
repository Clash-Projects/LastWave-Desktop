pub mod ambient;
pub mod artwork;
pub mod context_menu;
pub mod controls;
pub mod detail_hero;
pub mod empty_state;
pub mod media_card;
pub mod modal_host;
pub mod motion;
pub mod painter;
pub mod palette;
pub mod scroll;
pub mod slider;
pub mod swipe;
pub mod toast_host;
pub mod track_row;
pub mod typography;
pub mod video_surface;
pub mod virtual_rows;
pub mod yt_login;

use gpui::{div, prelude::*, px, AnyElement, Rgba};

/// Three-bar playing indicator (reference `.lw-eq-bars`), frozen at the
/// reference resting shape: the web animates it, but the GPUI performance
/// rule keeps continuous animation off.
pub fn eq_bars(color: Rgba, playing: bool) -> AnyElement {
    let heights = [7.0f32, 14.0, 9.8];
    let bar_color = if playing {
        color
    } else {
        crate::theme::with_alpha(color, 0.55)
    };
    div()
        .flex()
        .items_end()
        .justify_center()
        .gap(px(2.0))
        .h(px(14.0))
        .children(
            heights
                .into_iter()
                .map(move |h| div().w(px(3.0)).h(px(h)).rounded(px(1.5)).bg(bar_color)),
        )
        .into_any_element()
}

// One icon system for the whole app: resolve every glyph through
// `WaveIcon` + `AppTheme::icon` so JSON overrides apply everywhere.
#[allow(unused_imports)]
pub use crate::theme::{icon_box, IconSize, WaveIcon};
#[allow(unused_imports)]
pub use ambient::ambient_backdrop;
#[allow(unused_imports)]
pub use artwork::{artwork_tile, ArtworkCache};
pub use context_menu::ContextMenuOverlay;
pub use modal_host::ModalHost;
pub use scroll::{persistent_scroll, ScrollSurface};
#[allow(unused_imports)]
pub use slider::{WaveSlider, WaveSliderEvent, WaveSliderState};
pub use toast_host::ToastHost;
#[allow(unused_imports)]
pub use track_row::TrackRow;
