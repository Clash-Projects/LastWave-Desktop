use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    div, img, prelude::*, px, AnyElement, App, Bounds, Context, Entity, FontWeight, ObjectFit,
    Pixels, RenderImage, Size, Window,
};
use lastwave_core::storage::artwork_cache::ArtworkCache as DiskArtworkCache;

use crate::theme::{icon_box_px, AppTheme, WaveIcon};

use super::palette::{palette_from_pixels, ArtworkPalette};

/// Bounded LRU of decoded, downscaled GPU-ready images.
///
/// Entries are downscaled to their display-size budget, rather than retaining
/// full-size original covers. Small track-row images use the 96px bucket.
const MAX_MEMORY_ENTRIES: usize = 192;
/// Bound retained pixel data as well as entry count; large covers cost much
/// more than row thumbnails. GPU atlas copies are additional to this budget.
const MAX_MEMORY_BYTES: usize = 48 * 1024 * 1024;
/// Bound the entire read/fetch/decode pipeline, including encoded bytes waiting
/// for a decoder. A warm disk cache can otherwise dispatch a whole page of
/// full-size decodes to Tokio's blocking pool at startup.
const MAX_CONCURRENT_LOADS: usize = 12;
/// Fetches may overlap network latency, but full-size pixel buffers stay bounded.
const MAX_CONCURRENT_DECODES: usize = 4;
/// Decode budget for the baked glass backdrop: tiny and pre-blurred, so the
/// GPU's upscale of it reads as frosted glass with no per-frame blur work.
pub const BACKDROP_EDGE: u32 = 40;
/// Covers asked for within this long of the newest request belong to what is
/// on screen now.
const ON_SCREEN: Duration = Duration::from_millis(300);
/// Freshly decoded artwork fades in over this long instead of popping in.
const FADE_IN: Duration = Duration::from_millis(160);

struct PendingLoad {
    url: String,
    max_edge: u32,
    asked: Instant,
    seq: u64,
}

/// App-level artwork cache: bounded LRU of decoded images + in-flight
/// deduplication backed by `AppState.http` and
/// `lastwave_core::storage::artwork_cache::ArtworkCache`.
pub struct ArtworkCache {
    http: reqwest::Client,
    disk: Arc<DiskArtworkCache>,
    load_slots: Arc<tokio::sync::Semaphore>,
    decode_slots: Arc<tokio::sync::Semaphore>,
    entries: HashMap<String, Arc<RenderImage>>,
    memory_bytes: usize,
    order: VecDeque<String>,
    // A cached GPUI view can reuse its placeholder even when the shell redraws.
    // Track each consumer of a coalesced request until the image is ready.
    in_flight: HashMap<String, HashSet<gpui::EntityId>>,
    /// Requests still waiting for a load slot, keyed like `in_flight`.
    pending: HashMap<String, PendingLoad>,
    next_seq: u64,
    failed: HashSet<String>,
    /// Load time of images still fading in; empty at rest.
    fresh: HashMap<String, Instant>,
    fading_views: HashSet<gpui::EntityId>,
    fade_ticking: bool,
    /// Baked radial-gradient textures keyed by colour+size (spotlight aura).
    glows: HashMap<u64, Arc<RenderImage>>,
    /// Fine grain texture for the glass-stage dither layer.
    noise: Option<Arc<RenderImage>>,
    /// Cover palettes, keyed by artwork URL (bounded).
    palettes: HashMap<String, ArtworkPalette>,
}

