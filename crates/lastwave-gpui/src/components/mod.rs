pub mod ambient;
pub mod artwork;
pub mod context_menu;
pub mod media_card;
pub mod modal_host;
pub mod motion;
pub mod scroll;
pub mod slider;
pub mod toast_host;
pub mod track_row;
pub mod video_surface;
pub mod yt_login;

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
