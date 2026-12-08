use crate::components::ScrollSurface as _;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    div, prelude::*, px, AnyElement, Context, Entity, FontWeight, MouseButton, SharedString,
    Subscription, Window,
};
use gpui_component::{
    button::{Button, ButtonVariants as _},
    input::{InputEvent, InputState, TextInput},
    Sizable as _,
};
use lastwave_core::{
    integrations::stats::stats_providers::{compute_listening_stats, StatsPeriod},
    models::artist_parser::split_artist_credits,
    state::AppState,
    storage::app_database::PlayLog,
    CoreEvent,
};

use crate::{
    components::artwork::{artwork_tile, ArtworkCache},
    state::{AppHandle, ToastSeverity, TrackSummary},
    theme::{icon_box, icon_box_px, with_alpha, AppTheme, IconSize, WaveIcon},
};

const FALLBACK_SEC: i64 = 210;
const SESSION_GAP_SEC: i64 = 20 * 60;
const DAY_SECS: i64 = 86_400;
const PAGE_SIZE: usize = 50;
const OTHER_GENRE: &str = "Other";

const WEEKDAY_NAMES: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
const WEEKDAY_SHORT: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTH_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const MONTH_LONG: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

static GENRE_BACKFILL_RUNNING: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum StatsTab {
    Overview,
    Tracks,
    Artists,
    Albums,
    Genres,
    History,
}