impl ArtworkCache {
    pub fn new(http: reqwest::Client, app_support_dir: PathBuf) -> Self {
        Self {
            http,
            disk: Arc::new(DiskArtworkCache::new(&app_support_dir)),
            load_slots: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_LOADS)),
            decode_slots: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_DECODES)),
            entries: HashMap::with_capacity(64),
            memory_bytes: 0,
            order: VecDeque::with_capacity(MAX_MEMORY_ENTRIES),
            in_flight: HashMap::new(),
            pending: HashMap::new(),
            next_seq: 0,
            failed: HashSet::new(),
            fresh: HashMap::new(),
            fading_views: HashSet::new(),
            fade_ticking: false,
            glows: HashMap::new(),
            noise: None,
            palettes: HashMap::new(),
        }
    }

    /// A soft radial glow texture in `color` (transparent at the edge), baked
    /// once per colour and cached. GPUI has no radial gradients, so the
    /// reference's `radial-gradient(circle, accent 0%, transparent 70%)`
    /// aura is drawn as a stretched image instead.
    pub fn radial_glow(&mut self, color: gpui::Rgba, size: u32) -> Arc<RenderImage> {
        let mut key = u64::from(size);
        for v in [color.r, color.g, color.b, color.a] {
            key = key.rotate_left(13) ^ u64::from(v.to_bits());
        }
        if let Some(hit) = self.glows.get(&key) {
            return hit.clone();
        }

        let size = size.max(2);
        let center = (size as f32 - 1.0) / 2.0;
        let mut rgba = image::RgbaImage::new(size, size);
        for y in 0..size {
            for x in 0..size {
                let dx = (x as f32 - center) / center;
                let dy = (y as f32 - center) / center;
                let d = (dx * dx + dy * dy).sqrt().clamp(0.0, 1.0);
                // Fade to zero at 70% radius, smoothstep for a soft edge.
                let t = (d / 0.7).clamp(0.0, 1.0);
                let a = 1.0 - t * t * (3.0 - 2.0 * t);
                rgba.put_pixel(
                    x,
                    y,
                    image::Rgba([
                        (color.r * 255.0) as u8,
                        (color.g * 255.0) as u8,
                        (color.b * 255.0) as u8,
                        (a * color.a * 255.0) as u8,
                    ]),
                );
            }
        }
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(rgba)]));
        self.glows.insert(key, image.clone());
        image
    }

    /// Fine 128px grain texture for the glass-stage dither layer (breaks
    /// 8-bit gradient banding). Generated once with a deterministic PRNG.
    pub fn noise_texture(&mut self) -> Arc<RenderImage> {
        if let Some(hit) = &self.noise {
            return hit.clone();
        }
        let size = 128u32;
        let mut rgba = image::RgbaImage::new(size, size);
        let mut seed: u32 = 0x1234_abcd;
        for y in 0..size {
            for x in 0..size {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let v = (seed >> 24) as u8;
                rgba.put_pixel(x, y, image::Rgba([v, v, v, 255]));
            }
        }
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(rgba)]));
        self.noise = Some(image.clone());
        image
    }

    /// Palette of an already-decoded cover, extracted once and cached.
    /// `None` while the artwork is still loading (callers retry on the
    /// cache's next notification).
    pub fn palette_for(&mut self, url: &str) -> Option<ArtworkPalette> {
        let url = url.trim();
        if url.is_empty() {
            return None;
        }
        if let Some(hit) = self.palettes.get(url) {
            return Some(*hit);
        }
        let prefix = format!("{url}@");
        let key = self
            .entries
            .keys()
            .find(|k| k.starts_with(&prefix))
            .cloned()?;
        let palette = {
            let image = self.entries.get(&key)?;
            let bytes = image.as_bytes(0)?;
            // The cache stores BGRA; the palette sampler wants RGBA.
            let mut rgba = bytes.to_vec();
            for pixel in rgba.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            palette_from_pixels(&rgba)?
        };
        if self.palettes.len() >= 128 {
            if let Some(oldest) = self.palettes.keys().next().cloned() {
                self.palettes.remove(&oldest);
            }
        }
        self.palettes.insert(url.to_string(), palette);
        Some(palette)
    }

    /// Drops every cached texture from the sprite atlas.
    pub fn clear_memory(&mut self, cx: &mut App) {
        for (_, image) in self.entries.drain() {
            cx.drop_image(image, None);
        }
        self.memory_bytes = 0;
        self.order.clear();
        self.failed.clear();
    }

    pub fn invalidate(&mut self, url: &str, cx: &mut App) {
        if let Some(image) = self.entries.remove(url) {
            self.memory_bytes -= image_bytes(&image);
            cx.drop_image(image, None);
        }
        self.order.retain(|k| k != url);
        self.failed.remove(url);
    }

    /// [`Self::get_or_load`] plus the fade-in opacity (1.0 once settled).
    pub fn get_or_load_faded(
        &mut self,
        url: &str,
        max_edge: u32,
        cx: &mut Context<Self>,
    ) -> Option<(Arc<RenderImage>, f32)> {
        self.get_or_load(url, max_edge, cx)?;
        self.peek_faded(url, max_edge)
    }

    /// The cached image and its fade-in opacity, without loading it or
    /// counting as a use.
    fn peek_faded(&self, url: &str, max_edge: u32) -> Option<(Arc<RenderImage>, f32)> {
        let key = format!("{}@{max_edge}", url.trim());
        let image = self.entries.get(&key)?.clone();
        let opacity = self.fresh.get(&key).map_or(1.0, |at| {
            (at.elapsed().as_secs_f32() / FADE_IN.as_secs_f32()).min(1.0)
        });
        Some((image, opacity))
    }

    /// Redraws at ~60fps only while some image is fading in, then stops.
    fn start_fade_ticker(&mut self, cx: &mut Context<Self>) {
        if self.fade_ticking {
            return;
        }
        self.fade_ticking = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            let keep = this
                .update(cx, |cache, cx| {
                    cache.fresh.retain(|_, at| at.elapsed() < FADE_IN);
                    // Include the final tick so the cached frame reaches full opacity.
                    // Only views still painting a fade will register again.
                    for view in cache.fading_views.drain() {
                        App::notify(cx, view);
                    }
                    cache.fade_ticking = !cache.fresh.is_empty();
                    cache.fade_ticking
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
        })
        .detach();
    }

    /// Returns the decoded image if resident in memory; otherwise kicks off
    /// an async fetch/decode once (deduplicated) and calls `cx.notify()` when
    /// ready. `max_edge` selects the decode budget (small tiles vs hero art).
    pub fn get_or_load(
        &mut self,
        url: &str,
        max_edge: u32,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return None;
        }
        let key = format!("{trimmed}@{max_edge}");
        if let Some(hit) = self.entries.get(&key).cloned() {
            self.touch_lru(&key);
            return Some(hit);
        }
        if let Some(waiting) = self.pending.get_mut(&key) {
            waiting.asked = Instant::now();
            return None;
        }
        if self.failed.contains(&key) || self.in_flight.contains_key(&key) {
            return None;
        }

        self.in_flight.insert(key.clone(), HashSet::new());
        self.next_seq += 1;
        self.pending.insert(
            key,
            PendingLoad {
                url: trimmed.to_string(),
                max_edge,
                asked: Instant::now(),
                seq: self.next_seq,
            },
        );

        let http = self.http.clone();
        let disk = Arc::clone(&self.disk);
        let load_slots = Arc::clone(&self.load_slots);
        let decode_slots = Arc::clone(&self.decode_slots);

        cx.spawn(async move |this, cx| {
            let Ok(_slot) = load_slots.acquire_owned().await else {
                return;
            };
            // The slot goes to the most wanted cover, not the one that queued
            // first: a page the user has left must not hold up the open one.
            let Ok(Some((key, load))) = this.update(cx, |cache, _| cache.take_next_load()) else {
                return;
            };
            let max_edge = load.max_edge;
            let loaded = load_image_async(http, disk, decode_slots, load.url, max_edge).await;
            let _ = this.update(cx, |cache, cx| {
                let waiting = cache.in_flight.remove(&key).unwrap_or_default();
                match loaded {
                    Some(image) => {
                        cache.failed.remove(&key);
                        if max_edge != BACKDROP_EDGE && crate::components::motion::dur(1).is_some()
                        {
                            cache.fresh.insert(key.clone(), Instant::now());
                            cache.start_fade_ticker(cx);
                        }
                        let evicted = cache.insert_lru(key, image);
                        // Evicted textures must be removed from the window's
                        // sprite atlas or RAM keeps growing while scrolling.
                        for old in evicted {
                            cx.drop_image(old, None);
                        }
                        for view in waiting {
                            App::notify(cx, view);
                        }
                    }
                    None => {
                        cache.failed.insert(key);
                    }
                }
                cx.notify();
            });
        })
        .detach();

        None
    }

    /// Covers on screen first, top to bottom; then whatever is left.
    fn take_next_load(&mut self) -> Option<(String, PendingLoad)> {
        let newest = self.pending.values().map(|load| load.asked).max()?;
        let key = self
            .pending
            .iter()
            .filter(|(_, load)| newest.duration_since(load.asked) < ON_SCREEN)
            .min_by_key(|(_, load)| load.seq)?
            .0
            .clone();
        self.pending.remove_entry(&key)
    }

    fn touch_lru(&mut self, key: &str) {
        if self.order.back().map(String::as_str) == Some(key) {
            return;
        }
        self.order.retain(|k| k != key);
        self.order.push_back(key.to_string());
    }

    fn insert_lru(&mut self, key: String, image: Arc<RenderImage>) -> Vec<Arc<RenderImage>> {
        self.order.retain(|k| k != &key);
        self.memory_bytes += image_bytes(&image);
        if let Some(previous) = self.entries.insert(key.clone(), image) {
            self.memory_bytes -= image_bytes(&previous);
        }
        self.order.push_back(key);
        let mut evicted = Vec::new();
        while self.entries.len() > MAX_MEMORY_ENTRIES || self.memory_bytes > MAX_MEMORY_BYTES {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(old) = self.entries.remove(&oldest) {
                self.memory_bytes -= image_bytes(&old);
                evicted.push(old);
            }
        }
        evicted
    }
}

