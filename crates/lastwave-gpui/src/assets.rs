//! Embedded icon assets served to GPUI.
//!
//! GPUI resolves `svg()` elements through the registered `AssetSource`.
//! Phosphor is the default pack (Regular for idle, Fill for active and
//! transport); the Solar duotone pack stays available as an optional
//! secondary pack selected through the JSON icon map. Everything is
//! compiled into the binary, so icons work in portable and installed
//! builds without extra files.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

/// Serves the bundled icon packs to the GPUI renderer.
pub struct IconAssets;

impl AssetSource for IconAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(match path {
            "icons/phosphor/activity.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/activity.svg"
            ))),
            "icons/phosphor/add_to_queue.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/add_to_queue.svg"
            ))),
            "icons/phosphor/album.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/album.svg"
            ))),
            "icons/phosphor/album_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/album_fill.svg"
            ))),
            "icons/phosphor/alert.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/alert.svg"
            ))),
            "icons/phosphor/arrow_left.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/arrow_left.svg"
            ))),
            "icons/phosphor/arrow_right.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/arrow_right.svg"
            ))),
            "icons/phosphor/artist.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/artist.svg"
            ))),
            "icons/phosphor/artist_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/artist_fill.svg"
            ))),
            "icons/phosphor/blocked.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/blocked.svg"
            ))),
            "icons/phosphor/bookmark.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/bookmark.svg"
            ))),
            "icons/phosphor/brush.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/brush.svg"
            ))),
            "icons/phosphor/bug.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/bug.svg"
            ))),
            "icons/phosphor/check.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/check.svg"
            ))),
            "icons/phosphor/check_list.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/check_list.svg"
            ))),
            "icons/phosphor/chevron_down.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/chevron_down.svg"
            ))),
            "icons/phosphor/chevron_left.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/chevron_left.svg"
            ))),
            "icons/phosphor/chevron_right.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/chevron_right.svg"
            ))),
            "icons/phosphor/chevron_up.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/chevron_up.svg"
            ))),
            "icons/phosphor/chrome_maximize.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/chrome_maximize.svg"
            ))),
            "icons/phosphor/chrome_minimize.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/chrome_minimize.svg"
            ))),
            "icons/phosphor/chrome_restore.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/chrome_restore.svg"
            ))),
            "icons/phosphor/clear.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/clear.svg"
            ))),
            "icons/phosphor/clock.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/clock.svg"
            ))),
            "icons/phosphor/close.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/close.svg"
            ))),
            "icons/phosphor/cloud.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/cloud.svg"
            ))),
            "icons/phosphor/command.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/command.svg"
            ))),
            "icons/phosphor/compass.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/compass.svg"
            ))),
            "icons/phosphor/contact.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/contact.svg"
            ))),
            "icons/phosphor/contact_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/contact_fill.svg"
            ))),
            "icons/phosphor/copy.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/copy.svg"
            ))),
            "icons/phosphor/down.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/down.svg"
            ))),
            "icons/phosphor/download.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/download.svg"
            ))),
            "icons/phosphor/download_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/download_fill.svg"
            ))),
            "icons/phosphor/drive.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/drive.svg"
            ))),
            "icons/phosphor/edit.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/edit.svg"
            ))),
            "icons/phosphor/eq.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/eq.svg"
            ))),
            "icons/phosphor/error.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/error.svg"
            ))),
            "icons/phosphor/exit_fullscreen.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/exit_fullscreen.svg"
            ))),
            "icons/phosphor/expand.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/expand.svg"
            ))),
            "icons/phosphor/external.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/external.svg"
            ))),
            "icons/phosphor/folder.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/folder.svg"
            ))),
            "icons/phosphor/folder_open.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/folder_open.svg"
            ))),
            "icons/phosphor/font_size.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/font_size.svg"
            ))),
            "icons/phosphor/gauge.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/gauge.svg"
            ))),
            "icons/phosphor/genres.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/genres.svg"
            ))),
            "icons/phosphor/genres_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/genres_fill.svg"
            ))),
            "icons/phosphor/globe.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/globe.svg"
            ))),
            "icons/phosphor/globe_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/globe_fill.svg"
            ))),
            "icons/phosphor/gripper.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/gripper.svg"
            ))),
            "icons/phosphor/gripper_bar.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/gripper_bar.svg"
            ))),
            "icons/phosphor/headphones.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/headphones.svg"
            ))),
            "icons/phosphor/headphones_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/headphones_fill.svg"
            ))),
            "icons/phosphor/heart.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/heart.svg"
            ))),
            "icons/phosphor/heart_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/heart_fill.svg"
            ))),
            "icons/phosphor/heart_filled.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/heart_filled.svg"
            ))),
            "icons/phosphor/history.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/history.svg"
            ))),
            "icons/phosphor/history_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/history_fill.svg"
            ))),
            "icons/phosphor/home.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/home.svg"
            ))),
            "icons/phosphor/home_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/home_fill.svg"
            ))),
            "icons/phosphor/info.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/info.svg"
            ))),
            "icons/phosphor/jam.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/jam.svg"
            ))),
            "icons/phosphor/jam_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/jam_fill.svg"
            ))),
            "icons/phosphor/layers.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/layers.svg"
            ))),
            "icons/phosphor/library.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/library.svg"
            ))),
            "icons/phosphor/library_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/library_fill.svg"
            ))),
            "icons/phosphor/link.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/link.svg"
            ))),
            "icons/phosphor/list.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/list.svg"
            ))),
            "icons/phosphor/locale_language.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/locale_language.svg"
            ))),
            "icons/phosphor/lock.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/lock.svg"
            ))),
            "icons/phosphor/lyrics.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/lyrics.svg"
            ))),
            "icons/phosphor/maximize.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/maximize.svg"
            ))),
            "icons/phosphor/mini_contract.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/mini_contract.svg"
            ))),
            "icons/phosphor/mini_player.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/mini_player.svg"
            ))),
            "icons/phosphor/minimize.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/minimize.svg"
            ))),
            "icons/phosphor/mixes.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/mixes.svg"
            ))),
            "icons/phosphor/mixes_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/mixes_fill.svg"
            ))),
            "icons/phosphor/moon.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/moon.svg"
            ))),
            "icons/phosphor/more.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/more.svg"
            ))),
            "icons/phosphor/music.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/music.svg"
            ))),
            "icons/phosphor/next.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/next.svg"
            ))),
            "icons/phosphor/palette.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/palette.svg"
            ))),
            "icons/phosphor/panel_left.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/panel_left.svg"
            ))),
            "icons/phosphor/pause.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/pause.svg"
            ))),
            "icons/phosphor/photo.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/photo.svg"
            ))),
            "icons/phosphor/pin.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/pin.svg"
            ))),
            "icons/phosphor/pinned.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/pinned.svg"
            ))),
            "icons/phosphor/play.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/play.svg"
            ))),
            "icons/phosphor/playlists.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/playlists.svg"
            ))),
            "icons/phosphor/playlists_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/playlists_fill.svg"
            ))),
            "icons/phosphor/plugin.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/plugin.svg"
            ))),
            "icons/phosphor/plugin_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/plugin_fill.svg"
            ))),
            "icons/phosphor/plus.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/plus.svg"
            ))),
            "icons/phosphor/podcast.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/podcast.svg"
            ))),
            "icons/phosphor/podcast_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/podcast_fill.svg"
            ))),
            "icons/phosphor/prev.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/prev.svg"
            ))),
            "icons/phosphor/queue.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/queue.svg"
            ))),
            "icons/phosphor/radio.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/radio.svg"
            ))),
            "icons/phosphor/reading_mode.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/reading_mode.svg"
            ))),
            "icons/phosphor/refresh.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/refresh.svg"
            ))),
            "icons/phosphor/remove.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/remove.svg"
            ))),
            "icons/phosphor/repeat.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/repeat.svg"
            ))),
            "icons/phosphor/repeat_one.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/repeat_one.svg"
            ))),
            "icons/phosphor/reset.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/reset.svg"
            ))),
            "icons/phosphor/search.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/search.svg"
            ))),
            "icons/phosphor/search_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/search_fill.svg"
            ))),
            "icons/phosphor/settings.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/settings.svg"
            ))),
            "icons/phosphor/settings_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/settings_fill.svg"
            ))),
            "icons/phosphor/share.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/share.svg"
            ))),
            "icons/phosphor/shuffle.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/shuffle.svg"
            ))),
            "icons/phosphor/sort.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/sort.svg"
            ))),
            "icons/phosphor/sort_down.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/sort_down.svg"
            ))),
            "icons/phosphor/sort_up.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/sort_up.svg"
            ))),
            "icons/phosphor/sparkles.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/sparkles.svg"
            ))),
            "icons/phosphor/speaker.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/speaker.svg"
            ))),
            "icons/phosphor/star.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/star.svg"
            ))),
            "icons/phosphor/star_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/star_fill.svg"
            ))),
            "icons/phosphor/star_filled.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/star_filled.svg"
            ))),
            "icons/phosphor/stats.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/stats.svg"
            ))),
            "icons/phosphor/stats_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/stats_fill.svg"
            ))),
            "icons/phosphor/store.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/store.svg"
            ))),
            "icons/phosphor/store_fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/store_fill.svg"
            ))),
            "icons/phosphor/stream_path.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/stream_path.svg"
            ))),
            "icons/phosphor/sun.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/sun.svg"
            ))),
            "icons/phosphor/sync.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/sync.svg"
            ))),
            "icons/phosphor/terminal.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/terminal.svg"
            ))),
            "icons/phosphor/trash.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/trash.svg"
            ))),
            "icons/phosphor/unlock.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/unlock.svg"
            ))),
            "icons/phosphor/unpin.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/unpin.svg"
            ))),
            "icons/phosphor/upload.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/upload.svg"
            ))),
            "icons/phosphor/video.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/video.svg"
            ))),
            "icons/phosphor/visualizer.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/visualizer.svg"
            ))),
            "icons/phosphor/volume.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/volume.svg"
            ))),
            "icons/phosphor/volume_high.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/volume_high.svg"
            ))),
            "icons/phosphor/volume_low.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/volume_low.svg"
            ))),
            "icons/phosphor/volume_mute.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/volume_mute.svg"
            ))),
            "icons/phosphor/wand.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/phosphor/wand.svg"
            ))),
            "icons/solar/activity.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/activity.svg"
            ))),
            "icons/solar/add_to_queue.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/add_to_queue.svg"
            ))),
            "icons/solar/album.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/album.svg"
            ))),
            "icons/solar/alert.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/alert.svg"
            ))),
            "icons/solar/arrow_left.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/arrow_left.svg"
            ))),
            "icons/solar/arrow_right.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/arrow_right.svg"
            ))),
            "icons/solar/artist.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/artist.svg"
            ))),
            "icons/solar/blocked.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/blocked.svg"
            ))),
            "icons/solar/bookmark.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/bookmark.svg"
            ))),
            "icons/solar/brush.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/brush.svg"
            ))),
            "icons/solar/bug.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/bug.svg"
            ))),
            "icons/solar/check.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/check.svg"
            ))),
            "icons/solar/check_list.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/check_list.svg"
            ))),
            "icons/solar/chevron_down.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/chevron_down.svg"
            ))),
            "icons/solar/chevron_left.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/chevron_left.svg"
            ))),
            "icons/solar/chevron_right.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/chevron_right.svg"
            ))),
            "icons/solar/chevron_up.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/chevron_up.svg"
            ))),
            "icons/solar/chrome_maximize.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/chrome_maximize.svg"
            ))),
            "icons/solar/chrome_minimize.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/chrome_minimize.svg"
            ))),
            "icons/solar/chrome_restore.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/chrome_restore.svg"
            ))),
            "icons/solar/clear.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/clear.svg"
            ))),
            "icons/solar/clock.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/clock.svg"
            ))),
            "icons/solar/close.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/close.svg"
            ))),
            "icons/solar/cloud.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/cloud.svg"
            ))),
            "icons/solar/command.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/command.svg"
            ))),
            "icons/solar/compass.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/compass.svg"
            ))),
            "icons/solar/contact.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/contact.svg"
            ))),
            "icons/solar/copy.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/copy.svg"
            ))),
            "icons/solar/down.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/down.svg"
            ))),
            "icons/solar/download.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/download.svg"
            ))),
            "icons/solar/drive.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/drive.svg"
            ))),
            "icons/solar/edit.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/edit.svg"
            ))),
            "icons/solar/eq.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/eq.svg"
            ))),
            "icons/solar/error.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/error.svg"
            ))),
            "icons/solar/exit_fullscreen.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/exit_fullscreen.svg"
            ))),
            "icons/solar/expand.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/expand.svg"
            ))),
            "icons/solar/external.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/external.svg"
            ))),
            "icons/solar/folder.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/folder.svg"
            ))),
            "icons/solar/folder_open.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/folder_open.svg"
            ))),
            "icons/solar/font_size.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/font_size.svg"
            ))),
            "icons/solar/gauge.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/gauge.svg"
            ))),
            "icons/solar/genres.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/genres.svg"
            ))),
            "icons/solar/globe.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/globe.svg"
            ))),
            "icons/solar/gripper.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/gripper.svg"
            ))),
            "icons/solar/gripper_bar.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/gripper_bar.svg"
            ))),
            "icons/solar/headphones.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/headphones.svg"
            ))),
            "icons/solar/heart.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/heart.svg"
            ))),
            "icons/solar/heart_filled.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/heart_filled.svg"
            ))),
            "icons/solar/history.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/history.svg"
            ))),
            "icons/solar/home.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/home.svg"
            ))),
            "icons/solar/info.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/info.svg"
            ))),
            "icons/solar/jam.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/jam.svg"
            ))),
            "icons/solar/layers.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/layers.svg"
            ))),
            "icons/solar/library.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/library.svg"
            ))),
            "icons/solar/link.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/link.svg"
            ))),
            "icons/solar/list.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/list.svg"
            ))),
            "icons/solar/locale_language.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/locale_language.svg"
            ))),
            "icons/solar/lock.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/lock.svg"
            ))),
            "icons/solar/lyrics.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/lyrics.svg"
            ))),
            "icons/solar/maximize.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/maximize.svg"
            ))),
            "icons/solar/mini_contract.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/mini_contract.svg"
            ))),
            "icons/solar/mini_player.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/mini_player.svg"
            ))),
            "icons/solar/minimize.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/minimize.svg"
            ))),
            "icons/solar/mixes.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/mixes.svg"
            ))),
            "icons/solar/moon.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/moon.svg"
            ))),
            "icons/solar/more.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/more.svg"
            ))),
            "icons/solar/music.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/music.svg"
            ))),
            "icons/solar/next.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/next.svg"
            ))),
            "icons/solar/palette.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/palette.svg"
            ))),
            "icons/solar/panel_left.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/panel_left.svg"
            ))),
            "icons/solar/pause.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/pause.svg"
            ))),
            "icons/solar/photo.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/photo.svg"
            ))),
            "icons/solar/pin.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/pin.svg"
            ))),
            "icons/solar/pinned.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/pinned.svg"
            ))),
            "icons/solar/play.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/play.svg"
            ))),
            "icons/solar/playlists.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/playlists.svg"
            ))),
            "icons/solar/plugin.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/plugin.svg"
            ))),
            "icons/solar/plus.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/plus.svg"
            ))),
            "icons/solar/podcast.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/podcast.svg"
            ))),
            "icons/solar/prev.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/prev.svg"
            ))),
            "icons/solar/queue.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/queue.svg"
            ))),
            "icons/solar/radio.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/radio.svg"
            ))),
            "icons/solar/reading_mode.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/reading_mode.svg"
            ))),
            "icons/solar/refresh.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/refresh.svg"
            ))),
            "icons/solar/remove.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/remove.svg"
            ))),
            "icons/solar/repeat.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/repeat.svg"
            ))),
            "icons/solar/repeat_one.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/repeat_one.svg"
            ))),
            "icons/solar/reset.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/reset.svg"
            ))),
            "icons/solar/search.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/search.svg"
            ))),
            "icons/solar/settings.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/settings.svg"
            ))),
            "icons/solar/share.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/share.svg"
            ))),
            "icons/solar/shuffle.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/shuffle.svg"
            ))),
            "icons/solar/sort.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/sort.svg"
            ))),
            "icons/solar/sort_down.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/sort_down.svg"
            ))),
            "icons/solar/sort_up.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/sort_up.svg"
            ))),
            "icons/solar/sparkles.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/sparkles.svg"
            ))),
            "icons/solar/speaker.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/speaker.svg"
            ))),
            "icons/solar/star.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/star.svg"
            ))),
            "icons/solar/star_filled.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/star_filled.svg"
            ))),
            "icons/solar/stats.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/stats.svg"
            ))),
            "icons/solar/store.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/store.svg"
            ))),
            "icons/solar/stream_path.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/stream_path.svg"
            ))),
            "icons/solar/sun.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/sun.svg"
            ))),
            "icons/solar/sync.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/sync.svg"
            ))),
            "icons/solar/terminal.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/terminal.svg"
            ))),
            "icons/solar/trash.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/trash.svg"
            ))),
            "icons/solar/unlock.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/unlock.svg"
            ))),
            "icons/solar/unpin.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/unpin.svg"
            ))),
            "icons/solar/upload.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/upload.svg"
            ))),
            "icons/solar/video.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/video.svg"
            ))),
            "icons/solar/visualizer.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/visualizer.svg"
            ))),
            "icons/solar/volume.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/volume.svg"
            ))),
            "icons/solar/volume_high.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/volume_high.svg"
            ))),
            "icons/solar/volume_low.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/volume_low.svg"
            ))),
            "icons/solar/volume_mute.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/volume_mute.svg"
            ))),
            "icons/solar/wand.svg" => Some(Cow::Borrowed(include_bytes!(
                "../../../assets/icons/solar/wand.svg"
            ))),
            _ => None,
        })
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let path = path.trim_end_matches('/');
        if path == "icons/phosphor" {
            return Ok(vec![
                "activity.svg".into(),
                "add_to_queue.svg".into(),
                "album.svg".into(),
                "album_fill.svg".into(),
                "alert.svg".into(),
                "arrow_left.svg".into(),
                "arrow_right.svg".into(),
                "artist.svg".into(),
                "artist_fill.svg".into(),
                "blocked.svg".into(),
                "bookmark.svg".into(),
                "brush.svg".into(),
                "bug.svg".into(),
                "check.svg".into(),
                "check_list.svg".into(),
                "chevron_down.svg".into(),
                "chevron_left.svg".into(),
                "chevron_right.svg".into(),
                "chevron_up.svg".into(),
                "chrome_maximize.svg".into(),
                "chrome_minimize.svg".into(),
                "chrome_restore.svg".into(),
                "clear.svg".into(),
                "clock.svg".into(),
                "close.svg".into(),
                "cloud.svg".into(),
                "command.svg".into(),
                "compass.svg".into(),
                "contact.svg".into(),
                "contact_fill.svg".into(),
                "copy.svg".into(),
                "down.svg".into(),
                "download.svg".into(),
                "download_fill.svg".into(),
                "drive.svg".into(),
                "edit.svg".into(),
                "eq.svg".into(),
                "error.svg".into(),
                "exit_fullscreen.svg".into(),
                "expand.svg".into(),
                "external.svg".into(),
                "folder.svg".into(),
                "folder_open.svg".into(),
                "font_size.svg".into(),
                "gauge.svg".into(),
                "genres.svg".into(),
                "genres_fill.svg".into(),
                "globe.svg".into(),
                "globe_fill.svg".into(),
                "gripper.svg".into(),
                "gripper_bar.svg".into(),
                "headphones.svg".into(),
                "headphones_fill.svg".into(),
                "heart.svg".into(),
                "heart_fill.svg".into(),
                "heart_filled.svg".into(),
                "history.svg".into(),
                "history_fill.svg".into(),
                "home.svg".into(),
                "home_fill.svg".into(),
                "info.svg".into(),
                "jam.svg".into(),
                "jam_fill.svg".into(),
                "layers.svg".into(),
                "library.svg".into(),
                "library_fill.svg".into(),
                "link.svg".into(),
                "list.svg".into(),
                "locale_language.svg".into(),
                "lock.svg".into(),
                "lyrics.svg".into(),
                "maximize.svg".into(),
                "mini_contract.svg".into(),
                "mini_player.svg".into(),
                "minimize.svg".into(),
                "mixes.svg".into(),
                "mixes_fill.svg".into(),
                "moon.svg".into(),
                "more.svg".into(),
                "music.svg".into(),
                "next.svg".into(),
                "palette.svg".into(),
                "panel_left.svg".into(),
                "pause.svg".into(),
                "photo.svg".into(),
                "pin.svg".into(),
                "pinned.svg".into(),
                "play.svg".into(),
                "playlists.svg".into(),
                "playlists_fill.svg".into(),
                "plugin.svg".into(),
                "plugin_fill.svg".into(),
                "plus.svg".into(),
                "podcast.svg".into(),
                "podcast_fill.svg".into(),
                "prev.svg".into(),
                "queue.svg".into(),
                "radio.svg".into(),
                "reading_mode.svg".into(),
                "refresh.svg".into(),
                "remove.svg".into(),
                "repeat.svg".into(),
                "repeat_one.svg".into(),
                "reset.svg".into(),
                "search.svg".into(),
                "search_fill.svg".into(),
                "settings.svg".into(),
                "settings_fill.svg".into(),
                "share.svg".into(),
                "shuffle.svg".into(),
                "sort.svg".into(),
                "sort_down.svg".into(),
                "sort_up.svg".into(),
                "sparkles.svg".into(),
                "speaker.svg".into(),
                "star.svg".into(),
                "star_fill.svg".into(),
                "star_filled.svg".into(),
                "stats.svg".into(),
                "stats_fill.svg".into(),
                "store.svg".into(),
                "store_fill.svg".into(),
                "stream_path.svg".into(),
                "sun.svg".into(),
                "sync.svg".into(),
                "terminal.svg".into(),
                "trash.svg".into(),
                "unlock.svg".into(),
                "unpin.svg".into(),
                "upload.svg".into(),
                "video.svg".into(),
                "visualizer.svg".into(),
                "volume.svg".into(),
                "volume_high.svg".into(),
                "volume_low.svg".into(),
                "volume_mute.svg".into(),
                "wand.svg".into(),
            ]);
        }
        if path == "icons/solar" {
            return Ok(vec![
                "activity.svg".into(),
                "add_to_queue.svg".into(),
                "album.svg".into(),
                "alert.svg".into(),
                "arrow_left.svg".into(),
                "arrow_right.svg".into(),
                "artist.svg".into(),
                "blocked.svg".into(),
                "bookmark.svg".into(),
                "brush.svg".into(),
                "bug.svg".into(),
                "check.svg".into(),
                "check_list.svg".into(),
                "chevron_down.svg".into(),
                "chevron_left.svg".into(),
                "chevron_right.svg".into(),
                "chevron_up.svg".into(),
                "chrome_maximize.svg".into(),
                "chrome_minimize.svg".into(),
                "chrome_restore.svg".into(),
                "clear.svg".into(),
                "clock.svg".into(),
                "close.svg".into(),
                "cloud.svg".into(),
                "command.svg".into(),
                "compass.svg".into(),
                "contact.svg".into(),
                "copy.svg".into(),
                "down.svg".into(),
                "download.svg".into(),
                "drive.svg".into(),
                "edit.svg".into(),
                "eq.svg".into(),
                "error.svg".into(),
                "exit_fullscreen.svg".into(),
                "expand.svg".into(),
                "external.svg".into(),
                "folder.svg".into(),
                "folder_open.svg".into(),
                "font_size.svg".into(),
                "gauge.svg".into(),
                "genres.svg".into(),
                "globe.svg".into(),
                "gripper.svg".into(),
                "gripper_bar.svg".into(),
                "headphones.svg".into(),
                "heart.svg".into(),
                "heart_filled.svg".into(),
                "history.svg".into(),
                "home.svg".into(),
                "info.svg".into(),
                "jam.svg".into(),
                "layers.svg".into(),
                "library.svg".into(),
                "link.svg".into(),
                "list.svg".into(),
                "locale_language.svg".into(),
                "lock.svg".into(),
                "lyrics.svg".into(),
                "maximize.svg".into(),
                "mini_contract.svg".into(),
                "mini_player.svg".into(),
                "minimize.svg".into(),
                "mixes.svg".into(),
                "moon.svg".into(),
                "more.svg".into(),
                "music.svg".into(),
                "next.svg".into(),
                "palette.svg".into(),
                "panel_left.svg".into(),
                "pause.svg".into(),
                "photo.svg".into(),
                "pin.svg".into(),
                "pinned.svg".into(),
                "play.svg".into(),
                "playlists.svg".into(),
                "plugin.svg".into(),
                "plus.svg".into(),
                "podcast.svg".into(),
                "prev.svg".into(),
                "queue.svg".into(),
                "radio.svg".into(),
                "reading_mode.svg".into(),
                "refresh.svg".into(),
                "remove.svg".into(),
                "repeat.svg".into(),
                "repeat_one.svg".into(),
                "reset.svg".into(),
                "search.svg".into(),
                "settings.svg".into(),
                "share.svg".into(),
                "shuffle.svg".into(),
                "sort.svg".into(),
                "sort_down.svg".into(),
                "sort_up.svg".into(),
                "sparkles.svg".into(),
                "speaker.svg".into(),
                "star.svg".into(),
                "star_filled.svg".into(),
                "stats.svg".into(),
                "store.svg".into(),
                "stream_path.svg".into(),
                "sun.svg".into(),
                "sync.svg".into(),
                "terminal.svg".into(),
                "trash.svg".into(),
                "unlock.svg".into(),
                "unpin.svg".into(),
                "upload.svg".into(),
                "video.svg".into(),
                "visualizer.svg".into(),
                "volume.svg".into(),
                "volume_high.svg".into(),
                "volume_low.svg".into(),
                "volume_mute.svg".into(),
                "wand.svg".into(),
            ]);
        }
        Ok(Vec::new())
    }
}
