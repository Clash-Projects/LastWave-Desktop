//! English source catalog. Keys are the stable API; the text can change
//! freely. Grouped by surface with `nav.`, `dock.`, `titlebar.` prefixes.

pub fn lookup(key: &str) -> Option<&'static str> {
    Some(match key {
        // Navigation rail
        "nav.home" => "Home",
        "nav.stats" => "Stats",
        "nav.search" => "Search",
        "nav.podcasts" => "Podcasts",
        "nav.playlists" => "Playlists",
        "nav.library" => "Library",
        "nav.store" => "Store",
        "nav.jam" => "Jam",
        "nav.settings" => "Settings",

        // Title bar
        "titlebar.toggle_navigation" => "Toggle navigation",
        "titlebar.back" => "Back",
        "titlebar.forward" => "Forward",
        "titlebar.search" => "Search",
        "titlebar.commands" => "Commands",
        "titlebar.commands_with_mod" => "Commands ({mod}+K)",
        "titlebar.menu" => "Menu",
        "titlebar.minimize" => "Minimize",
        "titlebar.maximize" => "Maximize",
        "titlebar.restore" => "Restore",
        "titlebar.close" => "Close",
        "titlebar.telegram" => "Telegram community",
        "titlebar.discord" => "Discord server",
        "titlebar.profile" => "Profile & Integrations",
        "titlebar.recent" => "Recent",
        "titlebar.see_all" => "Open Search page",

        // Player dock
        "dock.now_playing" => "Open Now Playing",
        "dock.nothing_playing" => "Nothing playing",
        "dock.pick_something" => "Pick something to start",
        "dock.like" => "Like",
        "dock.unlike" => "Unlike",
        "dock.more" => "More track options",
        "dock.shuffle" => "Shuffle",
        "dock.previous" => "Previous",
        "dock.next" => "Next",
        "dock.play" => "Play",
        "dock.pause" => "Pause",
        "dock.repeat" => "Repeat",
        "dock.queue" => "Queue",
        "dock.equalizer" => "Equalizer",
        "dock.mute" => "Mute",
        "dock.unmute" => "Unmute",
        "dock.volume" => "Volume",
        "dock.now_playing_hint" => "Now Playing",
        "dock.mini_player" => "Mini player",
        "dock.more_controls" => "More playback controls",
        "dock.add_to_queue" => "Add to queue",

        // Common
        "common.refresh" => "Refresh",
        "common.loading" => "Loading...",
        "common.clear" => "Clear",
        "common.close" => "Close",
        "common.cancel" => "Cancel",
        "common.save" => "Save",
        _ => return None,
    })
}