fn image_bytes(image: &RenderImage) -> usize {
    (0..image.frame_count())
        .filter_map(|frame| image.as_bytes(frame))
        .map(<[u8]>::len)
        .sum()
}

#[cfg(test)]
mod decode_tests {
    use super::*;

    fn encoded_cover(width: u32, height: u32) -> Vec<u8> {
        let cover = image::RgbaImage::from_pixel(width, height, image::Rgba([17, 34, 51, 255]));
        let mut output = std::io::Cursor::new(Vec::new());
        cover
            .write_to(&mut output, image::ImageFormat::Png)
            .unwrap();
        output.into_inner()
    }

    #[gpui::test]
    fn cached_views_show_shared_artwork_without_input(cx: &mut gpui::TestAppContext) {
        struct Tile {
            cache: Entity<ArtworkCache>,
            url: String,
            rail: bool,
            renders: usize,
        }
        impl Render for Tile {
            fn render(&mut self, _: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.renders += 1;
                if self.rail {
                    if let Some((image, opacity)) =
                        artwork_image_scaled(&self.cache, Some(&self.url), 64., 1., cx)
                    {
                        return img(image).size_full().opacity(opacity).into_any_element();
                    }
                }
                artwork_tile_scaled(
                    &self.cache,
                    Some(&self.url),
                    "Album",
                    64.,
                    64.,
                    8.,
                    &AppTheme::midnight(),
                    1.,
                    cx,
                )
            }
        }
        struct Shell([Entity<Tile>; 2]);
        impl Render for Shell {
            fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
                div().flex().children(self.0.iter().map(|tile| {
                    gpui::AnyView::from(tile.clone())
                        .cached(gpui::StyleRefinement::default().size(px(64.)))
                }))
            }
        }

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _guard = runtime.enter();
        let path = std::env::temp_dir().join(format!("lw_shared_cover_{}.png", std::process::id()));
        std::fs::write(&path, encoded_cover(32, 32)).unwrap();
        // Hold the shared request until both placeholders are cached.
        let slots = Arc::new(tokio::sync::Semaphore::new(0));
        let cache = cx.new(|_| {
            let mut cache = ArtworkCache::new(reqwest::Client::new(), std::env::temp_dir());
            cache.load_slots = slots.clone();
            cache
        });
        let (shell, cx) = cx.add_window_view(|_, cx| {
            Shell([false, true].map(|rail| {
                cx.new(|_| Tile {
                    cache: cache.clone(),
                    url: path.to_string_lossy().into_owned(),
                    rail,
                    renders: 0,
                })
            }))
        });
        let draw = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                let _ = window.draw(cx);
                let renders = shell
                    .read(cx)
                    .0
                    .each_ref()
                    .map(|tile| tile.read(cx).renders);
                (window.debug_image_bounds().count(), renders)
            })
        };
        assert_eq!(draw(cx).0, 0);
        slots.add_permits(1);
        let start = Instant::now();
        while cache.read_with(cx, |cache, _| cache.entries.is_empty()) {
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "cover did not load"
            );
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(1));
        }
        std::fs::remove_file(path).unwrap();
        let (images, fading) = draw(cx);
        assert_eq!(images, 2);
        assert_eq!(draw(cx).1, fading);

        // Expire the wall-clock fade, then advance GPUI's timer to its final tick.
        cache.update(cx, |cache, _| {
            for at in cache.fresh.values_mut() {
                *at = Instant::now() - FADE_IN;
            }
        });
        cx.executor().advance_clock(Duration::from_millis(17));
        cx.run_until_parked();
        assert_eq!(draw(cx), (2, fading.map(|count| count + 1)));
        cache.read_with(cx, |cache, _| {
            assert!(!cache.fade_ticking);
            assert!(cache.fading_views.is_empty());
        });
    }

    #[gpui::test]
    fn an_evicted_cover_keeps_its_texture_while_it_is_shown(cx: &mut gpui::TestAppContext) {
        struct Cover(Option<Arc<RenderImage>>);
        impl Render for Cover {
            fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().children(self.0.clone().map(|cover| img(cover).size(px(64.))))
            }
        }
        let cover = decode_downscaled(&encoded_cover(16, 16), 64).unwrap();
        let (view, cx) = cx.add_window_view(|_, _| Cover(Some(cover.clone())));
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            assert_eq!(window.debug_image_bounds().count(), 1);
            cx.drop_image(cover, Some(window));
            assert_eq!(window.debug_pending_image_drops(), 1);
        });
        view.update(cx, |view, cx| {
            view.0 = None;
            cx.notify();
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            assert_eq!(window.debug_pending_image_drops(), 0);
        });
    }

    #[gpui::test]
    fn covers_far_below_the_screen_are_not_requested(cx: &mut gpui::TestAppContext) {
        struct Page(Entity<ArtworkCache>);
        impl Render for Page {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let theme = AppTheme::midnight();
                let mut tile =
                    |url| artwork_tile(&self.0, Some(url), "Album", 64., 8., &theme, cx);
                div()
                    .flex()
                    .flex_col()
                    .child(tile("top.png"))
                    .child(div().h(px(5_000.)).flex_shrink_0())
                    .child(tile("bottom.png"))
            }
        }
        let cache = cx.new(|_| {
            let mut cache = ArtworkCache::new(reqwest::Client::new(), std::env::temp_dir());
            cache.load_slots = Arc::new(tokio::sync::Semaphore::new(0));
            cache
        });
        let (_, cx) = cx.add_window_view(|_, _| Page(cache.clone()));
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cache.read_with(cx, |cache, _| {
            let urls: Vec<_> = cache.pending.values().map(|load| load.url.as_str()).collect();
            assert_eq!(urls, ["top.png"]);
        });
    }

    #[test]
    fn covers_on_screen_load_before_older_requests() {
        let mut cache = ArtworkCache::new(reqwest::Client::new(), std::env::temp_dir());
        let now = Instant::now();
        for (seq, (key, age_ms)) in
            [("left page", 5_000), ("top", 20), ("below", 10)].into_iter().enumerate()
        {
            let load = PendingLoad {
                url: key.into(),
                max_edge: 96,
                asked: now - Duration::from_millis(age_ms),
                seq: seq as u64,
            };
            cache.pending.insert(key.into(), load);
        }
        let order: Vec<String> =
            std::iter::from_fn(|| cache.take_next_load().map(|(key, _)| key)).collect();
        assert_eq!(order, ["top", "below", "left page"]);
    }

    #[test]
    fn retained_sizes_follow_scale_independently_of_cdn_buckets() {
        assert_eq!(retained_edge(152.0, 1.0), 160);
        assert_eq!(retained_edge(152.0, 1.5), 240);
        assert_eq!(retained_edge(152.0, 2.0), 304);
        assert_eq!(retained_edge(44.0, 1.0), 48);
        assert_eq!(retained_edge(44.0, f32::NAN), 48);
        assert_eq!(retained_edge(500.0, 2.0), 1008);
    }

    #[test]
    fn decoding_preserves_pixels_and_uses_bgra() {
        let cover = decode_downscaled(&encoded_cover(16, 8), 64).unwrap();
        assert_eq!(cover.size(0), gpui::size(16.into(), 8.into()));
        assert_eq!(&cover.as_bytes(0).unwrap()[..4], &[51, 34, 17, 255]);
    }

    #[test]
    fn decoding_bounds_retained_pixels_and_preserves_aspect() {
        let cover = decode_downscaled(&encoded_cover(800, 400), 128).unwrap();
        assert_eq!(cover.size(0), gpui::size(128.into(), 64.into()));
        assert_eq!(image_bytes(&cover), 128 * 64 * 4);
        assert!(decode_downscaled(b"invalid artwork", 128).is_none());
    }
}