impl StatsTab {
    const ALL: [Self; 6] = [
        Self::Overview,
        Self::Tracks,
        Self::Artists,
        Self::Albums,
        Self::Genres,
        Self::History,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Tracks => "tracks",
            Self::Artists => "artists",
            Self::Albums => "albums",
            Self::Genres => "genres",
            Self::History => "history",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Tracks => "Top Tracks",
            Self::Artists => "Top Artists",
            Self::Albums => "Top Albums",
            Self::Genres => "Genres",
            Self::History => "History",
        }
    }

    fn icon(self) -> WaveIcon {
        match self {
            Self::Overview => WaveIcon::Stats,
            Self::Tracks => WaveIcon::Music,
            Self::Artists => WaveIcon::Artist,
            Self::Albums => WaveIcon::Album,
            Self::Genres => WaveIcon::Genres,
            Self::History => WaveIcon::History,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PeriodId {
    Today,
    Days7,
    Days30,
    Days90,
    Days365,
    All,
}

impl PeriodId {
    const ALL: [Self; 6] = [
        Self::Today,
        Self::Days7,
        Self::Days30,
        Self::Days90,
        Self::Days365,
        Self::All,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Days7 => "7d",
            Self::Days30 => "30d",
            Self::Days90 => "90d",
            Self::Days365 => "365d",
            Self::All => "all",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Days7 => "7 Days",
            Self::Days30 => "30 Days",
            Self::Days90 => "90 Days",
            Self::Days365 => "12 Months",
            Self::All => "All Time",
        }
    }

    fn scope(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Days7 => "last 7 days",
            Self::Days30 => "last 30 days",
            Self::Days90 => "last 90 days",
            Self::Days365 => "last 12 months",
            Self::All => "all time",
        }
    }

    fn days(self) -> Option<i64> {
        match self {
            Self::Today => Some(1),
            Self::Days7 => Some(7),
            Self::Days30 => Some(30),
            Self::Days90 => Some(90),
            Self::Days365 => Some(365),
            Self::All => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SortKey {
    Plays,
    Time,
    Recent,
    Name,
}

impl SortKey {
    const ALL: [Self; 4] = [Self::Plays, Self::Time, Self::Recent, Self::Name];

    fn id(self) -> &'static str {
        match self {
            Self::Plays => "plays",
            Self::Time => "time",
            Self::Recent => "recent",
            Self::Name => "name",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Plays => "Plays",
            Self::Time => "Time",
            Self::Recent => "Recent",
            Self::Name => "A–Z",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TimelineMetric {
    Time,
    Plays,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RankKind {
    Track,
    Artist,
    Album,
}

#[derive(Clone, Debug)]
struct RankedItem {
    key: String,
    name: String,
    artist: String,
    album: String,
    plays: i64,
    seconds: i64,
    share: f64,
    rank: usize,
    prev_rank: Option<usize>,
    last_at: i64,
    is_new: bool,
}

#[derive(Clone, Debug)]
struct Totals {
    plays: i64,
    seconds: i64,
    estimated: bool,
    tracks: usize,
    artists: usize,
    albums: usize,
    active_days: usize,
}

#[derive(Clone, Debug)]
struct TimelineBucket {
    label: String,
    title: String,
    from: i64,
    to: i64,
    plays: i64,
    seconds: i64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TimelineUnit {
    Hour,
    Day,
    Week,
    Month,
}

impl TimelineUnit {
    fn subtitle(self) -> &'static str {
        match self {
            Self::Hour => "by hour · click a bar to inspect",
            Self::Day => "by day · click a bar to inspect",
            Self::Week => "by week · click a bar to inspect",
            Self::Month => "by month · click a bar to inspect",
        }
    }
}

#[derive(Clone, Debug)]
struct Persona {
    icon: WaveIcon,
    title: String,
    detail: String,
    strength: f64,
}

#[derive(Clone, Debug)]
struct StatsResult {
    range_from: i64,
    range_to: i64,
    has_prev: bool,
    totals: Totals,
    prev_totals: Option<Totals>,
    avg_seconds_per_active_day: f64,
    current_streak: i64,
    longest_streak_days: i64,
    longest_streak_end_day: i64,
    sessions_count: usize,
    sessions_avg_seconds: f64,
    sessions_longest_seconds: i64,
    hourly: [i64; 24],
    weekday_hour: [[i64; 24]; 7],
    weekday_totals: [i64; 7],
    peak_hour: i32,
    busiest_weekday: i32,
    biggest_day: Option<(i64, i64, i64)>,
    timeline_unit: TimelineUnit,
    timeline_buckets: Vec<TimelineBucket>,
    top_tracks: Vec<RankedItem>,
    top_artists: Vec<RankedItem>,
    top_albums: Vec<RankedItem>,
    new_artists: Vec<RankedItem>,
    new_tracks_count: usize,
    on_repeat: Option<(String, String, usize, i64)>,
    top_artist_share: f64,
    top_10_artist_share: f64,
    first_day_ever: Option<i64>,
    history: Vec<usize>,
}

#[derive(Clone, Debug)]
struct GenreStat {
    genre: String,
    plays: i64,
    seconds: i64,
    share: f64,
    rank: usize,
    tracks: usize,
    top_artists: Vec<String>,
}

#[derive(Clone, Debug)]
struct GenreStatsData {
    items: Vec<GenreStat>,
    total_plays: i64,
    covered: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SliceSelection {
    title: String,
    from: i64,
    to: i64,
    hour: Option<u8>,
    weekday: Option<u8>,
}

#[derive(Clone, Debug)]
struct CalendarCell {
    day: i64,
    plays: i64,
    future: bool,
}

#[derive(Clone, Debug)]
struct IndexedLog {
    log: PlayLog,
    tz_offset_secs: i64,
    day: Vec<i64>,
    hour: Vec<u8>,
    weekday: Vec<u8>,
    track_artists: Vec<Vec<String>>,
    first_track_play: Vec<Option<usize>>,
    first_artist_day: HashMap<String, i64>,
    first_album_day: HashMap<String, i64>,
    today_day: i64,
    active_date_strings: HashSet<String>,
}

// Pure Rust civil calendar helpers (Howard Hinnant algorithm)

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, usize, usize) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as usize;
    let m = (mp + if mp < 10 { 3 } else { -9 }) as usize;
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m, d)
}

fn local_day_and_hour(at_sec: i64, tz_offset_secs: i64) -> (i64, u8, u8) {
    let local = at_sec + tz_offset_secs;
    let day = local.div_euclid(DAY_SECS);
    let rem = local.rem_euclid(DAY_SECS);
    let hour = (rem / 3600) as u8;
    let weekday = ((day + 3).rem_euclid(7)) as u8; // 1970-01-01 was Thursday -> 0=Mon..6=Sun
    (day, hour, weekday)
}

fn format_day_short(day: i64) -> String {
    let (y, m, d) = civil_from_days(day);
    let mon = MONTH_SHORT
        .get(m.saturating_sub(1))
        .copied()
        .unwrap_or("Jan");
    format!("{mon} {d}, {y}")
}

fn format_day_month_day(day: i64) -> String {
    let (_, m, d) = civil_from_days(day);
    let mon = MONTH_SHORT
        .get(m.saturating_sub(1))
        .copied()
        .unwrap_or("Jan");
    format!("{mon} {d}")
}

fn format_day_long(day: i64) -> String {
    let (y, m, d) = civil_from_days(day);
    let wd = WEEKDAY_NAMES
        .get(((day + 3).rem_euclid(7)) as usize)
        .copied()
        .unwrap_or("Monday");
    let mon = MONTH_LONG
        .get(m.saturating_sub(1))
        .copied()
        .unwrap_or("January");
    format!("{wd}, {mon} {d}, {y}")
}

fn relative_day_label(day: i64, today_day: i64) -> String {
    let diff = today_day - day;
    if diff == 0 {
        return "Today".to_string();
    }
    if diff == 1 {
        return "Yesterday".to_string();
    }
    if (2..7).contains(&diff) {
        let wd = ((day + 3).rem_euclid(7)) as usize;
        return WEEKDAY_NAMES.get(wd).copied().unwrap_or("Day").to_string();
    }
    let (y, m, d) = civil_from_days(day);
    let wd = WEEKDAY_SHORT
        .get(((day + 3).rem_euclid(7)) as usize)
        .copied()
        .unwrap_or("Mon");
    let mon = MONTH_SHORT
        .get(m.saturating_sub(1))
        .copied()
        .unwrap_or("Jan");
    format!("{wd}, {mon} {d}, {y}")
}

fn format_clock(at_sec: i64, tz_offset_secs: i64) -> String {
    let local = at_sec + tz_offset_secs;
    let rem = local.rem_euclid(DAY_SECS);
    let h24 = rem / 3600;
    let min = (rem % 3600) / 60;
    let h12 = if h24 % 12 == 0 { 12 } else { h24 % 12 };
    let suffix = if h24 >= 12 { "PM" } else { "AM" };
    format!("{h12}:{min:02} {suffix}")
}

fn format_relative_time(at_sec: i64, now_sec: i64) -> String {
    let diff = (now_sec - at_sec).max(0);
    if diff < 60 {
        return "just now".to_string();
    }
    if diff < 3600 {
        return format!("{}m ago", diff / 60);
    }
    if diff < DAY_SECS {
        return format!("{}h ago", diff / 3600);
    }
    let days = diff / DAY_SECS;
    if days < 30 {
        return format!("{days}d ago");
    }
    let day = at_sec.div_euclid(DAY_SECS);
    format_day_short(day)
}

fn format_hour(h: i32) -> String {
    let h = h.rem_euclid(24);
    let suffix = if h >= 12 { "PM" } else { "AM" };
    let h12 = if h % 12 == 0 { 12 } else { h % 12 };
    format!("{h12}:00 {suffix}")
}

fn format_hour_short(h: i32) -> String {
    let h = h.rem_euclid(24);
    let suffix = if h >= 12 { "p" } else { "a" };
    let h12 = if h % 12 == 0 { 12 } else { h % 12 };
    format!("{h12}{suffix}")
}

fn day_phase(h: i32) -> &'static str {
    if h < 0 {
        return "—";
    }
    if !(5..22).contains(&h) {
        "Late night"
    } else if h < 12 {
        "Morning"
    } else if h < 17 {
        "Afternoon"
    } else {
        "Evening"
    }
}

fn format_duration(sec: i64, long: bool) -> String {
    let total_min = ((sec.max(0) as f64) / 60.0).round() as i64;
    if total_min < 60 {
        return if long {
            format!("{total_min} min")
        } else {
            format!("{total_min}m")
        };
    }
    let h = total_min / 60;
    let m = total_min % 60;
    if h >= 100 || m == 0 {
        format!("{h}h")
    } else {
        format!("{h}h {m}m")
    }
}

fn format_num(n: i64) -> String {
    let neg = n < 0;
    let s = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3 + 1);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    if neg {
        out.push('-');
    }
    out.chars().rev().collect()
}

fn pct_str(v: f64) -> String {
    format!("{}%", (v * 100.0).round() as i64)
}

fn track_key(name: &str, artist: &str) -> String {
    format!("{}|{}", name.to_lowercase(), artist.to_lowercase())
}

fn album_key(album: &str, artist: &str) -> String {
    format!("{}\0{}", album.to_lowercase(), artist.to_lowercase())
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn seconds_of(dur: i64) -> i64 {
    if dur > 0 {
        dur
    } else {
        FALLBACK_SEC
    }
}

// Indexing & Stats computation

impl IndexedLog {
    fn build(log: PlayLog, tz_offset_secs: i64, active_date_strings: HashSet<String>) -> Self {
        let n = log.at.len();
        let mut day = Vec::with_capacity(n);
        let mut hour = Vec::with_capacity(n);
        let mut weekday = Vec::with_capacity(n);
        for &at in &log.at {
            let (d, h, w) = local_day_and_hour(at, tz_offset_secs);
            day.push(d);
            hour.push(h);
            weekday.push(w);
        }

        let track_artists: Vec<Vec<String>> = log
            .tracks
            .iter()
            .enumerate()
            .map(|(i, [_, artist, _])| {
                if let Some(credits) = log.artists.get(i) {
                    if !credits.is_empty() {
                        return credits.clone();
                    }
                }
                split_artist_credits(artist)
            })
            .collect();

        let mut first_track_play = vec![None; log.tracks.len()];
        let mut first_artist_day: HashMap<String, i64> = HashMap::new();
        let mut first_album_day: HashMap<String, i64> = HashMap::new();

        for i in 0..n {
            let t = log.track[i] as usize;
            if t >= log.tracks.len() {
                continue;
            }
            if first_track_play[t].is_none() {
                first_track_play[t] = Some(i);
            }
            for a in &track_artists[t] {
                first_artist_day.entry(a.clone()).or_insert(day[i]);
            }
            let album = &log.tracks[t][2];
            let artist = &log.tracks[t][1];
            if !album.is_empty() {
                let k = album_key(album, artist);
                first_album_day.entry(k).or_insert(day[i]);
            }
        }

        let (today_day, _, _) = local_day_and_hour(now_unix_secs(), tz_offset_secs);
        Self {
            log,
            tz_offset_secs,
            day,
            hour,
            weekday,
            track_artists,
            first_track_play,
            first_artist_day,
            first_album_day,
            today_day,
            active_date_strings,
        }
    }

    fn period_range(&self, period: PeriodId) -> ((i64, i64), Option<(i64, i64)>) {
        let to = self.today_day;
        match period.days() {
            None => {
                let from = self.day.first().copied().unwrap_or(to);
                ((from, to), None)
            }
            Some(days) => {
                let from = to - days + 1;
                ((from, to), Some((from - days, from - 1)))
            }
        }
    }

    fn indices_in(&self, from: i64, to: i64) -> (usize, usize) {
        let lo = self.day.partition_point(|&d| d < from);
        let hi = self.day.partition_point(|&d| d <= to);
        (lo, hi)
    }
}

#[derive(Clone, Debug)]
struct Agg {
    name: String,
    artist: String,
    album: String,
    plays: i64,
    seconds: i64,
    last_at: i64,
    first_day: i64,
}

fn bump(
    map: &mut HashMap<String, Agg>,
    key: String,
    name: &str,
    artist: &str,
    album: &str,
    sec: i64,
    at: i64,
    first_day: i64,
) {
    if let Some(cur) = map.get_mut(&key) {
        cur.plays += 1;
        cur.seconds += sec;
        if at > cur.last_at {
            cur.last_at = at;
        }
    } else {
        map.insert(
            key,
            Agg {
                name: name.to_string(),
                artist: artist.to_string(),
                album: album.to_string(),
                plays: 1,
                seconds: sec,
                last_at: at,
                first_day,
            },
        );
    }
}

fn aggregate(
    idx: &IndexedLog,
    lo: usize,
    hi: usize,
) -> (
    Totals,
    HashMap<String, Agg>,
    HashMap<String, Agg>,
    HashMap<String, Agg>,
) {
    let mut tracks = HashMap::new();
    let mut artists = HashMap::new();
    let mut albums = HashMap::new();
    let mut seconds = 0i64;
    let mut estimated = false;
    let mut days = HashSet::new();

    for i in lo..hi {
        let t = idx.log.track[i] as usize;
        if t >= idx.log.tracks.len() {
            continue;
        }
        let [ref title, ref artist, ref album] = idx.log.tracks[t];
        let raw_dur = idx.log.dur[i];
        let sec = seconds_of(raw_dur);
        if raw_dur <= 0 {
            estimated = true;
        }
        seconds += sec;
        days.insert(idx.day[i]);
        let at = idx.log.at[i];
        let first_play_day = idx.first_track_play[t]
            .and_then(|pi| idx.day.get(pi).copied())
            .unwrap_or(idx.day[i]);
        let tk = format!("{}\0{}", title.to_lowercase(), artist.to_lowercase());
        bump(
            &mut tracks,
            tk,
            title,
            artist,
            album,
            sec,
            at,
            first_play_day,
        );
        for a in &idx.track_artists[t] {
            let fday = idx.first_artist_day.get(a).copied().unwrap_or(idx.day[i]);
            bump(&mut artists, a.to_lowercase(), a, a, "", sec, at, fday);
        }
        if !album.is_empty() {
            let ak = album_key(album, artist);
            let fday = idx.first_album_day.get(&ak).copied().unwrap_or(idx.day[i]);
            bump(&mut albums, ak, album, artist, album, sec, at, fday);
        }
    }

    let totals = Totals {
        plays: (hi.saturating_sub(lo)) as i64,
        seconds,
        estimated,
        tracks: tracks.len(),
        artists: artists.len(),
        albums: albums.len(),
        active_days: days.len(),
    };
    (totals, tracks, artists, albums)
}

fn sort_agg_entries<'a>(map: &'a HashMap<String, Agg>) -> Vec<(&'a String, &'a Agg)> {
    let mut items: Vec<_> = map.iter().collect();
    items.sort_by(|a, b| {
        b.1.plays
            .cmp(&a.1.plays)
            .then_with(|| b.1.seconds.cmp(&a.1.seconds))
            .then_with(|| b.1.last_at.cmp(&a.1.last_at))
    });
    items
}

fn rank_map(map: &HashMap<String, Agg>) -> HashMap<String, usize> {
    sort_agg_entries(map)
        .into_iter()
        .enumerate()
        .map(|(i, (k, _))| (k.clone(), i + 1))
        .collect()
}

fn rank_items(
    map: &HashMap<String, Agg>,
    total_plays: i64,
    prev: Option<&HashMap<String, usize>>,
    range_from: i64,
    limit: usize,
) -> Vec<RankedItem> {
    sort_agg_entries(map)
        .into_iter()
        .take(limit)
        .enumerate()
        .map(|(i, (key, a))| RankedItem {
            key: key.clone(),
            name: a.name.clone(),
            artist: a.artist.clone(),
            album: a.album.clone(),
            plays: a.plays,
            seconds: a.seconds,
            share: if total_plays > 0 {
                a.plays as f64 / total_plays as f64
            } else {
                0.0
            },
            rank: i + 1,
            prev_rank: prev.and_then(|p| p.get(key).copied()),
            last_at: a.last_at,
            is_new: a.first_day >= range_from,
        })
        .collect()
}

fn compute_streaks(active_days: &HashSet<i64>, today: i64) -> (i64, i64, i64) {
    let mut current = 0i64;
    let mut cursor = if active_days.contains(&today) {
        today
    } else {
        today - 1
    };
    while active_days.contains(&cursor) {
        current += 1;
        cursor -= 1;
    }

    let mut sorted: Vec<i64> = active_days.iter().copied().collect();
    sorted.sort_unstable();
    let mut longest = 0i64;
    let mut longest_end = today;
    let mut run = 0i64;
    for (i, &d) in sorted.iter().enumerate() {
        run = if i > 0 && d == sorted[i - 1] + 1 {
            run + 1
        } else {
            1
        };
        if run > longest {
            longest = run;
            longest_end = d;
        }
    }
    (current, longest, longest_end)
}

fn compute_sessions(log: &PlayLog, lo: usize, hi: usize) -> (usize, f64, i64) {
    let mut count = 0usize;
    let mut total = 0i64;
    let mut longest = 0i64;
    let mut cur_start: Option<i64> = None;
    let mut cur_end = 0i64;

    for i in lo..hi {
        let start = log.at[i];
        let end = start + seconds_of(log.dur[i]);
        if let Some(cs) = cur_start {
            if start - cur_end <= SESSION_GAP_SEC {
                cur_end = cur_end.max(end);
                continue;
            }
            let len = (cur_end - cs).max(0);
            count += 1;
            total += len;
            longest = longest.max(len);
        }
        cur_start = Some(start);
        cur_end = end;
    }
    if let Some(cs) = cur_start {
        let len = (cur_end - cs).max(0);
        count += 1;
        total += len;
        longest = longest.max(len);
    }
    let avg = if count > 0 {
        total as f64 / count as f64
    } else {
        0.0
    };
    (count, avg, longest)
}

fn build_timeline(
    idx: &IndexedLog,
    lo: usize,
    hi: usize,
    from: i64,
    to: i64,
) -> (TimelineUnit, Vec<TimelineBucket>) {
    let span = to - from + 1;
    if span <= 1 {
        let mut buckets: Vec<TimelineBucket> = (0..24)
            .map(|h| TimelineBucket {
                label: if h % 6 == 0 {
                    format_hour_short(h)
                } else {
                    String::new()
                },
                title: format!("{} – {}", format_hour(h), format_hour((h + 1) % 24)),
                from: h as i64,
                to: h as i64,
                plays: 0,
                seconds: 0,
            })
            .collect();
        for i in lo..hi {
            let h = idx.hour[i] as usize;
            if let Some(b) = buckets.get_mut(h) {
                b.plays += 1;
                b.seconds += seconds_of(idx.log.dur[i]);
            }
        }
        return (TimelineUnit::Hour, buckets);
    }

    if span <= 92 {
        let mut buckets = Vec::with_capacity(span as usize);
        for d in from..=to {
            let (_, m, dom) = civil_from_days(d);
            let wd = ((d + 3).rem_euclid(7)) as usize;
            let wd_s = WEEKDAY_SHORT.get(wd).copied().unwrap_or("Mon");
            let mon_s = MONTH_SHORT
                .get(m.saturating_sub(1))
                .copied()
                .unwrap_or("Jan");
            let (yr, _, _) = civil_from_days(d);
            buckets.push(TimelineBucket {
                label: if span <= 7 {
                    format!("{wd_s} {dom}")
                } else {
                    format!("{dom}")
                },
                title: format!("{wd_s}, {mon_s} {dom}, {yr}"),
                from: d,
                to: d,
                plays: 0,
                seconds: 0,
            });
        }
        for i in lo..hi {
            let offset = idx.day[i] - from;
            if offset >= 0 {
                if let Some(b) = buckets.get_mut(offset as usize) {
                    b.plays += 1;
                    b.seconds += seconds_of(idx.log.dur[i]);
                }
            }
        }
        return (TimelineUnit::Day, buckets);
    }

    if span <= 400 {
        let first_monday = from - ((from + 3).rem_euclid(7));
        let mut buckets = Vec::new();
        let mut d = first_monday;
        while d <= to {
            let (yr, m, dom) = civil_from_days(d);
            let mon_s = MONTH_SHORT
                .get(m.saturating_sub(1))
                .copied()
                .unwrap_or("Jan");
            buckets.push(TimelineBucket {
                label: format!("{mon_s} {dom}"),
                title: format!("Week of {mon_s} {dom}, {yr}"),
                from: d.max(from),
                to: (d + 6).min(to),
                plays: 0,
                seconds: 0,
            });
            d += 7;
        }
        for i in lo..hi {
            let week_idx = (idx.day[i] - first_monday).div_euclid(7);
            if week_idx >= 0 {
                if let Some(b) = buckets.get_mut(week_idx as usize) {
                    b.plays += 1;
                    b.seconds += seconds_of(idx.log.dur[i]);
                }
            }
        }
        return (TimelineUnit::Week, buckets);
    }

    let (sy, sm, _) = civil_from_days(from);
    let (ey, em, _) = civil_from_days(to);
    let mut buckets = Vec::new();
    let mut month_index: HashMap<(i64, usize), usize> = HashMap::new();
    let mut y = sy;
    let mut m = sm;
    while y < ey || (y == ey && m <= em) {
        let mon_s = MONTH_SHORT
            .get(m.saturating_sub(1))
            .copied()
            .unwrap_or("Jan");
        let label = if m == 1 || buckets.is_empty() {
            format!("{mon_s} {:02}", y.rem_euclid(100))
        } else {
            mon_s.to_string()
        };
        let m_from = days_from_civil(y, m as i64, 1);
        let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
        let m_to = days_from_civil(ny, nm as i64, 1) - 1;
        let idx_b = buckets.len();
        buckets.push(TimelineBucket {
            label,
            title: format!("{mon_s} {y}"),
            from: m_from,
            to: m_to,
            plays: 0,
            seconds: 0,
        });
        month_index.insert((y, m), idx_b);
        y = ny;
        m = nm;
    }

    for i in lo..hi {
        let (yr, mo, _) = civil_from_days(idx.day[i]);
        if let Some(&bi) = month_index.get(&(yr, mo)) {
            if let Some(b) = buckets.get_mut(bi) {
                b.plays += 1;
                b.seconds += seconds_of(idx.log.dur[i]);
            }
        }
    }
    (TimelineUnit::Month, buckets)
}

fn compute_stats(idx: &IndexedLog, period: PeriodId) -> StatsResult {
    let ((range_from, range_to), prev_range) = idx.period_range(period);
    let (lo, hi) = idx.indices_in(range_from, range_to);
    let (totals, cur_tracks, cur_artists, cur_albums) = aggregate(idx, lo, hi);

    let prev_agg = prev_range.map(|(pf, pt)| {
        let (plo, phi) = idx.indices_in(pf, pt);
        aggregate(idx, plo, phi)
    });

    let mut hourly = [0i64; 24];
    let mut weekday_hour = [[0i64; 24]; 7];
    let mut weekday_totals = [0i64; 7];
    let mut per_day: HashMap<i64, (i64, i64)> = HashMap::new();
    let mut on_repeat: Option<(String, String, usize, i64)> = None;
    let mut run = 0usize;

    for i in lo..hi {
        let h = idx.hour[i] as usize;
        let w = idx.weekday[i] as usize;
        if h < 24 {
            hourly[h] += 1;
        }
        if w < 7 {
            weekday_totals[w] += 1;
            if h < 24 {
                weekday_hour[w][h] += 1;
            }
        }
        let d_entry = per_day.entry(idx.day[i]).or_insert((0, 0));
        d_entry.0 += 1;
        d_entry.1 += seconds_of(idx.log.dur[i]);

        run = if i > lo && idx.log.track[i] == idx.log.track[i - 1] {
            run + 1
        } else {
            1
        };
        if run >= 2 && on_repeat.as_ref().is_none_or(|r| run > r.2) {
            let t = idx.log.track[i] as usize;
            if let Some([title, artist, _]) = idx.log.tracks.get(t) {
                on_repeat = Some((title.clone(), artist.clone(), run, idx.day[i]));
            }
        }
    }

    let mut peak_hour = -1i32;
    let mut peak_hour_val = 0i64;
    for (h, &c) in hourly.iter().enumerate() {
        if c > peak_hour_val {
            peak_hour_val = c;
            peak_hour = h as i32;
        }
    }

    let mut busiest_weekday = -1i32;
    let mut busiest_val = 0i64;
    for (w, &c) in weekday_totals.iter().enumerate() {
        if c > busiest_val {
            busiest_val = c;
            busiest_weekday = w as i32;
        }
    }

    let mut biggest_day: Option<(i64, i64, i64)> = None;
    for (&day, &(plays, sec)) in &per_day {
        if biggest_day.is_none_or(|b| plays > b.1) {
            biggest_day = Some((day, plays, sec));
        }
    }

    let mut all_active: HashSet<i64> = idx.day.iter().copied().collect();
    for ds in &idx.active_date_strings {
        let mut parts = ds.split('-');
        if let (Some(y), Some(m), Some(d)) = (
            parts.next().and_then(|s| s.parse::<i64>().ok()),
            parts.next().and_then(|s| s.parse::<i64>().ok()),
            parts.next().and_then(|s| s.parse::<i64>().ok()),
        ) {
            all_active.insert(days_from_civil(y, m, d));
        }
    }
    let (current_streak, longest_streak_days, longest_streak_end_day) =
        compute_streaks(&all_active, idx.today_day);

    let prev_track_ranks = prev_agg.as_ref().map(|p| rank_map(&p.1));
    let prev_artist_ranks = prev_agg.as_ref().map(|p| rank_map(&p.2));
    let prev_album_ranks = prev_agg.as_ref().map(|p| rank_map(&p.3));

    let top_tracks = rank_items(
        &cur_tracks,
        totals.plays,
        prev_track_ranks.as_ref(),
        range_from,
        500,
    );
    let top_artists = rank_items(
        &cur_artists,
        totals.plays,
        prev_artist_ranks.as_ref(),
        range_from,
        500,
    );
    let top_albums = rank_items(
        &cur_albums,
        totals.plays,
        prev_album_ranks.as_ref(),
        range_from,
        500,
    );

    let has_prev = prev_range.is_some();
    let new_artists: Vec<RankedItem> = if has_prev {
        top_artists.iter().filter(|a| a.is_new).cloned().collect()
    } else {
        Vec::new()
    };
    let new_tracks_count = if has_prev {
        cur_tracks
            .values()
            .filter(|t| t.first_day >= range_from)
            .count()
    } else {
        0
    };

    let history: Vec<usize> = (lo..hi).rev().collect();
    let total_artist_plays: i64 = top_artists.iter().map(|a| a.plays).sum();
    let top_artist_share = if total_artist_plays > 0 {
        top_artists.first().map(|a| a.plays).unwrap_or(0) as f64 / total_artist_plays as f64
    } else {
        0.0
    };
    let top_10_artist_share = if total_artist_plays > 0 {
        top_artists.iter().take(10).map(|a| a.plays).sum::<i64>() as f64 / total_artist_plays as f64
    } else {
        0.0
    };

    let (sessions_count, sessions_avg_seconds, sessions_longest_seconds) =
        compute_sessions(&idx.log, lo, hi);
    let (timeline_unit, timeline_buckets) = build_timeline(idx, lo, hi, range_from, range_to);
    let avg_seconds_per_active_day = if totals.active_days > 0 {
        totals.seconds as f64 / totals.active_days as f64
    } else {
        0.0
    };

    StatsResult {
        range_from,
        range_to,
        has_prev,
        prev_totals: prev_agg.map(|p| p.0),
        totals,
        avg_seconds_per_active_day,
        current_streak,
        longest_streak_days,
        longest_streak_end_day,
        sessions_count,
        sessions_avg_seconds,
        sessions_longest_seconds,
        hourly,
        weekday_hour,
        weekday_totals,
        peak_hour,
        busiest_weekday,
        biggest_day,
        timeline_unit,
        timeline_buckets,
        top_tracks,
        top_artists,
        top_albums,
        new_artists,
        new_tracks_count,
        on_repeat,
        top_artist_share,
        top_10_artist_share,
        first_day_ever: idx.day.first().copied(),
        history,
    }
}

fn listening_persona(s: &StatsResult) -> Vec<Persona> {
    let plays = s.totals.plays;
    if plays < 10 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let share = |part: i64, total: i64| -> f64 {
        if total > 0 {
            part as f64 / total as f64
        } else {
            0.0
        }
    };
    let sum_hours = |from: usize, to: usize| -> i64 {
        let mut n = 0i64;
        let mut h = from;
        while h != to {
            n += s.hourly[h];
            h = (h + 1) % 24;
        }
        n
    };

    let night = share(sum_hours(22, 5), plays);
    if night >= 0.30 {
        out.push(Persona {
            icon: WaveIcon::Moon,
            title: "Night owl".to_string(),
            detail: format!("{} of plays between 10 PM and 5 AM", pct_str(night)),
            strength: night,
        });
    }
    let morning = share(sum_hours(5, 10), plays);
    if morning >= 0.25 {
        out.push(Persona {
            icon: WaveIcon::Sun,
            title: "Early bird".to_string(),
            detail: format!("{} of plays before 10 AM", pct_str(morning)),
            strength: morning,
        });
    }
    if s.has_prev && s.totals.artists >= 5 {
        let fresh = share(s.new_artists.len() as i64, s.totals.artists as i64);
        if fresh >= 0.35 {
            out.push(Persona {
                icon: WaveIcon::Sparkles,
                title: "Explorer".to_string(),
                detail: format!(
                    "{} of {} artists are new to you",
                    s.new_artists.len(),
                    s.totals.artists
                ),
                strength: fresh,
            });
        }
    }
    if let Some(top) = s.top_artists.first() {
        if s.top_artist_share >= 0.20 {
            out.push(Persona {
                icon: WaveIcon::HeartFilled,
                title: "Loyalist".to_string(),
                detail: format!(
                    "{} of artist plays go to {}",
                    pct_str(s.top_artist_share),
                    top.name
                ),
                strength: (s.top_artist_share * 2.0).min(1.0),
            });
        }
    }
    if s.sessions_count >= 3 && s.sessions_avg_seconds >= 45.0 * 60.0 {
        out.push(Persona {
            icon: WaveIcon::Headphones,
            title: "Marathoner".to_string(),
            detail: format!(
                "sessions average {} minutes",
                (s.sessions_avg_seconds / 60.0).round() as i64
            ),
            strength: (s.sessions_avg_seconds / (2.0 * 3600.0)).min(1.0),
        });
    }
    if let Some((ref name, _, run, _)) = s.on_repeat {
        if run >= 4 {
            out.push(Persona {
                icon: WaveIcon::Repeat,
                title: "On repeat".to_string(),
                detail: format!("{name} {run}× in a row"),
                strength: (run as f64 / 10.0).min(1.0),
            });
        }
    }
    let weekend = share(s.weekday_totals[5] + s.weekday_totals[6], plays);
    if weekend >= 0.40 {
        out.push(Persona {
            icon: WaveIcon::StarFilled,
            title: "Weekend warrior".to_string(),
            detail: format!("{} of plays on Saturday and Sunday", pct_str(weekend)),
            strength: weekend,
        });
    }
    if s.current_streak >= 7 {
        out.push(Persona {
            icon: WaveIcon::Activity,
            title: "Daily ritual".to_string(),
            detail: format!("{} days in a row", s.current_streak),
            strength: (s.current_streak as f64 / 30.0).min(1.0),
        });
    }
    let variety = share(s.totals.tracks as i64, plays);
    if plays >= 30 && variety >= 0.70 {
        out.push(Persona {
            icon: WaveIcon::Shuffle,
            title: "Variety seeker".to_string(),
            detail: format!("{} different tracks in {} plays", s.totals.tracks, plays),
            strength: variety,
        });
    } else if plays >= 30 && variety <= 0.25 {
        out.push(Persona {
            icon: WaveIcon::History,
            title: "Replay king".to_string(),
            detail: format!("{} plays of just {} tracks", plays, s.totals.tracks),
            strength: 1.0 - variety,
        });
    }

    out.sort_by(|a, b| {
        b.strength
            .partial_cmp(&a.strength)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

fn build_calendar(idx: &IndexedLog, weeks: usize) -> Vec<Vec<CalendarCell>> {
    let last_monday = idx.today_day - ((idx.today_day + 3).rem_euclid(7));
    let from = last_monday - ((weeks as i64 - 1) * 7);
    let mut counts: HashMap<i64, i64> = HashMap::new();
    let lo = idx.day.partition_point(|&d| d < from);
    for &d in &idx.day[lo..] {
        *counts.entry(d).or_insert(0) += 1;
    }
    let mut cols = Vec::with_capacity(weeks);
    for w in 0..weeks {
        let mut col = Vec::with_capacity(7);
        for d in 0..7 {
            let day = from + (w as i64) * 7 + (d as i64);
            col.push(CalendarCell {
                day,
                plays: counts.get(&day).copied().unwrap_or(0),
                future: day > idx.today_day,
            });
        }
        cols.push(col);
    }
    cols
}

fn genre_totals(
    idx: &IndexedLog,
    lo: usize,
    hi: usize,
    genres: &[Option<String>],
) -> (
    HashMap<String, (i64, i64, HashSet<usize>, HashMap<String, i64>)>,
    i64,
) {
    let mut map: HashMap<String, (i64, i64, HashSet<usize>, HashMap<String, i64>)> = HashMap::new();
    let mut pending = 0i64;
    for i in lo..hi {
        let t = idx.log.track[i] as usize;
        let Some(Some(raw_g)) = genres.get(t) else {
            pending += 1;
            continue;
        };
        let g = if raw_g.trim().is_empty() {
            OTHER_GENRE.to_string()
        } else {
            raw_g.clone()
        };
        let entry = map
            .entry(g)
            .or_insert_with(|| (0, 0, HashSet::new(), HashMap::new()));
        entry.0 += 1;
        entry.1 += seconds_of(idx.log.dur[i]);
        entry.2.insert(t);
        if let Some(artists) = idx.track_artists.get(t) {
            for a in artists {
                *entry.3.entry(a.clone()).or_insert(0) += 1;
            }
        }
    }
    (map, pending)
}

fn compute_genre_stats(
    idx: &IndexedLog,
    period: PeriodId,
    genres: &[Option<String>],
) -> GenreStatsData {
    let ((from, to), _) = idx.period_range(period);
    let (lo, hi) = idx.indices_in(from, to);
    let (cur_map, pending_plays) = genre_totals(idx, lo, hi, genres);

    let sort_entries = |m: HashMap<String, (i64, i64, HashSet<usize>, HashMap<String, i64>)>| {
        let mut vec: Vec<_> = m.into_iter().collect();
        vec.sort_by(|(ga, a), (gb, b)| {
            (ga == OTHER_GENRE)
                .cmp(&(gb == OTHER_GENRE))
                .then_with(|| b.0.cmp(&a.0))
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| ga.cmp(gb))
        });
        vec
    };

    let total_plays = (hi.saturating_sub(lo)) as i64;
    let known = (total_plays - pending_plays).max(0);
    let other_plays = cur_map.get(OTHER_GENRE).map(|v| v.0).unwrap_or(0);

    let items: Vec<GenreStat> = sort_entries(cur_map)
        .into_iter()
        .enumerate()
        .map(|(i, (genre, (plays, seconds, tracks, artists)))| {
            let mut art_vec: Vec<(String, i64)> = artists.into_iter().collect();
            art_vec.sort_by(|a, b| b.1.cmp(&a.1));
            let top_artists = art_vec.into_iter().take(3).map(|(n, _)| n).collect();
            GenreStat {
                genre,
                plays,
                seconds,
                share: if known > 0 {
                    plays as f64 / known as f64
                } else {
                    0.0
                },
                rank: i + 1,
                tracks: tracks.len(),
                top_artists,
            }
        })
        .collect();

    GenreStatsData {
        items,
        total_plays,
        covered: if known > 0 {
            (known - other_plays) as f64 / known as f64
        } else {
            0.0
        },
    }
}

/// Listening stats view (1:1 port of `src/ui/stats/StatsPage.svelte`).
pub struct StatsView {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    period: PeriodId,
    tab: StatsTab,
    timeline_metric: TimelineMetric,
    sort_key: SortKey,
    limit: usize,
    filter_input: Entity<InputState>,
    filter_query: String,
    loading: bool,
    load_error: Option<String>,
    indexed: Option<IndexedLog>,
    track_art: HashMap<String, String>,
    artist_art: HashMap<String, String>,
    album_art: HashMap<String, String>,
    genres: Vec<Option<String>>,
    selection: Option<SliceSelection>,
    load_seq: u64,
    needs_refresh: bool,
    /// Deferred until the Stats route is first opened.
    initialized: bool,
    _subscriptions: Vec<Subscription>,
}

impl StatsView {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter_input = cx
            .new(|cx| InputState::new(window, cx).placeholder("Filter tracks, artists, albums..."));
        let sub_filter = cx.subscribe_in(
            &filter_input,
            window,
            |this, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.filter_query = inp.read(cx).value().to_string();
                    cx.notify();
                }
            },
        );

        let view = Self {
            theme,
            app_state,
            app_handle,
            artwork,
            period: PeriodId::Days30,
            tab: StatsTab::Overview,
            timeline_metric: TimelineMetric::Time,
            sort_key: SortKey::Plays,
            limit: PAGE_SIZE,
            filter_input,
            filter_query: String::new(),
            loading: true,
            load_error: None,
            indexed: None,
            track_art: HashMap::new(),
            artist_art: HashMap::new(),
            album_art: HashMap::new(),
            genres: Vec::new(),
            selection: None,
            load_seq: 0,
            needs_refresh: false,
            initialized: false,
            _subscriptions: vec![sub_filter],
        };
        // Lazy: the play log is indexed on first activation.
        view
    }

    /// Loads and indexes the play log on first activation instead of at startup.
    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if self.initialized {
            return;
        }
        self.initialized = true;
        self.refresh(cx);
    }

    /// Marks the cached play-log index as stale (e.g. a new play was recorded)
    /// so the next render reloads it. Cheap while the view is hidden.
    pub fn mark_dirty(&mut self, cx: &mut Context<Self>) {
        self.needs_refresh = true;
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load_seq = self.load_seq.wrapping_add(1);
        let seq = self.load_seq;
        self.loading = self.indexed.is_none();
        self.load_error = None;
        cx.notify();

        let state = Arc::clone(&self.app_state);
        cx.spawn(async move |this, cx| {
            let db_for_log = Arc::clone(&state.db);
            let log_res = tokio::task::spawn_blocking(move || {
                let mut log = db_for_log.load_play_log();
                log.artists = log
                    .tracks
                    .iter()
                    .map(|[_, artist, _]| split_artist_credits(artist))
                    .collect();
                let active_dates = db_for_log.load_active_play_dates();
                let tz_offset_secs = db_for_log
                    .with_conn(|conn| {
                        conn.query_row(
                            "SELECT CAST(strftime('%s', 'now', 'localtime') AS INTEGER) \
                             - CAST(strftime('%s', 'now') AS INTEGER);",
                            [],
                            |r| r.get::<_, i64>(0),
                        )
                    })
                    .unwrap_or(0);
                IndexedLog::build(log, tz_offset_secs, active_dates)
            })
            .await;

            match log_res {
                Ok(indexed) => {
                    let tracks_snapshot = indexed.log.tracks.clone();
                    let play_indices = indexed.log.track.clone();
                    let _ = this.update(cx, |view, cx| {
                        if view.load_seq != seq {
                            return;
                        }
                        view.indexed = Some(indexed);
                        view.loading = false;
                        cx.notify();
                    });

                    // Peek cached artwork via compute_listening_stats (no network lookups).
                    let stats_art = compute_listening_stats(
                        &state.db,
                        Some(state.official_artwork.as_ref()),
                        StatsPeriod::AllTime,
                    )
                    .await;
                    let mut t_art = HashMap::new();
                    for t in stats_art.top_tracks {
                        if !t.artwork_url.is_empty() {
                            t_art.insert(track_key(&t.name, &t.artist), t.artwork_url);
                        }
                    }
                    for r in stats_art.recent_plays {
                        if !r.artwork_url.is_empty() {
                            t_art
                                .entry(track_key(&r.title, &r.artist))
                                .or_insert(r.artwork_url);
                        }
                    }
                    let mut a_art = HashMap::new();
                    for a in stats_art.top_artists {
                        if !a.artwork_url.is_empty() {
                            a_art.insert(a.name.to_lowercase(), a.artwork_url);
                        }
                    }
                    let mut al_art = HashMap::new();
                    for al in stats_art.top_albums {
                        if !al.artwork_url.is_empty() {
                            al_art.insert(track_key(&al.name, &al.artist), al.artwork_url);
                        }
                    }

                    let _ = this.update(cx, |view, cx| {
                        if view.load_seq != seq {
                            return;
                        }
                        view.track_art = t_art;
                        view.artist_art = a_art;
                        view.album_art = al_art;
                        cx.notify();
                    });

                    // Peek cached Apple Music genres + start background backfill most-played first.
                    let mut counts = vec![0usize; tracks_snapshot.len()];
                    for &ti in &play_indices {
                        if let Some(c) = counts.get_mut(ti as usize) {
                            *c += 1;
                        }
                    }
                    let mut order: Vec<usize> = (0..tracks_snapshot.len())
                        .filter(|&i| counts[i] > 0)
                        .collect();
                    order.sort_by(|&a, &b| counts[b].cmp(&counts[a]).then_with(|| a.cmp(&b)));

                    let mut genres = vec![None; tracks_snapshot.len()];
                    let mut missing = Vec::new();
                    for &ti in &order {
                        let [ref title, ref artist, _] = tracks_snapshot[ti];
                        let hit = state.official_artwork.peek_genre(title, artist).await;
                        if hit.is_none() {
                            missing.push((ti, title.clone(), artist.clone()));
                        }
                        genres[ti] = hit;
                    }

                    let _ = this.update(cx, |view, cx| {
                        if view.load_seq != seq {
                            return;
                        }
                        view.genres = genres;
                        cx.notify();
                    });

                    if !missing.is_empty()
                        && GENRE_BACKFILL_RUNNING
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                    {
                        let service = Arc::clone(&state.official_artwork);
                        let bus = state.event_bus.clone();
                        let this_weak = this.clone();
                        cx.spawn(async move |cx_async| {
                            let mut batch = Vec::new();
                            let mut failures = 0usize;
                            'songs: for (ti, title, artist) in missing {
                                loop {
                                    if let Some(g) = service.resolve_genre(&title, &artist).await {
                                        batch.push((ti, g));
                                        failures = 0;
                                        break;
                                    }
                                    let backoff = service.apple_backoff_ms().await;
                                    if backoff > 0 {
                                        tokio::time::sleep(Duration::from_millis(
                                            backoff as u64 + 3_000,
                                        ))
                                        .await;
                                        continue;
                                    }
                                    failures += 1;
                                    if failures >= 4 {
                                        break 'songs;
                                    }
                                    tokio::time::sleep(Duration::from_secs(30)).await;
                                }
                                if batch.len() >= 5 {
                                    let updates = std::mem::take(&mut batch);
                                    let _ = this_weak.update(cx_async, |view, cx| {
                                        for (idx_t, g) in updates {
                                            if let Some(slot) = view.genres.get_mut(idx_t) {
                                                *slot = Some(g);
                                            }
                                        }
                                        cx.notify();
                                    });
                                    bus.emit(CoreEvent::PluginEvent {
                                        plugin_id: "stats:genres".to_string(),
                                        payload: serde_json::Value::Null,
                                    });
                                }
                                tokio::time::sleep(Duration::from_secs(3)).await;
                            }
                            if !batch.is_empty() {
                                let _ = this_weak.update(cx_async, |view, cx| {
                                    for (idx_t, g) in batch {
                                        if let Some(slot) = view.genres.get_mut(idx_t) {
                                            *slot = Some(g);
                                        }
                                    }
                                    cx.notify();
                                });
                            }
                            bus.emit(CoreEvent::PluginEvent {
                                plugin_id: "stats:genres".to_string(),
                                payload: serde_json::Value::Null,
                            });
                            GENRE_BACKFILL_RUNNING.store(false, Ordering::Release);
                        })
                        .detach();
                    }
                }
                Err(err) => {
                    let _ = this.update(cx, |view, cx| {
                        if view.load_seq != seq {
                            return;
                        }
                        view.loading = false;
                        view.load_error = Some(format!("Could not load play log: {err}"));
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn track_art_for(&self, title: &str, artist: &str) -> Option<String> {
        self.track_art
            .get(&track_key(title, artist))
            .cloned()
            .filter(|s| !s.is_empty())
    }

    fn art_for(&self, item: &RankedItem, kind: RankKind) -> Option<String> {
        match kind {
            RankKind::Artist => self
                .artist_art
                .get(&item.name.to_lowercase())
                .cloned()
                .filter(|s| !s.is_empty()),
            RankKind::Album => self
                .album_art
                .get(&track_key(&item.name, &item.artist))
                .cloned()
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    let idx = self.indexed.as_ref()?;
                    for [t, a, al] in &idx.log.tracks {
                        if al.eq_ignore_ascii_case(&item.name)
                            && a.eq_ignore_ascii_case(&item.artist)
                        {
                            if let Some(u) = self.track_art_for(t, a) {
                                return Some(u);
                            }
                        }
                    }
                    None
                }),
            RankKind::Track => self.track_art_for(&item.name, &item.artist),
        }
    }

    fn make_track_summary(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        art: Option<String>,
    ) -> TrackSummary {
        TrackSummary {
            id: format!("stat:{title}|{artist}"),
            title: title.to_string(),
            artist: artist.to_string(),
            album: album.to_string(),
            artwork_url: art,
            ..Default::default()
        }
    }

    fn play_track(&self, title: &str, artist: &str, album: &str, art: Option<String>) {
        let track = self
            .make_track_summary(title, artist, album, art)
            .to_playable();
        let pb = Arc::clone(&self.app_state.playback);
        tokio::spawn(async move {
            pb.play(track, "Listening Stats", false).await;
        });
    }

    fn open_item(&self, item: &RankedItem, kind: RankKind, cx: &mut gpui::App) {
        match kind {
            RankKind::Artist => {
                let art = self.art_for(item, RankKind::Artist);
                self.app_handle.open_artist(
                    format!("name:{}", item.name),
                    item.name.clone(),
                    art,
                    cx,
                );
            }
            RankKind::Album => {
                let art = self.art_for(item, RankKind::Album);
                self.app_handle.open_album(
                    format!("local:{}", item.name),
                    item.name.clone(),
                    item.artist.clone(),
                    art,
                    cx,
                );
            }
            RankKind::Track => {
                let art = self.art_for(item, RankKind::Track);
                self.play_track(&item.name, &item.artist, &item.album, art);
            }
        }
    }

    fn play_genre(&self, g: &GenreStat, stats: &StatsResult, cx: &mut gpui::App) {
        let Some(idx) = &self.indexed else {
            return;
        };
        let mut map: HashMap<String, usize> = HashMap::new();
        for (i, [t, a, _]) in idx.log.tracks.iter().enumerate() {
            map.insert(track_key(t, a), i);
        }
        let tracks: Vec<_> = stats
            .top_tracks
            .iter()
            .filter(|item| {
                let ti = map.get(&track_key(&item.name, &item.artist)).copied();
                let item_genre = ti
                    .and_then(|i| self.genres.get(i))
                    .and_then(|opt| opt.as_deref())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(OTHER_GENRE);
                item_genre == g.genre
            })
            .take(100)
            .map(|item| {
                self.make_track_summary(
                    &item.name,
                    &item.artist,
                    &item.album,
                    self.art_for(item, RankKind::Track),
                )
                .to_playable()
            })
            .collect();
        if tracks.is_empty() {
            self.app_handle.show_toast(
                ToastSeverity::Info,
                "No tracks in this genre for the selected period",
                None,
                cx,
            );
            return;
        }
        let label = g.genre.clone();
        let pb = Arc::clone(&self.app_state.playback);
        tokio::spawn(async move {
            pb.play_queue(tracks, 0, &label, false, false).await;
        });
    }

    fn render_card(
        &self,
        title: &str,
        icon: WaveIcon,
        note: &str,
        body: AnyElement,
        action: Option<AnyElement>,
    ) -> AnyElement {
        let theme = &self.theme;
        div()
            .rounded(px((theme.radius + 6.0).max(14.0)))
            .border_1()
            .border_color(with_alpha(theme.border, 0.7))
            .bg(theme.bg_elevated)
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(26.0))
                            .h(px(26.0))
                            .rounded(px(8.0))
                            .bg(theme.accent_soft)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(theme.accent)
                            .child(icon_box(theme.icon(icon), IconSize::Xs, theme.accent)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(title.to_string()),
                    )
                    .when(!note.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_tertiary)
                                .child(note.to_string()),
                        )
                    })
                    .when_some(action, |el, act| el.child(div().ml_auto().child(act))),
            )
            .child(body)
            .into_any_element()
    }

    fn render_metric_tile(
        &self,
        icon: WaveIcon,
        title: &str,
        value: String,
        sub: String,
        delta: Option<(String, bool)>,
    ) -> AnyElement {
        let theme = &self.theme;
        div()
            .flex_1()
            .min_w(px(210.0))
            .rounded(px(14.0))
            .border_1()
            .border_color(with_alpha(theme.border, 0.7))
            .bg(theme.bg_elevated)
            .px_4()
            .py_3p5()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(26.0))
                            .h(px(26.0))
                            .rounded(px(8.0))
                            .bg(theme.accent_soft)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(theme.accent)
                            .child(icon_box(theme.icon(icon), IconSize::Xs, theme.accent)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_tertiary)
                            .child(title.to_uppercase()),
                    )
                    .when_some(delta, |el, (txt, up)| {
                        el.child(
                            div()
                                .px_2()
                                .py(px(2.0))
                                .rounded_full()
                                .bg(if up {
                                    theme.accent_soft
                                } else {
                                    theme.surface_overlay
                                })
                                .text_size(px(10.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(if up {
                                    theme.accent
                                } else {
                                    theme.text_secondary
                                })
                                .child(txt),
                        )
                    }),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(26.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.text_primary)
                    .child(value),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(11.5))
                    .text_color(theme.text_secondary)
                    .child(sub),
            )
            .into_any_element()
    }

    fn render_ranked_row(
        &self,
        item: &RankedItem,
        kind: RankKind,
        compact: bool,
        list_max: i64,
        has_prev: bool,
        now_sec: i64,
        id_prefix: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let rank_color = match item.rank {
            1 => gpui::rgb(0xE0A030).into(),
            2 => gpui::rgb(0xC0C4CC).into(),
            3 => gpui::rgb(0xCD7F32).into(),
            _ => theme.text_tertiary,
        };
        let art_size = if compact { 36.0 } else { 42.0 };
        let art_radius = if kind == RankKind::Artist {
            art_size / 2.0
        } else {
            8.0
        };
        let art = artwork_tile(
            &self.artwork,
            self.art_for(item, kind).as_deref(),
            &item.name,
            art_size,
            art_radius,
            theme,
            cx,
        );

        let delta_el = if has_prev {
            let (icon, txt, color, is_new) = match item.prev_rank {
                None => (None, "NEW".to_string(), theme.accent, true),
                Some(pr) if pr > item.rank => (
                    Some(WaveIcon::ChevronUp),
                    (pr - item.rank).to_string(),
                    theme.success,
                    false,
                ),
                Some(pr) if pr < item.rank => (
                    Some(WaveIcon::ChevronDown),
                    (item.rank - pr).to_string(),
                    theme.danger,
                    false,
                ),
                Some(_) => (None, "–".to_string(), theme.text_tertiary, false),
            };
            Some(
                div()
                    .when(is_new, |d| d.px_1().rounded(px(4.0)).bg(theme.accent_soft))
                    .flex()
                    .items_center()
                    .text_size(px(10.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(color)
                    .when_some(icon, |el, icon| {
                        el.child(icon_box(theme.icon(icon), IconSize::Xs, color))
                    })
                    .child(txt),
            )
        } else {
            None
        };

        let bar_pct = ((item.plays as f32 / list_max.max(1) as f32) * 100.0).clamp(2.0, 100.0);
        let item_click = item.clone();

        div()
            .id(SharedString::from(format!(
                "{id_prefix}-rank-{}-{}",
                item.rank, item.key
            )))
            .w_full()
            .px_2()
            .py_1p5()
            .rounded(px(10.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .flex()
            .items_center()
            .gap_3()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.open_item(&item_click, kind, cx);
                }),
            )
            .child(
                div()
                    .w(px(26.0))
                    .text_center()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rank_color)
                    .child(format!("{}", item.rank)),
            )
            .child(art)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(item.name.clone()),
                            )
                            .when_some(delta_el, |el, d| el.child(d)),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child(if kind == RankKind::Artist {
                                format!("{} listened", format_duration(item.seconds, true))
                            } else {
                                item.artist.clone()
                            }),
                    )
                    .when(!compact, |el| {
                        el.child(
                            div()
                                .mt_1()
                                .h(px(4.0))
                                .w_full()
                                .max_w(px(420.0))
                                .rounded_full()
                                .bg(theme.surface_overlay)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui::relative(bar_pct / 100.0))
                                        .rounded_full()
                                        .bg(theme.accent),
                                ),
                        )
                    }),
            )
            .when(!compact, |el| {
                el.child(
                    div()
                        .w(px(84.0))
                        .text_right()
                        .text_size(px(11.5))
                        .text_color(theme.text_tertiary)
                        .child(format_relative_time(item.last_at, now_sec)),
                )
                .child(
                    div()
                        .w(px(64.0))
                        .text_right()
                        .text_size(px(11.5))
                        .text_color(theme.text_tertiary)
                        .child(format_duration(item.seconds, false)),
                )
                .child(
                    div()
                        .w(px(48.0))
                        .text_right()
                        .text_size(px(11.5))
                        .text_color(theme.text_tertiary)
                        .child(pct_str(item.share)),
                )
            })
            .child(
                div()
                    .w(px(72.0))
                    .text_right()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child(format!(
                        "{} {}",
                        format_num(item.plays),
                        if item.plays == 1 { "play" } else { "plays" }
                    )),
            )
            .into_any_element()
    }

    fn render_play_row(
        &self,
        play_idx: usize,
        idx: &IndexedLog,
        show_day: bool,
        now_sec: i64,
        id_prefix: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let t_idx = *idx.log.track.get(play_idx)? as usize;
        let [title, artist, album] = idx.log.tracks.get(t_idx)?;
        let at_sec = *idx.log.at.get(play_idx)?;
        let art_url = self.track_art_for(title, artist);
        let art = artwork_tile(
            &self.artwork,
            art_url.as_deref(),
            title,
            36.0,
            8.0,
            theme,
            cx,
        );
        let t_c = title.clone();
        let a_c = artist.clone();
        let al_c = album.clone();
        let art_c = art_url.clone();

        Some(
            div()
                .id(SharedString::from(format!("{id_prefix}-play-{play_idx}")))
                .w_full()
                .px_2()
                .py_1p5()
                .rounded(px(10.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .flex()
                .items_center()
                .gap_3()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, _| {
                        this.play_track(&t_c, &a_c, &al_c, art_c.clone());
                    }),
                )
                .child(art)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(title.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child(artist.clone()),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.text_tertiary)
                        .child(if show_day {
                            format_relative_time(at_sec, now_sec)
                        } else {
                            format_clock(at_sec, idx.tz_offset_secs)
                        }),
                )
                .into_any_element(),
        )
    }

    fn render_genre_row(
        &self,
        g: &GenreStat,
        stats: &StatsResult,
        compact: bool,
        max_plays: i64,
        id_prefix: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let is_other = g.genre == OTHER_GENRE;
        let fill_pct = ((g.plays as f32 / max_plays.max(1) as f32) * 100.0).clamp(2.0, 100.0);
        let fill_color = if is_other {
            with_alpha(theme.text_tertiary, 0.55)
        } else {
            theme.accent
        };
        let sub_text = if g.top_artists.is_empty() {
            format!(
                "{} {}",
                format_num(g.tracks as i64),
                if g.tracks == 1 { "song" } else { "songs" }
            )
        } else {
            g.top_artists.join(", ")
        };

        let g_clone = g.clone();
        let stats_clone = stats.clone();

        div()
            .id(SharedString::from(format!("{id_prefix}-genre-{}", g.genre)))
            .w_full()
            .px_2()
            .py(px(if compact { 6.0 } else { 8.0 }))
            .rounded(px(12.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .flex()
            .items_center()
            .gap_3()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.play_genre(&g_clone, &stats_clone, cx);
                }),
            )
            .child(
                div()
                    .w(px(20.0))
                    .text_center()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(if g.rank == 1 && !is_other {
                        theme.accent
                    } else {
                        theme.text_tertiary
                    })
                    .child(if is_other {
                        "·".to_string()
                    } else {
                        format!("{}", g.rank)
                    }),
            )
            .child(
                div()
                    .size(px(if compact { 36.0 } else { 44.0 }))
                    .rounded(px(9.0))
                    .bg(theme.surface_overlay)
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(if is_other {
                        theme.text_tertiary
                    } else {
                        theme.accent
                    })
                    .child(icon_box(
                        theme.icon(if is_other {
                            WaveIcon::Music
                        } else {
                            WaveIcon::Genres
                        }),
                        IconSize::Sm,
                        if is_other {
                            theme.text_tertiary
                        } else {
                            theme.accent
                        },
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(g.genre.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child(sub_text),
                    )
                    .child(
                        div()
                            .mt_1()
                            .h(px(4.0))
                            .w_full()
                            .max_w(px(420.0))
                            .rounded_full()
                            .bg(theme.surface_overlay)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(fill_pct / 100.0))
                                    .rounded_full()
                                    .bg(fill_color),
                            ),
                    ),
            )
            .when(!compact, |el| {
                el.child(
                    div()
                        .w(px(68.0))
                        .text_right()
                        .text_size(px(11.5))
                        .text_color(theme.text_tertiary)
                        .child(format!(
                            "{} {}",
                            format_num(g.tracks as i64),
                            if g.tracks == 1 { "song" } else { "songs" }
                        )),
                )
                .child(
                    div()
                        .w(px(68.0))
                        .text_right()
                        .text_size(px(11.5))
                        .text_color(theme.text_tertiary)
                        .child(format_duration(g.seconds, false)),
                )
            })
            .child(
                div()
                    .w(px(46.0))
                    .text_right()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child(pct_str(g.share)),
            )
            .into_any_element()
    }

    fn render_overview(
        &self,
        idx: &IndexedLog,
        stats: &StatsResult,
        genre_data: Option<&GenreStatsData>,
        now_sec: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let t = &stats.totals;
        let scope = self.period.scope();
        let span_days = stats.range_to - stats.range_from + 1;

        let delta_chip = |cur: i64, prev: Option<i64>| -> Option<(String, bool)> {
            if !stats.has_prev {
                return None;
            }
            let p = prev?;
            if p <= 0 {
                return None;
            }
            let pct = (((cur - p) as f64 / p as f64) * 100.0).round() as i64;
            Some((
                format!("{}{pct}%", if pct > 0 { "+" } else { "" }),
                pct >= 0,
            ))
        };

        let top_artist = stats.top_artists.first();

        let tiles = div()
            .flex()
            .flex_wrap()
            .gap_3()
            .child(self.render_metric_tile(
                WaveIcon::Clock,
                "Time listened",
                format_duration(t.seconds, false),
                format!(
                    "{scope} · {}",
                    if t.estimated {
                        "incl. estimates"
                    } else {
                        "actual track lengths"
                    }
                ),
                delta_chip(t.seconds, stats.prev_totals.as_ref().map(|p| p.seconds)),
            ))
            .child(self.render_metric_tile(
                WaveIcon::Play,
                "Plays",
                format_num(t.plays),
                format!(
                    "{} tracks · {} artists · {} albums",
                    format_num(t.tracks as i64),
                    format_num(t.artists as i64),
                    format_num(t.albums as i64)
                ),
                delta_chip(t.plays, stats.prev_totals.as_ref().map(|p| p.plays)),
            ))
            .child(self.render_metric_tile(
                WaveIcon::Activity,
                "Daily average",
                format_duration(stats.avg_seconds_per_active_day.round() as i64, false),
                format!(
                    "{} active {}{}",
                    t.active_days,
                    if t.active_days == 1 { "day" } else { "days" },
                    if stats.has_prev {
                        format!(" of {span_days}")
                    } else {
                        String::new()
                    }
                ),
                None,
            ))
            .child(self.render_metric_tile(
                WaveIcon::Sparkles,
                "Streak",
                format!(
                    "{} {}",
                    stats.current_streak,
                    if stats.current_streak == 1 {
                        "day"
                    } else {
                        "days"
                    }
                ),
                if stats.longest_streak_days > 0 {
                    if stats.longest_streak_days > stats.current_streak {
                        format!(
                            "Best: {} days, ended {}",
                            stats.longest_streak_days,
                            format_day_month_day(stats.longest_streak_end_day)
                        )
                    } else {
                        "Your best streak ever".to_string()
                    }
                } else {
                    "Play something today to start one".to_string()
                },
                None,
            ))
            .child(self.render_metric_tile(
                WaveIcon::Compass,
                "Discoveries",
                if stats.has_prev {
                    format_num(stats.new_artists.len() as i64)
                } else {
                    format_num(t.artists as i64)
                },
                if stats.has_prev {
                    format!(
                        "new artists · {} new tracks",
                        format_num(stats.new_tracks_count as i64)
                    )
                } else {
                    "artists heard in total".to_string()
                },
                None,
            ))
            .child(self.render_metric_tile(
                WaveIcon::Headphones,
                "Sessions",
                format_num(stats.sessions_count as i64),
                if stats.sessions_count > 0 {
                    format!(
                        "avg {} · longest {}",
                        format_duration(stats.sessions_avg_seconds.round() as i64, true),
                        format_duration(stats.sessions_longest_seconds, true)
                    )
                } else {
                    "no sessions yet".to_string()
                },
                None,
            ))
            .child(self.render_metric_tile(
                if (6..18).contains(&stats.peak_hour) {
                    WaveIcon::Sun
                } else {
                    WaveIcon::Moon
                },
                "Peak hour",
                if stats.peak_hour < 0 {
                    "—".to_string()
                } else {
                    format_hour(stats.peak_hour)
                },
                if stats.peak_hour < 0 {
                    "no plays yet".to_string()
                } else {
                    let wd_name = WEEKDAY_NAMES
                        .get(stats.busiest_weekday.max(0) as usize)
                        .copied()
                        .unwrap_or("Monday");
                    format!(
                        "{} listener · {wd_name}s busiest",
                        day_phase(stats.peak_hour)
                    )
                },
                None,
            ))
            .child(self.render_metric_tile(
                WaveIcon::StarFilled,
                "Loyalty",
                if top_artist.is_some() {
                    pct_str(stats.top_artist_share)
                } else {
                    "—".to_string()
                },
                if let Some(top) = top_artist {
                    format!(
                        "of artist plays go to {} · top 10: {}",
                        top.name,
                        pct_str(stats.top_10_artist_share)
                    )
                } else {
                    "no artists yet".to_string()
                },
                None,
            ));

        // Listening personality
        let personas = listening_persona(stats);
        let persona_card = if !personas.is_empty() {
            let lead_title = personas[0].title.to_lowercase();
            let grid = div()
                .flex()
                .flex_wrap()
                .gap_2p5()
                .children(personas.iter().take(4).enumerate().map(|(i, p)| {
                    div()
                        .flex_1()
                        .min_w(px(200.0))
                        .rounded(px(12.0))
                        .px_3p5()
                        .py_3()
                        .bg(if i == 0 {
                            with_alpha(theme.accent, 0.14)
                        } else {
                            theme.surface_overlay
                        })
                        .border_1()
                        .border_color(if i == 0 {
                            with_alpha(theme.accent, 0.35)
                        } else {
                            theme.border
                        })
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .size(px(26.0))
                                        .rounded_full()
                                        .bg(theme.accent_soft)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_xs()
                                        .text_color(theme.accent)
                                        .child(icon_box(
                                            theme.icon(p.icon),
                                            IconSize::Xs,
                                            theme.accent,
                                        )),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_sm()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme.text_primary)
                                        .child(p.title.clone()),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child(p.detail.clone()),
                        )
                        .child(
                            div()
                                .mt_1()
                                .h(px(3.0))
                                .w_full()
                                .rounded_full()
                                .bg(theme.surface_hover)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui::relative((p.strength as f32).clamp(0.05, 1.0)))
                                        .rounded_full()
                                        .bg(theme.accent),
                                ),
                        )
                }))
                .into_any_element();
            Some(self.render_card(
                "Your listening personality",
                WaveIcon::Sparkles,
                &format!("{lead_title} at heart · {scope}"),
                grid,
                None,
            ))
        } else {
            None
        };

        // Listening activity bar chart
        let bucket_val = |b: &TimelineBucket| -> i64 {
            match self.timeline_metric {
                TimelineMetric::Plays => b.plays,
                TimelineMetric::Time => b.seconds,
            }
        };
        let tl_max = stats
            .timeline_buckets
            .iter()
            .map(bucket_val)
            .max()
            .unwrap_or(1)
            .max(1);
        let active_buckets: Vec<&TimelineBucket> = stats
            .timeline_buckets
            .iter()
            .filter(|b| b.plays > 0)
            .collect();
        let tl_avg = if active_buckets.is_empty() {
            0.0
        } else {
            active_buckets
                .iter()
                .map(|b| bucket_val(b) as f64)
                .sum::<f64>()
                / active_buckets.len() as f64
        };
        let n_buckets = stats.timeline_buckets.len();
        let label_step = if n_buckets > 60 {
            8
        } else if n_buckets > 30 {
            5
        } else if n_buckets > 14 {
            3
        } else {
            1
        };

        let timeline_body = div()
            .flex()
            .flex_col()
            .gap_1p5()
            .when(tl_avg > 0.0, |el| {
                el.child(
                    div()
                        .flex()
                        .justify_end()
                        .text_size(px(10.5))
                        .text_color(theme.text_tertiary)
                        .child(format!(
                            "avg {}",
                            match self.timeline_metric {
                                TimelineMetric::Plays => format!("{} plays", tl_avg.round() as i64),
                                TimelineMetric::Time =>
                                    format_duration(tl_avg.round() as i64, false),
                            }
                        )),
                )
            })
            .child(
                div()
                    .h(px(150.0))
                    .w_full()
                    .flex()
                    .items_end()
                    .gap(px(2.0))
                    .children(stats.timeline_buckets.iter().enumerate().map(|(bi, b)| {
                        let v = bucket_val(b);
                        let bar_h = if b.plays == 0 {
                            3.0
                        } else {
                            ((v as f32 / tl_max as f32) * 146.0).max(4.0)
                        };
                        let is_selected = self.selection.as_ref().is_some_and(|sel| {
                            sel.title == b.title
                                || (stats.timeline_unit == TimelineUnit::Hour
                                    && sel.hour == Some(b.from as u8)
                                    && sel.weekday.is_none())
                        });
                        let is_today =
                            stats.timeline_unit == TimelineUnit::Day && b.from == idx.today_day;
                        let bg = if b.plays == 0 {
                            theme.surface_overlay
                        } else if is_selected || is_today {
                            theme.accent
                        } else {
                            with_alpha(theme.accent, 0.56)
                        };
                        let b_title = b.title.clone();
                        let b_from = b.from;
                        let b_to = b.to;
                        let b_plays = b.plays;
                        let unit = stats.timeline_unit;
                        let r_from = stats.range_from;
                        let r_to = stats.range_to;

                        div()
                            .id(SharedString::from(format!("tl-bar-{bi}")))
                            .flex_1()
                            .min_w(px(2.0))
                            .h_full()
                            .flex()
                            .items_end()
                            .when(b_plays > 0, |d| {
                                d.cursor_pointer().on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        let next = if unit == TimelineUnit::Hour {
                                            SliceSelection {
                                                title: format!("Today, {b_title}"),
                                                from: r_from,
                                                to: r_to,
                                                hour: Some(b_from as u8),
                                                weekday: None,
                                            }
                                        } else {
                                            SliceSelection {
                                                title: b_title.clone(),
                                                from: b_from,
                                                to: b_to,
                                                hour: None,
                                                weekday: None,
                                            }
                                        };
                                        if this.selection.as_ref() == Some(&next) {
                                            this.selection = None;
                                        } else {
                                            this.selection = Some(next);
                                        }
                                        cx.notify();
                                    }),
                                )
                            })
                            .child(
                                div()
                                    .w_full()
                                    .h(px(bar_h))
                                    .rounded_t(px(4.0))
                                    .bg(bg)
                                    .when(is_selected, |d| {
                                        d.border_1().border_color(theme.text_primary)
                                    }),
                            )
                    })),
            )
            .child(div().w_full().flex().gap(px(2.0)).children(
                stats.timeline_buckets.iter().enumerate().map(|(bi, b)| {
                    let show = stats.timeline_unit == TimelineUnit::Hour
                        || bi % label_step == 0
                        || bi == n_buckets.saturating_sub(1);
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_center()
                        .text_size(px(9.5))
                        .text_color(theme.text_tertiary)
                        .child(if show { b.label.clone() } else { String::new() })
                }),
            ))
            .into_any_element();

        let timeline_action = div()
            .flex()
            .items_center()
            .gap_1()
            .rounded_full()
            .border_1()
            .border_color(theme.border)
            .p_0p5()
            .child(
                Button::new("tl-metric-time")
                    .xsmall()
                    .label("Time")
                    .when(self.timeline_metric == TimelineMetric::Time, |b| {
                        b.primary()
                    })
                    .when(self.timeline_metric != TimelineMetric::Time, |b| b.ghost())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.timeline_metric = TimelineMetric::Time;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("tl-metric-plays")
                    .xsmall()
                    .label("Plays")
                    .when(self.timeline_metric == TimelineMetric::Plays, |b| {
                        b.primary()
                    })
                    .when(self.timeline_metric != TimelineMetric::Plays, |b| b.ghost())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.timeline_metric = TimelineMetric::Plays;
                        cx.notify();
                    })),
            )
            .into_any_element();

        let timeline_card = self.render_card(
            "Listening activity",
            WaveIcon::Stats,
            stats.timeline_unit.subtitle(),
            timeline_body,
            Some(timeline_action),
        );

        // Slice Inspector (if user clicked a bar, heatmap slot, or calendar day)
        let inspector_card = self.selection.as_ref().map(|sel| {
            let mut plays = Vec::new();
            let mut total_sec = 0i64;
            for i in (0..idx.log.at.len()).rev() {
                let d = idx.day[i];
                if d < sel.from {
                    break;
                }
                if d > sel.to {
                    continue;
                }
                if let Some(h) = sel.hour {
                    if idx.hour[i] != h {
                        continue;
                    }
                }
                if let Some(w) = sel.weekday {
                    if idx.weekday[i] != w {
                        continue;
                    }
                }
                plays.push(i);
                total_sec += seconds_of(idx.log.dur[i]);
            }
            let mut counts: HashMap<usize, i64> = HashMap::new();
            let mut artists_set = HashSet::new();
            for &pi in &plays {
                let ti = idx.log.track[pi] as usize;
                *counts.entry(ti).or_insert(0) += 1;
                if let Some(arts) = idx.track_artists.get(ti) {
                    for a in arts {
                        artists_set.insert(a.clone());
                    }
                }
            }
            let mut top_entries: Vec<(usize, i64)> = counts.into_iter().collect();
            top_entries.sort_by(|a, b| b.1.cmp(&a.1));
            top_entries.truncate(5);

            div()
                .rounded(px(14.0))
                .border_1()
                .border_color(with_alpha(theme.accent, 0.45))
                .bg(theme.bg_elevated)
                .p_4()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.accent)
                                .child(icon_box(
                                    theme.icon(WaveIcon::Search),
                                    IconSize::Xs,
                                    theme.accent,
                                )),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(sel.title.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_tertiary)
                                .child(format!(
                                    "{} plays · {} · {} artists",
                                    format_num(plays.len() as i64),
                                    format_duration(total_sec, true),
                                    artists_set.len()
                                )),
                        )
                        .child(
                            div().ml_auto().child(
                                Button::new("stats-inspector-close")
                                    .ghost()
                                    .xsmall()
                                    .child(icon_box(
                                        theme.icon(WaveIcon::Close),
                                        IconSize::Xs,
                                        theme.text_primary,
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.selection = None;
                                        cx.notify();
                                    })),
                            ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_4()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(240.0))
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_tertiary)
                                        .child("MOST PLAYED"),
                                )
                                .children(top_entries.into_iter().filter_map(|(ti, cnt)| {
                                    let [title, artist, _] = idx.log.tracks.get(ti)?;
                                    let art = artwork_tile(
                                        &self.artwork,
                                        self.track_art_for(title, artist).as_deref(),
                                        title,
                                        30.0,
                                        6.0,
                                        theme,
                                        cx,
                                    );
                                    Some(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2p5()
                                            .px_1()
                                            .py_1()
                                            .child(art)
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .text_size(px(12.5))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(theme.text_primary)
                                                            .child(title.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .text_size(px(11.0))
                                                            .text_color(theme.text_secondary)
                                                            .child(artist.clone()),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .text_color(theme.text_tertiary)
                                                    .child(format!("×{cnt}")),
                                            ),
                                    )
                                })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(280.0))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_tertiary)
                                        .child("PLAYED"),
                                )
                                .children(plays.iter().take(12).filter_map(|&pi| {
                                    self.render_play_row(
                                        pi,
                                        idx,
                                        sel.from != sel.to,
                                        now_sec,
                                        "ins",
                                        cx,
                                    )
                                }))
                                .when(plays.len() > 12, |el| {
                                    el.child(
                                        div()
                                            .px_2()
                                            .text_size(px(11.5))
                                            .text_color(theme.text_tertiary)
                                            .child(format!(
                                                "+{} more",
                                                format_num((plays.len() - 12) as i64)
                                            )),
                                    )
                                }),
                        ),
                )
        });

        // Listening clock (7x24 heatmap) + Time of day
        let heat_max = stats
            .weekday_hour
            .iter()
            .flat_map(|r| r.iter().copied())
            .max()
            .unwrap_or(1)
            .max(1);
        let clock_body = div()
            .flex()
            .flex_col()
            .gap(px(3.0))
            .children((0..7).map(|w| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .child(
                        div()
                            .w(px(32.0))
                            .text_size(px(10.0))
                            .text_color(theme.text_tertiary)
                            .child(WEEKDAY_SHORT[w]),
                    )
                    .children((0..24).map(|h| {
                        let plays = stats.weekday_hour[w][h];
                        let alpha = if plays > 0 {
                            0.14 + 0.86 * (plays as f32 / heat_max as f32).sqrt()
                        } else {
                            0.0
                        };
                        let bg = if plays > 0 {
                            with_alpha(theme.accent, alpha)
                        } else {
                            theme.surface_overlay
                        };
                        let is_sel = self.selection.as_ref().is_some_and(|sel| {
                            sel.weekday == Some(w as u8) && sel.hour == Some(h as u8)
                        });
                        let r_from = stats.range_from;
                        let r_to = stats.range_to;

                        div()
                            .id(SharedString::from(format!("heat-{w}-{h}")))
                            .flex_1()
                            .h(px(16.0))
                            .rounded(px(3.0))
                            .bg(bg)
                            .when(is_sel, |d| d.border_1().border_color(theme.text_primary))
                            .when(plays > 0, |d| {
                                d.cursor_pointer().on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        let next = SliceSelection {
                                            title: format!(
                                                "{}s, {} · {}",
                                                WEEKDAY_NAMES[w],
                                                format_hour(h as i32),
                                                scope
                                            ),
                                            from: r_from,
                                            to: r_to,
                                            hour: Some(h as u8),
                                            weekday: Some(w as u8),
                                        };
                                        if this.selection.as_ref() == Some(&next) {
                                            this.selection = None;
                                        } else {
                                            this.selection = Some(next);
                                        }
                                        cx.notify();
                                    }),
                                )
                            })
                    }))
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .child(div().w(px(32.0)))
                    .children((0..24).map(|h| {
                        div()
                            .flex_1()
                            .text_center()
                            .text_size(px(9.0))
                            .text_color(theme.text_tertiary)
                            .child(if h % 3 == 0 {
                                format_hour_short(h as i32)
                            } else {
                                String::new()
                            })
                    })),
            )
            .into_any_element();

        let clock_card = self.render_card(
            "Listening clock",
            WaveIcon::Clock,
            &format!("when you listen · {scope}"),
            clock_body,
            None,
        );

        let hourly_max = stats.hourly.iter().copied().max().unwrap_or(1).max(1);
        let weekday_max = stats
            .weekday_totals
            .iter()
            .copied()
            .max()
            .unwrap_or(1)
            .max(1);
        let day_body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .h(px(88.0))
                            .w_full()
                            .flex()
                            .items_end()
                            .gap(px(2.0))
                            .children(stats.hourly.iter().enumerate().map(|(h, &c)| {
                                let bh = if c > 0 {
                                    ((c as f32 / hourly_max as f32) * 84.0).max(4.0)
                                } else {
                                    2.0
                                };
                                let is_peak = h as i32 == stats.peak_hour;
                                div().flex_1().h(px(bh)).rounded_t(px(3.0)).bg(if is_peak {
                                    theme.accent
                                } else if c > 0 {
                                    with_alpha(theme.accent, 0.45)
                                } else {
                                    theme.surface_overlay
                                })
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .text_size(px(9.5))
                            .text_color(theme.text_tertiary)
                            .child("12a")
                            .child("6a")
                            .child("12p")
                            .child("6p")
                            .child("11p"),
                    ),
            )
            .child(div().flex().flex_col().gap_1().children(
                stats.weekday_totals.iter().enumerate().map(|(w, &c)| {
                    let pct = (c as f32 / weekday_max as f32).clamp(0.0, 1.0);
                    let is_busiest = w as i32 == stats.busiest_weekday;
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(11.0))
                        .child(
                            div()
                                .w(px(28.0))
                                .text_color(theme.text_tertiary)
                                .child(WEEKDAY_SHORT[w]),
                        )
                        .child(
                            div()
                                .flex_1()
                                .h(px(7.0))
                                .rounded_full()
                                .bg(theme.surface_overlay)
                                .overflow_hidden()
                                .child(div().h_full().w(gpui::relative(pct)).rounded_full().bg(
                                    if is_busiest {
                                        theme.accent
                                    } else {
                                        with_alpha(theme.accent, 0.55)
                                    },
                                )),
                        )
                        .child(
                            div()
                                .w(px(38.0))
                                .text_right()
                                .text_color(theme.text_secondary)
                                .child(format_num(c)),
                        )
                }),
            ))
            .into_any_element();

        let day_card = self.render_card(
            "Time of day",
            if (6..18).contains(&stats.peak_hour) {
                WaveIcon::Sun
            } else {
                WaveIcon::Moon
            },
            &if stats.peak_hour < 0 {
                "no plays yet".to_string()
            } else {
                format!("peaks at {}", format_hour(stats.peak_hour))
            },
            day_body,
            None,
        );

        let habits_row = div()
            .flex()
            .flex_wrap()
            .gap_4()
            .child(div().flex_1().min_w(px(420.0)).child(clock_card))
            .child(div().w(px(320.0)).min_w(px(260.0)).child(day_card));

        // Year calendar heatmap
        let cal = build_calendar(idx, 53);
        let cal_max = cal
            .iter()
            .flat_map(|col| col.iter().map(|c| c.plays))
            .max()
            .unwrap_or(1)
            .max(1);
        let cal_total: i64 = cal.iter().flat_map(|c| c.iter().map(|d| d.plays)).sum();
        let cal_active = cal
            .iter()
            .flat_map(|c| c.iter().filter(|d| d.plays > 0))
            .count();

        let cal_body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .gap(px(3.0))
                    .child(
                        div()
                            .w(px(26.0))
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .text_size(px(9.5))
                            .text_color(theme.text_tertiary)
                            .child(div().h(px(10.0)))
                            .child(div().h(px(10.0)).child("Mon"))
                            .child(div().h(px(10.0)))
                            .child(div().h(px(10.0)).child("Wed"))
                            .child(div().h(px(10.0)))
                            .child(div().h(px(10.0)).child("Fri"))
                            .child(div().h(px(10.0))),
                    )
                    .children(cal.iter().enumerate().map(|(ci, col)| {
                        div().flex_1().flex().flex_col().gap(px(3.0)).children(
                            col.iter().enumerate().map(|(di, cell)| {
                                if cell.future {
                                    return div().h(px(10.0)).into_any_element();
                                }
                                let alpha = if cell.plays == 0 {
                                    0.0
                                } else {
                                    let r = cell.plays as f32 / cal_max as f32;
                                    if r > 0.75 {
                                        1.0
                                    } else if r > 0.45 {
                                        0.76
                                    } else if r > 0.20 {
                                        0.52
                                    } else {
                                        0.30
                                    }
                                };
                                let bg = if cell.plays == 0 {
                                    theme.surface_overlay
                                } else {
                                    with_alpha(theme.accent, alpha)
                                };
                                let c_day = cell.day;
                                let c_plays = cell.plays;
                                let is_sel = self.selection.as_ref().is_some_and(|sel| {
                                    sel.from == c_day && sel.to == c_day && sel.hour.is_none()
                                });
                                div()
                                    .id(SharedString::from(format!("cal-{ci}-{di}")))
                                    .h(px(10.0))
                                    .rounded(px(2.5))
                                    .bg(bg)
                                    .when(is_sel, |d| d.border_1().border_color(theme.text_primary))
                                    .when(c_plays > 0, |d| {
                                        d.cursor_pointer().on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                let next = SliceSelection {
                                                    title: format_day_long(c_day),
                                                    from: c_day,
                                                    to: c_day,
                                                    hour: None,
                                                    weekday: None,
                                                };
                                                if this.selection.as_ref() == Some(&next) {
                                                    this.selection = None;
                                                } else {
                                                    this.selection = Some(next);
                                                }
                                                cx.notify();
                                            }),
                                        )
                                    })
                                    .into_any_element()
                            }),
                        )
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_1()
                    .text_size(px(10.0))
                    .text_color(theme.text_tertiary)
                    .child("Less")
                    .children([0.0f32, 0.30, 0.52, 0.76, 1.0].into_iter().map(|a| {
                        div().size(px(10.0)).rounded(px(2.0)).bg(if a == 0.0 {
                            theme.surface_overlay
                        } else {
                            with_alpha(theme.accent, a)
                        })
                    }))
                    .child("More"),
            )
            .into_any_element();

        let cal_card = self.render_card(
            "Past year",
            WaveIcon::History,
            &format!(
                "{} plays on {} days · click a day to inspect",
                format_num(cal_total),
                cal_active
            ),
            cal_body,
            None,
        );

        // Highlights row
        let hover_bg = theme.surface_hover;
        let mut highlights = div().flex().flex_wrap().gap_3();
        if let Some(top) = stats.top_artists.first() {
            let item_c = top.clone();
            let art = artwork_tile(
                &self.artwork,
                self.art_for(top, RankKind::Artist).as_deref(),
                &top.name,
                56.0,
                28.0,
                theme,
                cx,
            );
            highlights = highlights.child(
                div()
                    .id("hl-top-artist")
                    .flex_1()
                    .min_w(px(220.0))
                    .p_3p5()
                    .rounded(px(14.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg_elevated)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .gap_3()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.open_item(&item_c, RankKind::Artist, cx);
                        }),
                    )
                    .child(art)
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.accent)
                                    .child("TOP ARTIST"),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .child(top.name.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child(format!(
                                        "{} plays · {}",
                                        format_num(top.plays),
                                        format_duration(top.seconds, true)
                                    )),
                            ),
                    ),
            );
        }
        if let Some(tt) = stats.top_tracks.first() {
            let item_c = tt.clone();
            let art = artwork_tile(
                &self.artwork,
                self.art_for(tt, RankKind::Track).as_deref(),
                &tt.name,
                56.0,
                10.0,
                theme,
                cx,
            );
            highlights = highlights.child(
                div()
                    .id("hl-top-track")
                    .flex_1()
                    .min_w(px(220.0))
                    .p_3p5()
                    .rounded(px(14.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg_elevated)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .gap_3()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.open_item(&item_c, RankKind::Track, cx);
                        }),
                    )
                    .child(art)
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.accent)
                                    .child("TOP TRACK"),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .child(tt.name.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child(format!(
                                        "{} · {} plays",
                                        tt.artist,
                                        format_num(tt.plays)
                                    )),
                            ),
                    ),
            );
        }
        if let Some((ref name, _, run, day)) = stats.on_repeat {
            highlights = highlights.child(
                div()
                    .flex_1()
                    .min_w(px(220.0))
                    .p_3p5()
                    .rounded(px(14.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg_elevated)
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .size(px(56.0))
                            .rounded(px(12.0))
                            .bg(theme.accent_soft)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xl()
                            .text_color(theme.accent)
                            .child(icon_box(
                                theme.icon(WaveIcon::Repeat),
                                IconSize::Xl,
                                theme.accent,
                            )),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.accent)
                                    .child("ON REPEAT"),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .child(name.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child(format!(
                                        "{run}× in a row · {}",
                                        relative_day_label(day, idx.today_day)
                                    )),
                            ),
                    ),
            );
        }
        if let Some((b_day, b_plays, b_sec)) = stats.biggest_day {
            let (_, mo, dom) = civil_from_days(b_day);
            let mon_s = MONTH_SHORT
                .get(mo.saturating_sub(1))
                .copied()
                .unwrap_or("Jan");
            highlights = highlights.child(
                div()
                    .id("hl-biggest-day")
                    .flex_1()
                    .min_w(px(220.0))
                    .p_3p5()
                    .rounded(px(14.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg_elevated)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .gap_3()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.selection = Some(SliceSelection {
                                title: format_day_long(b_day),
                                from: b_day,
                                to: b_day,
                                hour: None,
                                weekday: None,
                            });
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .size(px(56.0))
                            .rounded(px(12.0))
                            .bg(theme.accent_soft)
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.accent)
                                    .child(format!("{dom}")),
                            )
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.accent)
                                    .child(mon_s.to_uppercase()),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.accent)
                                    .child("BIGGEST DAY"),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .child(relative_day_label(b_day, idx.today_day)),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child(format!(
                                        "{} plays · {}",
                                        format_num(b_plays),
                                        format_duration(b_sec, true)
                                    )),
                            ),
                    ),
            );
        }

        // Top tracks & Top artists previews
        let tracks_max = stats.top_tracks.first().map(|i| i.plays).unwrap_or(1);
        let tracks_preview = div()
            .flex()
            .flex_col()
            .gap_0p5()
            .children(stats.top_tracks.iter().take(8).map(|item| {
                self.render_ranked_row(
                    item,
                    RankKind::Track,
                    true,
                    tracks_max,
                    stats.has_prev,
                    now_sec,
                    "ov-t",
                    cx,
                )
            }))
            .into_any_element();
        let see_tracks = Button::new("ov-see-tracks")
            .ghost()
            .xsmall()
            .label(format!(
                "See all {}",
                format_num(stats.top_tracks.len() as i64)
            ))
            .on_click(cx.listener(|this, _, _, cx| {
                this.tab = StatsTab::Tracks;
                this.limit = PAGE_SIZE;
                cx.notify();
            }))
            .into_any_element();

        let artists_max = stats.top_artists.first().map(|i| i.plays).unwrap_or(1);
        let artists_preview = div()
            .flex()
            .flex_col()
            .gap_0p5()
            .children(stats.top_artists.iter().take(8).map(|item| {
                self.render_ranked_row(
                    item,
                    RankKind::Artist,
                    true,
                    artists_max,
                    stats.has_prev,
                    now_sec,
                    "ov-a",
                    cx,
                )
            }))
            .into_any_element();
        let see_artists = Button::new("ov-see-artists")
            .ghost()
            .xsmall()
            .label(format!(
                "See all {}",
                format_num(stats.top_artists.len() as i64)
            ))
            .on_click(cx.listener(|this, _, _, cx| {
                this.tab = StatsTab::Artists;
                this.limit = PAGE_SIZE;
                cx.notify();
            }))
            .into_any_element();

        let top_lists_row = div()
            .flex()
            .flex_wrap()
            .gap_4()
            .child(div().flex_1().min_w(px(340.0)).child(self.render_card(
                "Top tracks",
                WaveIcon::Music,
                scope,
                tracks_preview,
                Some(see_tracks),
            )))
            .child(div().flex_1().min_w(px(340.0)).child(self.render_card(
                "Top artists",
                WaveIcon::Artist,
                scope,
                artists_preview,
                Some(see_artists),
            )));

        // Genres preview
        let genres_card = genre_data.filter(|gd| !gd.items.is_empty()).map(|gd| {
            let max_gp = gd.items.iter().map(|g| g.plays).max().unwrap_or(1);
            let body = div()
                .flex()
                .flex_wrap()
                .gap_2()
                .children(gd.items.iter().take(6).map(|g| {
                    div()
                        .w(px(360.0))
                        .flex_1()
                        .min_w(px(280.0))
                        .child(self.render_genre_row(g, stats, true, max_gp, "ov-g", cx))
                }))
                .into_any_element();
            let see_genres = Button::new("ov-see-genres")
                .ghost()
                .xsmall()
                .label(format!("See all {}", format_num(gd.items.len() as i64)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.tab = StatsTab::Genres;
                    cx.notify();
                }))
                .into_any_element();
            self.render_card(
                "Top genres",
                WaveIcon::Genres,
                &format!("{scope} · from Apple Music"),
                body,
                Some(see_genres),
            )
        });

        // Top albums preview
        let albums_card = if !stats.top_albums.is_empty() {
            let grid = div()
                .flex()
                .flex_wrap()
                .gap_3()
                .children(stats.top_albums.iter().take(8).map(|al| {
                    let item_c = al.clone();
                    let art = artwork_tile(
                        &self.artwork,
                        self.art_for(al, RankKind::Album).as_deref(),
                        &al.name,
                        120.0,
                        10.0,
                        theme,
                        cx,
                    );
                    div()
                        .id(SharedString::from(format!("ov-album-{}", al.rank)))
                        .w(px(136.0))
                        .p_2()
                        .rounded(px(12.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.open_item(&item_c, RankKind::Album, cx);
                            }),
                        )
                        .child(
                            div().relative().child(art).child(
                                div()
                                    .absolute()
                                    .top(px(6.0))
                                    .left(px(6.0))
                                    .px_1p5()
                                    .py(px(1.0))
                                    .rounded_full()
                                    .bg(with_alpha(gpui::rgb(0x000000).into(), 0.68))
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(gpui::rgb(0xffffff))
                                    .child(format!("#{}", al.rank)),
                            ),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(al.name.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.0))
                                .text_color(theme.text_secondary)
                                .child(al.artist.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme.text_tertiary)
                                .child(format!("{} plays", format_num(al.plays))),
                        )
                }))
                .into_any_element();
            let see_albums = Button::new("ov-see-albums")
                .ghost()
                .xsmall()
                .label(format!(
                    "See all {}",
                    format_num(stats.top_albums.len() as i64)
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.tab = StatsTab::Albums;
                    this.limit = PAGE_SIZE;
                    cx.notify();
                }))
                .into_any_element();
            Some(self.render_card("Top albums", WaveIcon::Album, scope, grid, Some(see_albums)))
        } else {
            None
        };

        // Discoveries + Recently played
        let recent_body =
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .children(
                    stats.history.iter().take(8).filter_map(|&pi| {
                        self.render_play_row(pi, idx, true, now_sec, "ov-rec", cx)
                    }),
                )
                .into_any_element();
        let see_history = Button::new("ov-see-history")
            .ghost()
            .xsmall()
            .label("Full history")
            .on_click(cx.listener(|this, _, _, cx| {
                this.tab = StatsTab::History;
                this.limit = PAGE_SIZE;
                cx.notify();
            }))
            .into_any_element();
        let recent_card = self.render_card(
            "Recently played",
            WaveIcon::History,
            "",
            recent_body,
            Some(see_history),
        );

        let bottom_row = if stats.has_prev {
            let disc_body = if !stats.new_artists.is_empty() {
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(stats.new_artists.iter().take(12).map(|a| {
                        let item_c = a.clone();
                        let art = artwork_tile(
                            &self.artwork,
                            self.art_for(a, RankKind::Artist).as_deref(),
                            &a.name,
                            56.0,
                            28.0,
                            theme,
                            cx,
                        );
                        div()
                            .id(SharedString::from(format!("ov-disc-{}", a.key)))
                            .w(px(104.0))
                            .p_2()
                            .rounded(px(12.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_1()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.open_item(&item_c, RankKind::Artist, cx);
                                }),
                            )
                            .child(art)
                            .child(
                                div()
                                    .w_full()
                                    .text_center()
                                    .truncate()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(a.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme.text_tertiary)
                                    .child(format!(
                                        "{} {}",
                                        format_num(a.plays),
                                        if a.plays == 1 { "play" } else { "plays" }
                                    )),
                            )
                    }))
                    .into_any_element()
            } else {
                div()
                    .py_6()
                    .text_center()
                    .text_xs()
                    .text_color(theme.text_tertiary)
                    .child(format!("No new artists {scope}. Try a radio or genre mix."))
                    .into_any_element()
            };
            let disc_card = self.render_card(
                "New discoveries",
                WaveIcon::Sparkles,
                &format!("artists you first played {scope}"),
                disc_body,
                None,
            );
            div()
                .flex()
                .flex_wrap()
                .gap_4()
                .child(div().flex_1().min_w(px(320.0)).child(disc_card))
                .child(div().flex_1().min_w(px(320.0)).child(recent_card))
        } else {
            div().child(recent_card)
        };

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(tiles)
            .when_some(persona_card, |el, c| el.child(c))
            .child(timeline_card)
            .when_some(inspector_card, |el, c| el.child(c))
            .child(habits_row)
            .child(cal_card)
            .child(highlights)
            .child(top_lists_row)
            .when_some(genres_card, |el, c| el.child(c))
            .when_some(albums_card, |el, c| el.child(c))
            .child(bottom_row)
            .into_any_element()
    }

    fn render_ranked_tab(
        &self,
        stats: &StatsResult,
        kind: RankKind,
        now_sec: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let scope = self.period.scope();
        let source = match kind {
            RankKind::Track => &stats.top_tracks,
            RankKind::Artist => &stats.top_artists,
            RankKind::Album => &stats.top_albums,
        };
        let q = self.filter_query.trim().to_lowercase();
        let mut filtered: Vec<&RankedItem> = source
            .iter()
            .filter(|i| {
                q.is_empty()
                    || i.name.to_lowercase().contains(&q)
                    || i.artist.to_lowercase().contains(&q)
                    || i.album.to_lowercase().contains(&q)
            })
            .collect();

        match self.sort_key {
            SortKey::Plays => {}
            SortKey::Time => filtered.sort_by(|a, b| b.seconds.cmp(&a.seconds)),
            SortKey::Recent => filtered.sort_by(|a, b| b.last_at.cmp(&a.last_at)),
            SortKey::Name => {
                filtered.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            }
        }

        let list_max = source.first().map(|i| i.plays).unwrap_or(1);
        let tab_word = match kind {
            RankKind::Track => "tracks",
            RankKind::Artist => "artists",
            RankKind::Album => "albums",
        };
        let count_text = if q.is_empty() {
            format!("{} {tab_word} · {scope}", format_num(source.len() as i64))
        } else {
            format!(
                "{} of {} {tab_word} · {scope}",
                format_num(filtered.len() as i64),
                format_num(source.len() as i64)
            )
        };

        let toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(px(280.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg_elevated)
                    .px_2()
                    .child(
                        TextInput::new(&self.filter_input)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .p_0p5()
                    .children(SortKey::ALL.into_iter().map(|sk| {
                        let active = self.sort_key == sk;
                        Button::new(SharedString::from(format!("stats-sort-{}", sk.id())))
                            .xsmall()
                            .label(sk.label())
                            .when(active, |b| b.primary())
                            .when(!active, |b| b.ghost())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.sort_key = sk;
                                cx.notify();
                            }))
                    })),
            )
            .child(
                div()
                    .ml_auto()
                    .text_xs()
                    .text_color(theme.text_tertiary)
                    .child(count_text),
            );

        if filtered.is_empty() {
            return div()
                .flex()
                .flex_col()
                .gap_3()
                .child(toolbar)
                .child(
                    div()
                        .rounded(px(14.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.bg_elevated)
                        .py_12()
                        .text_center()
                        .text_xs()
                        .text_color(theme.text_tertiary)
                        .child(if q.is_empty() {
                            format!("Nothing played {scope}.")
                        } else {
                            "No matches.".to_string()
                        }),
                )
                .into_any_element();
        }

        let remaining = filtered.len().saturating_sub(self.limit);
        let rows = filtered.into_iter().take(self.limit).map(|item| {
            self.render_ranked_row(
                item,
                kind,
                false,
                list_max,
                stats.has_prev,
                now_sec,
                "tab",
                cx,
            )
        });

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(toolbar)
            .child(
                div()
                    .rounded(px(14.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg_elevated)
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .px_2()
                            .pb_1p5()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_tertiary)
                            .child(div().w(px(26.0)).text_center().child("#"))
                            .child(div().flex_1().pl(px(54.0)).child(match kind {
                                RankKind::Track => "TRACK",
                                RankKind::Artist => "ARTIST",
                                RankKind::Album => "ALBUM",
                            }))
                            .child(div().w(px(84.0)).text_right().child("LAST PLAYED"))
                            .child(div().w(px(64.0)).text_right().child("TIME"))
                            .child(div().w(px(48.0)).text_right().child("SHARE"))
                            .child(div().w(px(72.0)).text_right().child("PLAYS")),
                    )
                    .children(rows),
            )
            .when(remaining > 0, |el| {
                el.child(
                    div().flex().justify_center().child(
                        Button::new("stats-ranked-more")
                            .outline()
                            .label(format!(
                                "Show more ({} remaining)",
                                format_num(remaining as i64)
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.limit += PAGE_SIZE;
                                cx.notify();
                            })),
                    ),
                )
            })
            .into_any_element()
    }

    fn render_genres_tab(
        &self,
        idx: &IndexedLog,
        stats: &StatsResult,
        genre_data: Option<&GenreStatsData>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let scope = self.period.scope();
        let Some(gd) = genre_data else {
            return div()
                .rounded(px(14.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.bg_elevated)
                .p_8()
                .text_center()
                .text_sm()
                .text_color(theme.text_secondary)
                .child("Loading Apple Music genres...")
                .into_any_element();
        };

        if gd.total_plays == 0 {
            return div()
                .rounded(px(14.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.bg_elevated)
                .py_12()
                .px_6()
                .text_center()
                .text_sm()
                .text_color(theme.text_secondary)
                .child(format!(
                    "No plays {scope}. Pick a longer period to see your genres."
                ))
                .into_any_element();
        }

        let genres_pending = self.genres.iter().filter(|g| g.is_none()).count();
        if gd.items.is_empty() {
            let total_tracks = idx.log.tracks.len().max(1);
            let known = idx.log.tracks.len().saturating_sub(genres_pending);
            let pct = (known as f32 / total_tracks as f32).clamp(0.02, 1.0);
            return div()
                .rounded(px(16.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.bg_elevated)
                .p_6()
                .flex()
                .items_center()
                .gap_5()
                .child(
                    div()
                        .size(px(72.0))
                        .rounded(px(14.0))
                        .bg(theme.accent_soft)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_2xl()
                        .text_color(theme.accent)
                        .child(icon_box(
                            theme.icon(WaveIcon::Genres),
                            IconSize::Xl,
                            theme.accent,
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .text_size(px(10.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.accent)
                                .child("GENRES · FROM APPLE MUSIC"),
                        )
                        .child(
                            div()
                                .text_xl()
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text_primary)
                                .child("Finding your genres…"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.text_secondary)
                                .child(format!(
                                    "{} of {} songs looked up. This fills in on its own in the background, most-played first.",
                                    format_num(known as i64),
                                    format_num(idx.log.tracks.len() as i64)
                                )),
                        )
                        .child(
                            div()
                                .mt_2()
                                .h(px(5.0))
                                .max_w(px(360.0))
                                .rounded_full()
                                .bg(theme.surface_overlay)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui::relative(pct))
                                        .rounded_full()
                                        .bg(theme.accent),
                                ),
                        ),
                )
                .into_any_element();
        }

        let real: Vec<&GenreStat> = gd.items.iter().filter(|g| g.genre != OTHER_GENRE).collect();
        let max_gp = gd.items.iter().map(|g| g.plays).max().unwrap_or(1);

        let hero = real.first().map(|&lead| {
            let lead_c = lead.clone();
            let stats_c = stats.clone();
            div()
                .rounded(px(16.0))
                .border_1()
                .border_color(with_alpha(theme.accent, 0.35))
                .bg(theme.bg_elevated)
                .p_5()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_5()
                .child(
                    div()
                        .size(px(120.0))
                        .rounded(px(14.0))
                        .bg(theme.accent_soft)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(40.0))
                        .text_color(theme.accent)
                        .child(icon_box(
                            theme.icon(WaveIcon::Genres),
                            IconSize::Xl,
                            theme.accent,
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(220.0))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(10.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.accent)
                                .child(format!("YOUR TOP GENRE · {}", scope.to_uppercase())),
                        )
                        .child(
                            div()
                                .text_size(px(28.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text_primary)
                                .child(lead.genre.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.text_secondary)
                                .child(format!(
                                    "{} of your plays · {} plays · {} · {} {}",
                                    pct_str(lead.share),
                                    format_num(lead.plays),
                                    format_duration(lead.seconds, false),
                                    format_num(lead.tracks as i64),
                                    if lead.tracks == 1 { "song" } else { "songs" }
                                )),
                        )
                        .when(!lead.top_artists.is_empty(), |el| {
                            el.child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme.text_tertiary)
                                    .child(format!("Mostly {}", lead.top_artists.join(", "))),
                            )
                        })
                        .child(
                            div().mt_2().child(
                                Button::new("play-top-genre")
                                    .primary()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(icon_box(
                                                theme.icon(WaveIcon::Play),
                                                IconSize::Xs,
                                                theme.on_accent,
                                            ))
                                            .child(format!("Play {}", lead.genre)),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.play_genre(&lead_c, &stats_c, cx);
                                    })),
                            ),
                        ),
                )
                .child(
                    div()
                        .pl_5()
                        .border_l_1()
                        .border_color(theme.border)
                        .flex()
                        .flex_col()
                        .gap_2p5()
                        .child(
                            div()
                                .child(
                                    div()
                                        .text_lg()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme.text_primary)
                                        .child(format_num(real.len() as i64)),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_tertiary)
                                        .child(if real.len() == 1 {
                                            "genre heard"
                                        } else {
                                            "genres heard"
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .child(
                                    div()
                                        .text_lg()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme.text_primary)
                                        .child(pct_str(gd.covered)),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_tertiary)
                                        .child("of plays matched"),
                                ),
                        )
                        .when_some(real.get(1), |el, runner| {
                            el.child(
                                div()
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.text_primary)
                                            .child(runner.genre.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(theme.text_tertiary)
                                            .child(format!(
                                                "runner-up · {}",
                                                pct_str(runner.share)
                                            )),
                                    ),
                            )
                        }),
                )
        });

        let list_body = div()
            .flex()
            .flex_col()
            .gap_0p5()
            .children(
                gd.items
                    .iter()
                    .map(|g| self.render_genre_row(g, stats, false, max_gp, "tab-g", cx)),
            )
            .into_any_element();

        div()
            .flex()
            .flex_col()
            .gap_4()
            .when_some(hero, |el, h| el.child(h))
            .child(self.render_card(
                "All genres",
                WaveIcon::Genres,
                &format!(
                    "{scope} · {} {}",
                    format_num(real.len() as i64),
                    if real.len() == 1 { "genre" } else { "genres" }
                ),
                list_body,
                None,
            ))
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.text_tertiary)
                    .child(if genres_pending > 0 {
                        format!(
                            "Genres come from Apple Music. Songs Apple has no genre for are grouped under Other. Looking up {} more {} in the background…",
                            format_num(genres_pending as i64),
                            if genres_pending == 1 { "song" } else { "songs" }
                        )
                    } else {
                        "Genres come from Apple Music. Songs Apple has no genre for are grouped under Other."
                            .to_string()
                    }),
            )
            .into_any_element()
    }

    fn render_history_tab(
        &self,
        idx: &IndexedLog,
        stats: &StatsResult,
        now_sec: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let scope = self.period.scope();
        let q = self.filter_query.trim().to_lowercase();

        let mut matching = Vec::new();
        for &pi in &stats.history {
            if !q.is_empty() {
                if let Some(&ti) = idx.log.track.get(pi) {
                    if let Some([t, a, al]) = idx.log.tracks.get(ti as usize) {
                        if !t.to_lowercase().contains(&q)
                            && !a.to_lowercase().contains(&q)
                            && !al.to_lowercase().contains(&q)
                        {
                            continue;
                        }
                    }
                }
            }
            matching.push(pi);
        }

        let total = matching.len();
        let max_show = self.limit * 4;
        let mut groups: Vec<(i64, Vec<usize>, i64)> = Vec::new();
        let mut shown = 0usize;
        for &pi in matching.iter().take(max_show) {
            shown += 1;
            let day = idx.day[pi];
            let dur = seconds_of(idx.log.dur[pi]);
            if let Some(last) = groups.last_mut().filter(|g| g.0 == day) {
                last.1.push(pi);
                last.2 += dur;
            } else {
                groups.push((day, vec![pi], dur));
            }
        }

        let toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(px(280.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg_elevated)
                    .px_2()
                    .child(
                        TextInput::new(&self.filter_input)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false),
                    ),
            )
            .child(
                div()
                    .ml_auto()
                    .text_xs()
                    .text_color(theme.text_tertiary)
                    .child(format!("{} plays · {scope}", format_num(total as i64))),
            );

        if groups.is_empty() {
            return div()
                .flex()
                .flex_col()
                .gap_3()
                .child(toolbar)
                .child(
                    div()
                        .rounded(px(14.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.bg_elevated)
                        .py_12()
                        .text_center()
                        .text_xs()
                        .text_color(theme.text_tertiary)
                        .child(if q.is_empty() {
                            format!("Nothing played {scope}.")
                        } else {
                            "No matches.".to_string()
                        }),
                )
                .into_any_element();
        }

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(toolbar)
            .children(groups.into_iter().map(|(day, plays, sec)| {
                let count = plays.len();
                div()
                    .rounded(px(14.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg_elevated)
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap_2()
                            .px_2()
                            .pt_1()
                            .pb_1p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(relative_day_label(day, idx.today_day)),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_tertiary)
                                    .child(format!(
                                        "{count} plays · {}",
                                        format_duration(sec, true)
                                    )),
                            ),
                    )
                    .children(
                        plays.into_iter().filter_map(|pi| {
                            self.render_play_row(pi, idx, false, now_sec, "hist", cx)
                        }),
                    )
            }))
            .when(total > shown, |el| {
                el.child(
                    div().flex().justify_center().child(
                        Button::new("stats-history-more")
                            .outline()
                            .label(format!(
                                "Show more ({} remaining)",
                                format_num((total - shown) as i64)
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.limit += PAGE_SIZE;
                                cx.notify();
                            })),
                    ),
                )
            })
            .into_any_element()
    }
}