async fn load_image_async(
    http: reqwest::Client,
    disk: Arc<DiskArtworkCache>,
    decode_slots: Arc<tokio::sync::Semaphore>,
    source: String,
    max_edge: u32,
) -> Option<Arc<RenderImage>> {
    let sized =
        lastwave_core::integrations::artwork::sized_url::sized_artwork_url(&source, max_edge);
    if sized != source {
        if let Some(image) = load_image_source(&http, &disk, &decode_slots, sized, max_edge).await {
            return Some(image);
        }
    }
    if let Some(image) =
        load_image_source(&http, &disk, &decode_slots, source.clone(), max_edge).await
    {
        return Some(image);
    }
    // Older videos have no hq720 frame; mqdefault always exists.
    if source.contains("ytimg.com") && source.contains("/hq720.jpg") {
        let frame = source.replace("/hq720.jpg", "/mqdefault.jpg");
        return load_image_source(&http, &disk, &decode_slots, frame, max_edge).await;
    }
    None
}

async fn load_image_source(
    http: &reqwest::Client,
    disk: &Arc<DiskArtworkCache>,
    decode_slots: &Arc<tokio::sync::Semaphore>,
    source: String,
    max_edge: u32,
) -> Option<Arc<RenderImage>> {
    let bytes: bytes::Bytes = if source.starts_with("data:") {
        decode_data_uri(&source)?.into()
    } else if source.starts_with("http://") || source.starts_with("https://") {
        let url_for_disk = source.clone();
        let disk_read = Arc::clone(disk);
        let cached_bytes = tokio::task::spawn_blocking(move || disk_read.get(&url_for_disk))
            .await
            .ok()
            .flatten();

        if let Some(bytes) = cached_bytes {
            bytes.into()
        } else {
            let resp = http.get(&source).send().await.ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let bytes = resp.bytes().await.ok()?;

            let url_for_put = source;
            let bytes_for_put = bytes.clone();
            let disk = Arc::clone(disk);
            let _ = tokio::task::spawn_blocking(move || {
                let _ = disk.put(&url_for_put, &bytes_for_put);
            })
            // Keep the load permit until the write finishes, bounding queued
            // disk jobs and their encoded buffers along with fetch/decode work.
            .await;
            bytes
        }
    } else {
        let path = resolve_local_path(&source)?;
        tokio::fs::read(&path).await.ok()?.into()
    };

    // Decoding and downscaling are CPU-heavy: keep them off the UI thread and
    // hand GPUI an already-small BGRA frame.
    let decode_slot = Arc::clone(decode_slots).acquire_owned().await.ok()?;
    tokio::task::spawn_blocking(move || {
        // Keep the permit until blocking work finishes even if its async caller
        // is cancelled: spawn_blocking work cannot be cancelled once running.
        let _decode_slot = decode_slot;
        decode_downscaled(&bytes, max_edge)
    })
    .await
    .ok()
    .flatten()
}

/// Decodes encoded image bytes and downscales to `max_edge` (longest edge),
/// returning a GPU-ready `RenderImage` in GPUI's BGRA byte order.
fn decode_downscaled(bytes: &[u8], max_edge: u32) -> Option<Arc<RenderImage>> {
    let decoded = image::load_from_memory(bytes).ok()?;
    let (w, h) = (decoded.width(), decoded.height());
    let scaled = if w > max_edge || h > max_edge {
        decoded.thumbnail(max_edge, max_edge)
    } else {
        decoded
    };
    let mut rgba = scaled.into_rgba8();
    if max_edge == BACKDROP_EDGE {
        rgba = image::imageops::blur(&rgba, 4.0);
        // Upscale 8x with a smooth filter here: a 40px texture stretched over the
        // whole window by the GPU's bilinear sampler shows faceted, blocky bands.
        let (w, h) = rgba.dimensions();
        rgba =
            image::imageops::resize(&rgba, w * 8, h * 8, image::imageops::FilterType::CatmullRom);
        // GlassStage also lays a soft radial vignette over the cover
        // (transparent to 18% black at the corners). It is low-frequency, so
        // baking it into the texture is free at paint time.
        let (w, h) = rgba.dimensions();
        let cx0 = (w as f32 - 1.0) / 2.0;
        let cy0 = (h as f32 - 1.0) / 2.0;
        let max_r = (cx0 * cx0 + cy0 * cy0).sqrt().max(1.0);
        for (x, y, px) in rgba.enumerate_pixels_mut() {
            let dx = (x as f32 - cx0) / max_r;
            let dy = (y as f32 - cy0) / max_r;
            let r = (dx * dx + dy * dy).sqrt();
            // smoothstep 0.25 -> 0.95 of the uv radius, x0.18
            let t = ((r - 0.25) / 0.70).clamp(0.0, 1.0);
            let shade = 1.0 - 0.18 * (t * t * (3.0 - 2.0 * t));
            px[0] = (f32::from(px[0]) * shade).round() as u8;
            px[1] = (f32::from(px[1]) * shade).round() as u8;
            px[2] = (f32::from(px[2]) * shade).round() as u8;
        }
    }
    // GPUI's renderer expects BGRA; swap R and B in place (same as gpui's
    // own image decoder does before wrapping the buffer in a Frame).
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let frame = image::Frame::new(rgba);
    Some(Arc::new(RenderImage::new(vec![frame])))
}