impl Render for StatsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.needs_refresh {
            self.needs_refresh = false;
            self.refresh(cx);
        }
        let theme = &self.theme;
        let now_sec = now_unix_secs();
        let stats_opt = self
            .indexed
            .as_ref()
            .map(|idx| compute_stats(idx, self.period));
        let genre_data = self.indexed.as_ref().and_then(|idx| {
            if self.genres.is_empty() {
                None
            } else {
                Some(compute_genre_stats(idx, self.period, &self.genres))
            }
        });

        let total_plays_ever = self.indexed.as_ref().map(|i| i.log.at.len()).unwrap_or(0);
        let subtitle = stats_opt
            .as_ref()
            .and_then(|s| s.first_day_ever)
            .filter(|_| total_plays_ever > 0)
            .map(|fd| {
                format!(
                    "{} plays since {}",
                    format_num(total_plays_ever as i64),
                    format_day_short(fd)
                )
            });

        let header = div()
            .flex()
            .flex_wrap()
            .items_end()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(22.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child("Statistics"),
                    )
                    .when_some(subtitle, |el, sub| {
                        el.child(div().text_xs().text_color(theme.text_tertiary).child(sub))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        // rounded-full bordered period switcher, p-1.
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_0p5()
                            .rounded_full()
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.bg_elevated)
                            .p_1()
                            .children(PeriodId::ALL.into_iter().map(|p| {
                                let active = self.period == p;
                                div()
                                    .id(SharedString::from(format!("stats-period-{}", p.id())))
                                    .px(px(12.0))
                                    .py(px(4.0))
                                    .rounded_full()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .when(active, |el| {
                                        el.bg(theme.accent).text_color(theme.on_accent)
                                    })
                                    .when(!active, |el| {
                                        el.text_color(theme.text_secondary)
                                            .cursor_pointer()
                                            .hover(move |s| s.text_color(theme.text_primary))
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.period = p;
                                            this.selection = None;
                                            this.limit = PAGE_SIZE;
                                            cx.notify();
                                        }),
                                    )
                                    .child(p.label())
                            })),
                    )
                    .child(
                        // Ghost sm refresh: 34px hit area, 14px glyph.
                        div()
                            .id("stats-refresh")
                            .w(px(34.0))
                            .h(px(34.0))
                            .rounded(px(10.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.surface_hover))
                            .tooltip(|window, cx| {
                                gpui_component::tooltip::Tooltip::new("Reload statistics")
                                    .build(window, cx)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.refresh(cx);
                                }),
                            )
                            .child(if self.loading {
                                div()
                                    .text_size(px(14.0))
                                    .text_color(theme.text_primary)
                                    .child("…")
                                    .into_any_element()
                            } else {
                                icon_box_px(
                                    theme.icon(WaveIcon::Refresh),
                                    14.0,
                                    theme.text_primary,
                                )
                                .into_any_element()
                            }),
                    ),
            );

        let tabs = div()
            .flex()
            .items_center()
            .gap_1()
            .border_b_1()
            .border_color(theme.border_soft)
            .children(StatsTab::ALL.into_iter().map(|t| {
                let active = self.tab == t;
                div()
                    .id(SharedString::from(format!("stats-tab-{}", t.id())))
                    .mr_3()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .border_b_2()
                    .border_color(if active {
                        theme.accent
                    } else {
                        with_alpha(theme.accent, 0.0)
                    })
                    .px_0p5()
                    .py_2()
                    .text_size(px(13.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if active {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    })
                    .cursor_pointer()
                    .when(!active, |el| el.hover(move |s| s.text_color(theme.text_primary)))
                    .child(icon_box_px(
                        theme.icon(t.icon()),
                        14.0,
                        if active {
                            theme.text_primary
                        } else {
                            theme.text_secondary
                        },
                    ))
                    .child(t.label().to_string())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.tab = t;
                            this.limit = PAGE_SIZE;
                            cx.notify();
                        }),
                    )
            }));

        let body: AnyElement = if let Some(ref err) = self.load_error {
            div()
                .rounded(px(12.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.bg_elevated)
                .p_6()
                .flex()
                .items_center()
                .justify_center()
                .gap_2()
                .text_sm()
                .text_color(theme.text_secondary)
                .child(err.clone())
                .child(
                    Button::new("stats-retry")
                        .ghost()
                        .small()
                        .label("Try again")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.refresh(cx);
                        })),
                )
                .into_any_element()
        } else if self.indexed.is_none() {
            div()
                .py_12()
                .text_center()
                .text_sm()
                .text_color(theme.text_secondary)
                .child("Loading listening statistics...")
                .into_any_element()
        } else if total_plays_ever == 0 {
            div()
                .rounded(px(14.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.bg_elevated)
                .px_6()
                .py(px(56.0))
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_2xl()
                        .text_color(theme.accent)
                        .child(icon_box(
                            theme.icon(WaveIcon::Stats),
                            IconSize::Xl,
                            theme.accent,
                        )),
                )
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child("No listening history yet"),
                )
                .child(
                    div()
                        .max_w(px(420.0))
                        .text_center()
                        .text_xs()
                        .text_color(theme.text_secondary)
                        .child("Every song you play is logged on this device only. Come back after a few tracks to see your charts, habits and top lists."),
                )
                .into_any_element()
        } else if let (Some(idx), Some(stats)) = (self.indexed.as_ref(), stats_opt.as_ref()) {
            match self.tab {
                StatsTab::Overview => {
                    self.render_overview(idx, stats, genre_data.as_ref(), now_sec, cx)
                }
                StatsTab::Tracks => self.render_ranked_tab(stats, RankKind::Track, now_sec, cx),
                StatsTab::Artists => self.render_ranked_tab(stats, RankKind::Artist, now_sec, cx),
                StatsTab::Albums => self.render_ranked_tab(stats, RankKind::Album, now_sec, cx),
                StatsTab::Genres => self.render_genres_tab(idx, stats, genre_data.as_ref(), cx),
                StatsTab::History => self.render_history_tab(idx, stats, now_sec, cx),
            }
        } else {
            div().into_any_element()
        };

        div()
            .id("stats-view-scroll")
            .size_full()
            .min_h_0().scroll_y("scroll:views/stats.rs:5086")
            .px_6()
            .pt(px(22.0))
            .pb_12()
            .flex()
            .flex_col()
            .gap_5()
            .child(header)
            .child(tabs)
            .child(body)
    }
}