fn resolve_local_path(source: &str) -> Option<PathBuf> {
    let stripped = if let Some(rest) = source.strip_prefix("file:///") {
        // On Windows, file:///C:/foo -> C:/foo; on Unix, file:///foo -> /foo
        let decoded = percent_decode(rest);
        #[cfg(windows)]
        {
            decoded
        }
        #[cfg(not(windows))]
        {
            if decoded.starts_with('/') {
                decoded
            } else {
                format!("/{decoded}")
            }
        }
    } else if let Some(rest) = source.strip_prefix("file://") {
        percent_decode(rest)
    } else {
        source.to_string()
    };

    if stripped.is_empty() {
        return None;
    }
    Some(PathBuf::from(stripped))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn decode_data_uri(uri: &str) -> Option<Vec<u8>> {
    let rest = uri.strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    if !meta
        .split(';')
        .any(|part| part.eq_ignore_ascii_case("base64"))
    {
        return None;
    }
    decode_base64(payload)
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity((input.len() / 4) * 3);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            break;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

fn retained_edge(display_edge: f32, scale: f32) -> u32 {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let edge = display_edge.max(1.0);
    let cap = if edge >= 300.0 { 1024 } else { 512 };
    // 16px steps avoid variants for every pixel during window resizing. CDN
    // request buckets are selected separately by load_image_async.
    ((edge * scale).ceil() as u32)
        .saturating_add(15)
        .saturating_div(16)
        .saturating_mul(16)
        .clamp(16, cap)
}

/// Renders a cached artwork tile or a clean themed fallback glyph/initial tile.
pub fn artwork_tile(
    cache: &Entity<ArtworkCache>,
    url: Option<&str>,
    fallback_label: &str,
    size_px: f32,
    radius_px: f32,
    theme: &AppTheme,
    cx: &mut App,
) -> AnyElement {
    artwork_tile_sized(
        cache,
        url,
        fallback_label,
        size_px,
        size_px,
        radius_px,
        theme,
        cx,
    )
}

/// Like [`artwork_tile`], but with independent width/height so video/canvas
/// artwork can keep its aspect ratio instead of being forced square.
pub fn artwork_tile_sized(
    cache: &Entity<ArtworkCache>,
    url: Option<&str>,
    fallback_label: &str,
    width_px: f32,
    height_px: f32,
    radius_px: f32,
    theme: &AppTheme,
    cx: &mut App,
) -> AnyElement {
    // Preserve the budgets of callers that have not supplied a Window yet.
    let edge = width_px.max(height_px).max(1.0);
    let cap = if edge >= 300.0 { 512 } else { 256 };
    let max_edge =
        lastwave_core::integrations::artwork::sized_url::bucket((edge * 2.0).ceil() as u32)
            .min(cap);
    artwork_tile_decoded(
        cache,
        url,
        fallback_label,
        width_px,
        height_px,
        radius_px,
        theme,
        max_edge,
        cx,
    )
}

/// A tile whose retained pixels follow the window's physical display scale.
pub fn artwork_tile_scaled(
    cache: &Entity<ArtworkCache>,
    url: Option<&str>,
    fallback_label: &str,
    width_px: f32,
    height_px: f32,
    radius_px: f32,
    theme: &AppTheme,
    scale: f32,
    cx: &mut App,
) -> AnyElement {
    let max_edge = retained_edge(width_px.max(height_px), scale);
    artwork_tile_decoded(
        cache,
        url,
        fallback_label,
        width_px,
        height_px,
        radius_px,
        theme,
        max_edge,
        cx,
    )
}

/// Return a cached image and fade value for a tile painted into a larger
/// canvas. Dense card rails can reuse the async loader and size bucket without
/// adding a separate image element for every visible card.
pub fn artwork_image_scaled<V: 'static>(
    cache: &Entity<ArtworkCache>,
    url: Option<&str>,
    display_edge_px: f32,
    scale: f32,
    cx: &mut Context<V>,
) -> Option<(Arc<RenderImage>, f32)> {
    let max_edge = retained_edge(display_edge_px, scale);
    let url = url.map(str::trim).filter(|url| !url.is_empty())?;
    let view = cx.entity_id();
    cache.update(cx, |cache, cx| {
        let result = cache.get_or_load_faded(url, max_edge, cx);
        if matches!(result, Some((_, opacity)) if opacity < 1.0) {
            cache.fading_views.insert(view);
        }
        result
    })
}

/// Whether `bounds` is on screen or within a short scroll of it.
fn near_viewport(bounds: &Bounds<Pixels>, viewport: Size<Pixels>) -> bool {
    let margin = px(240.0);
    bounds.right() > -margin
        && bounds.bottom() > -margin
        && bounds.left() < viewport.width + margin
        && bounds.top() < viewport.height + margin
}

fn artwork_tile_decoded(
    cache: &Entity<ArtworkCache>,
    url: Option<&str>,
    fallback_label: &str,
    width_px: f32,
    height_px: f32,
    radius_px: f32,
    theme: &AppTheme,
    max_edge: u32,
    cx: &mut App,
) -> AnyElement {
    let url = url.map(str::trim).filter(|u| !u.is_empty());
    let maybe_img = url.and_then(|u| cache.read(cx).peek_faded(u, max_edge));
    let fading = maybe_img.as_ref().is_some_and(|(_, opacity)| *opacity < 1.0);
    // Only tiles on or near the screen load a cover and keep it in the cache.
    // A long page can hold more covers than the cache does; if all of them
    // asked, each load would evict one that is showing, without end.
    let request = url.map(|url| {
        let (cache, url) = (cache.clone(), url.to_string());
        move |bounds: Vec<Bounds<Pixels>>, window: &mut Window, cx: &mut App| {
            if !bounds.first().is_some_and(|b| near_viewport(b, window.viewport_size())) {
                return;
            }
            let view = window.current_view();
            cache.update(cx, |cache, cx| {
                if cache.get_or_load(&url, max_edge, cx).is_none() {
                    if let Some(waiting) = cache.in_flight.get_mut(&format!("{url}@{max_edge}")) {
                        waiting.insert(view);
                    }
                } else if fading {
                    cache.fading_views.insert(view);
                }
            });
        }
    });

    // Keep corners sane for every tile shape (square, rounded, circular).
    // `max`/`min` (unlike `clamp`) never panic on NaN or inverted bounds.
    let min_dim = width_px.min(height_px);
    let radius = radius_px.max(0.0).min((min_dim / 2.0).max(0.0));

    if let Some((image, opacity)) = maybe_img {
        // Squeeze (Fill), never crop: non-square video thumbnails keep their text.
        return div()
            .w(px(width_px))
            .h(px(height_px))
            .flex_shrink_0()
            .overflow_hidden()
            .rounded(px(radius))
            .bg(theme.surface_overlay)
            .when_some(request, |tile, request| tile.on_children_prepainted(request))
            .child(
                img(image)
                    .size_full()
                    // `overflow_hidden` clips to the box, not to its corners.
                    .rounded(px(radius))
                    .object_fit(ObjectFit::Fill)
                    .opacity(opacity),
            )
            .into_any_element();
    }

    // Fallback: duo-tone hue tile with up to two initials,
    // matching the reference Artwork fallback.
    let display_label = fallback_label.trim();
    let initials = {
        let parts: Vec<&str> = display_label.split_whitespace().collect();
        match parts.as_slice() {
            [] => String::new(),
            [one] => one.chars().take(2).collect::<String>().to_uppercase(),
            [first, second, ..] => format!(
                "{}{}",
                first.chars().next().unwrap_or(' '),
                second.chars().next().unwrap_or(' ')
            )
            .to_uppercase(),
        }
    };
    let hue = {
        let mut hash: i32 = 0;
        for ch in display_label.chars() {
            hash = hash.wrapping_mul(31).wrapping_add(ch as i32);
        }
        // GPUI hues run 0..1; anything above is clamped to red.
        (hash.unsigned_abs() % 360) as f32 / 360.0
    };
    let next_hue = (hue + 28.0 / 360.0).fract();
    let light = theme.is_light();
    let (from, to) = if light {
        (
            gpui::hsla(hue, 0.28, 0.82, 1.0),
            gpui::hsla(next_hue, 0.30, 0.72, 1.0),
        )
    } else {
        (
            gpui::hsla(hue, 0.34, 0.30, 1.0),
            gpui::hsla(next_hue, 0.38, 0.16, 1.0),
        )
    };
    let ink: gpui::Rgba = if light {
        gpui::rgba(0x0000009e)
    } else {
        gpui::rgba(0xffffffd1)
    };
    let font_size = (min_dim * 0.24).max(10.0);

    div()
        .w(px(width_px))
        .h(px(height_px))
        .flex_shrink_0()
        .when_some(request, |tile, request| tile.on_children_prepainted(request))
        .overflow_hidden()
        .rounded(px(radius))
        .bg(gpui::linear_gradient(
            135.0,
            gpui::linear_color_stop(from, 0.0),
            gpui::linear_color_stop(to, 1.0),
        ))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .child(match initials.is_empty() {
                    false => div()
                        .line_height(gpui::rems(1.0))
                        .text_size(px(font_size))
                        .font_weight(FontWeight::BOLD)
                        .text_color(ink)
                        .child(initials)
                        .into_any_element(),
                    true => {
                        icon_box_px(theme.icon(WaveIcon::Music), (min_dim * 0.3).max(14.0), ink)
                            .into_any_element()
                    }
                }),
        )
        .into_any_element()
}
