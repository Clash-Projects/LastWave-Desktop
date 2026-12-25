//! Loopback HTTP origin server for assembled DASH and decrypted CENC addon
//! audio (`http://127.0.0.1:<port>/a/<name>.m4a?token=<secret>`).
//!
//! Mirrors `LastWave Desktop`'s `lib/features/addons/local_media_server.dart`.

use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use base64::Engine;
use futures_util::{stream, StreamExt};
use rand::RngCore;
use regex::Regex;
use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, RANGE};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::{Mutex, Notify};

use crate::storage::trace_crumb::TraceCrumb;

use super::adaptive_stream::{fetch_adaptive, Config as AdaptiveConfig};
use super::dash_assembler::{
    assembled_dir, fetch_bytes, fetch_init, fetch_init_range, fetch_range_bytes, fetch_windowed,
    layout_dir, plan_for_manifest, prune_cache, segment_url_for, DashPlan,
};
use super::hybrid_cenc::{decrypt_segment, import_content_key, patch_init_segment, HybridPlan};
use super::mp4_boxes::{
    build_segment_index, parse_fragment_decode_time, parse_fragment_init, parse_segment_index,
    SidxReference,
};

const PROBE_WINDOW: usize = 48;
const SIZE_CACHE_VERSION: u32 = 1;

static SIDX_DISABLED: AtomicBool = AtomicBool::new(false);
static CONTENT_RANGE_TOTAL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"/(\d+)\s*$").expect("content-range regex"));
static RANGE_HEADER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^bytes=(\d+)-(\d*)$").expect("range header regex"));

use std::sync::LazyLock;

fn slog(line: &str) {
    TraceCrumb::write(&format!("addon-server {line}"));
}

fn sanitize_name(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub fn assembled_path_with_ext(safe_name: &str, ext: &str) -> PathBuf {
    assembled_dir().join(format!("{safe_name}.{ext}"))
}

pub fn assembled_path_for(safe_name: &str, part: bool) -> PathBuf {
    assembled_path_with_ext(safe_name, if part { "part" } else { "m4a" })
}

pub fn size_cache_path_for(safe_name: &str) -> PathBuf {
    layout_dir().join(format!("{safe_name}.json"))
}

#[derive(Serialize, Deserialize)]
struct SizeMemo {
    v: u32,
    segments: usize,
    sizes: Vec<usize>,
}

enum SessionSource {
    Dash(String),
    Hybrid(HybridPlan),
    Direct(String),
}

struct Session {
    client: reqwest::Client,
    name: String,
    ext: &'static str,
    content_type: &'static str,
    source: Mutex<Option<SessionSource>>,
    started: AtomicBool,
    done: AtomicBool,
    failed: AtomicBool,
    first_byte_logged: AtomicBool,
    total_bytes: AtomicU64,
    total_known: AtomicBool,
    total_ready: Notify,
    completion: Notify,
    open_readers: AtomicUsize,
    /// Set on eviction / cache clear so every in-flight range worker stops.
    cancel: Arc<AtomicBool>,
    /// Upstream URL of a direct session, for ranges far past the download head.
    direct_url: OnceLock<String>,
}

impl Session {
    fn new(
        client: reqwest::Client,
        name: String,
        ext: &'static str,
        content_type: &'static str,
        source: SessionSource,
    ) -> Arc<Self> {
        Arc::new(Self {
            client,
            name,
            ext,
            content_type,
            source: Mutex::new(Some(source)),
            started: AtomicBool::new(false),
            done: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            first_byte_logged: AtomicBool::new(false),
            total_bytes: AtomicU64::new(0),
            total_known: AtomicBool::new(false),
            total_ready: Notify::new(),
            completion: Notify::new(),
            open_readers: AtomicUsize::new(0),
            cancel: Arc::new(AtomicBool::new(false)),
            direct_url: OnceLock::new(),
        })
    }

    fn new_dash(client: reqwest::Client, name: String, manifest_xml: String) -> Arc<Self> {
        Self::new(client, name, "m4a", "audio/mp4", SessionSource::Dash(manifest_xml))
    }

    fn new_hybrid(client: reqwest::Client, name: String, plan: HybridPlan) -> Arc<Self> {
        Self::new(client, name, "m4a", "audio/mp4", SessionSource::Hybrid(plan))
    }

    fn new_direct(
        client: reqwest::Client,
        name: String,
        url: String,
        ext: &'static str,
        content_type: &'static str,
    ) -> Arc<Self> {
        Self::new(client, name, ext, content_type, SessionSource::Direct(url))
    }

    fn new_cached(
        name: String,
        ext: &'static str,
        content_type: &'static str,
        total_bytes: u64,
    ) -> Arc<Self> {
        Arc::new(Self {
            client: reqwest::Client::new(),
            name,
            ext,
            content_type,
            source: Mutex::new(None),
            started: AtomicBool::new(true),
            done: AtomicBool::new(true),
            failed: AtomicBool::new(false),
            first_byte_logged: AtomicBool::new(true),
            total_bytes: AtomicU64::new(total_bytes),
            total_known: AtomicBool::new(true),
            total_ready: Notify::new(),
            completion: Notify::new(),
            open_readers: AtomicUsize::new(0),
            cancel: Arc::new(AtomicBool::new(false)),
            direct_url: OnceLock::new(),
        })
    }

    fn final_path(&self) -> PathBuf {
        assembled_path_with_ext(&self.name, self.ext)
    }

    fn part_path(&self) -> PathBuf {
        assembled_path_with_ext(&self.name, "part")
    }

    fn file_gone(&self) -> bool {
        if !self.done.load(Ordering::Acquire) {
            return false;
        }
        !self.final_path().exists() && !self.part_path().exists()
    }

    fn kickoff(self: &Arc<Self>, active_partials: Arc<Mutex<HashSet<String>>>) {
        if self.started.swap(true, Ordering::AcqRel) {
            return;
        }
        let this = Arc::clone(self);
        tokio::spawn(async move {
            {
                let mut guard = active_partials.lock().await;
                guard.insert(this.name.clone());
            }
            slog(&format!("assemble start {}", this.name));
            let part = this.part_path();
            if part.exists() && !this.final_path().exists() {
                let _ = tokio::fs::remove_file(&part).await;
            }
            this.run(active_partials).await;
        });
    }

    async fn run(self: &Arc<Self>, active_partials: Arc<Mutex<HashSet<String>>>) {
        let res = self.run_inner().await;
        if let Err(err) = res {
            self.failed.store(true, Ordering::Release);
            slog(&format!("assemble FAILED {}: {err}", self.name));
        }
        {
            let mut guard = active_partials.lock().await;
            guard.remove(&self.name);
        }
        if !self.total_known.load(Ordering::Acquire) {
            self.total_ready.notify_waiters();
        }
        self.completion.notify_waiters();
    }

    async fn run_inner(self: &Arc<Self>) -> Result<(), String> {
        let final_path = self.final_path();
        if let Ok(meta) = tokio::fs::metadata(&final_path).await {
            if meta.len() > 1024 {
                self.total_bytes.store(meta.len(), Ordering::Release);
                self.total_known.store(true, Ordering::Release);
                self.done.store(true, Ordering::Release);
                return Ok(());
            }
        }

        let src = self.source.lock().await.take();
        match src {
            Some(SessionSource::Hybrid(plan)) => self.run_hybrid(plan, active_snapshot_dummy()).await,
            Some(SessionSource::Dash(xml)) => self.run_dash(xml).await,
            Some(SessionSource::Direct(url)) => self.run_direct(url).await,
            None => Err("missing session source".to_string()),
        }?;

        let snapshot = HashSet::from([self.name.clone()]);
        tokio::spawn(async move {
            prune_cache(snapshot).await;
        });
        Ok(())
    }

    async fn publish_part(&self) -> Result<(), String> {
        let final_path = self.final_path();
        let part_path = self.part_path();
        let mut last_error = None;
        for _ in 0..80 {
            let readers = self.open_readers.load(Ordering::Acquire);
            if readers == 0 {
                let mut operation_error = None;
                match tokio::fs::remove_file(&final_path).await {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => operation_error = Some(format!("remove old file: {error}")),
                }
                if operation_error.is_none() {
                    match tokio::fs::rename(&part_path, &final_path).await {
                        Ok(()) => return Ok(()),
                        Err(error) => operation_error = Some(format!("rename part file: {error}")),
                    }
                }
                last_error = operation_error;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Err(format!(
            "publish_part timed out (open_readers={}, last_error={})",
            self.open_readers.load(Ordering::Acquire),
            last_error.as_deref().unwrap_or("readers still active")
        ))
    }

    async fn run_direct(self: &Arc<Self>, url: String) -> Result<(), String> {
        let _ = self.direct_url.set(url.clone());
        let part_path = self.part_path();
        if let Some(parent) = part_path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| e.to_string())?;
        }

        let file = tokio::fs::File::create(&part_path)
            .await
            .map_err(|e| e.to_string())?;
        // Adaptive path: single range first, then 16..32 parallel 256 KB ranges
        // when the stream is slower than real-time playback. Publish the total
        // as soon as the first response reports it so mpv gets a Content-Range
        // while the rest is still downloading.
        let this = Arc::clone(self);
        let on_total: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(move |len: u64| {
            this.total_bytes.store(len, Ordering::Release);
            this.total_known.store(true, Ordering::Release);
            this.total_ready.notify_waiters();
        });
        let file = Arc::new(Mutex::new(file));
        let written = fetch_adaptive(
            &self.name,
            &self.client,
            &url,
            Arc::clone(&file),
            None,
            Arc::clone(&self.cancel),
            on_total,
            AdaptiveConfig::default(),
        )
        .await?;
        file.lock()
            .await
            .flush()
            .await
            .map_err(|error| format!("direct flush failed: {error}"))?;
        // Windows cannot rename a file while our writer handle is still alive.
        drop(file);
        if self.cancel.load(Ordering::Acquire) {
            return Err("direct session cancelled".to_string());
        }
        if written == 0 {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err("direct stream returned 0 bytes".to_string());
        }
        self.total_bytes.store(written, Ordering::Release);
        self.total_known.store(true, Ordering::Release);
        self.total_ready.notify_waiters();
        self.publish_part().await?;
        self.done.store(true, Ordering::Release);
        self.completion.notify_waiters();
        slog(&format!("direct complete {} {}b", self.name, written));
        Ok(())
    }

    async fn run_dash(self: &Arc<Self>, manifest_xml: String) -> Result<(), String> {
        let plan =
            plan_for_manifest(&manifest_xml).ok_or_else(|| "unsupported manifest".to_string())?;
        slog(&format!(
            "plan {} segments={}",
            self.name, plan.segment_count
        ));
        let part_path = self.part_path();
        if let Some(parent) = part_path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| e.to_string())?;
        }

        let seg0_url = segment_url_for(&plan.media_template, plan.start_number);
        let (sizes, init_opt, first_seg_opt) = tokio::join!(
            self.resolve_sizes(&plan),
            fetch_init(&self.client, &plan.init_url),
            fetch_bytes(&self.client, &seg0_url, 20, 2),
        );

        let init = init_opt.ok_or_else(|| "init fetch failed".to_string())?;
        slog(&format!("init {} {}b", self.name, init.len()));
        let first_seg = first_seg_opt.ok_or_else(|| "segment fetch failed".to_string())?;

        let mut file = tokio::fs::File::create(&part_path)
            .await
            .map_err(|e| e.to_string())?;
        file.write_all(&init).await.map_err(|e| e.to_string())?;

        let index = self.front_index(&plan, &init, &first_seg, sizes.as_deref());
        if let Some(ref idx_bytes) = index {
            file.write_all(idx_bytes).await.map_err(|e| e.to_string())?;
        }
        if let Some(ref sz) = sizes {
            let seg_sum: usize = sz.iter().sum();
            let total = init.len() + index.as_ref().map(|v| v.len()).unwrap_or(0) + seg_sum;
            self.total_bytes.store(total as u64, Ordering::Release);
            self.total_known.store(true, Ordering::Release);
            self.total_ready.notify_waiters();
            slog(&format!(
                "size {} total={} index={}b",
                self.name,
                total,
                index.as_ref().map(|v| v.len()).unwrap_or(0)
            ));
        }

        self.assert_segment_size(0, &first_seg, sizes.as_deref())?;
        file.write_all(&first_seg)
            .await
            .map_err(|e| e.to_string())?;
        file.flush().await.map_err(|e| e.to_string())?;

        let file = Arc::new(Mutex::new(file));
        let sizes_arc = sizes.map(Arc::new);
        let client = self.client.clone();
        let template = plan.media_template.clone();
        let start_num = plan.start_number;
        let this = Arc::clone(self);
        let write_target = Arc::clone(&file);

        let ok = fetch_windowed(
            plan.segment_count,
            1,
            Some(Duration::from_secs(120)),
            move |idx| {
                let c = client.clone();
                let url = segment_url_for(&template, start_num + idx as u64);
                async move { fetch_bytes(&c, &url, 20, 2).await }
            },
            move |idx, chunk| {
                let file = Arc::clone(&write_target);
                let sizes_arc = sizes_arc.clone();
                let this = Arc::clone(&this);
                async move {
                    if this
                        .assert_segment_size(idx, &chunk, sizes_arc.as_deref().map(|v| v.as_slice()))
                        .is_err()
                    {
                        return Err(());
                    }
                    let mut f = file.lock().await;
                    if f.write_all(&chunk).await.is_err() {
                        return Err(());
                    }
                    if f.flush().await.is_err() {
                        return Err(());
                    }
                    Ok(())
                }
            },
        )
        .await;

        if !ok {
            return Err("segment fetch failed".to_string());
        }

        drop(file);
        let published = match self.publish_part().await {
            Ok(()) => true,
            Err(error) => {
                slog(&format!("assemble publish partial {}: {error}", self.name));
                false
            }
        };
        self.done.store(true, Ordering::Release);
        let done_msg = if published {
            format!("assemble done {}", self.name)
        } else {
            format!("assemble done {} publish=partial", self.name)
        };
        slog(&done_msg);
        Ok(())
    }

    async fn run_hybrid(self: &Arc<Self>, plan: HybridPlan, _unused: ()) -> Result<(), String> {
        slog(&format!(
            "hybrid start {} segments={} enc={}",
            self.name,
            plan.ranges.len(),
            plan.encrypted
        ));
        if plan.encrypted && plan.key.is_empty() {
            return Err("encrypted hybrid plan missing decryption key".to_string());
        }
        let part_path = self.part_path();
        if let Some(parent) = part_path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| e.to_string())?;
        }

        let key_bytes = if !plan.key.is_empty() {
            Some(import_content_key(&plan.key).map_err(|e| e.0)?)
        } else {
            None
        };
        let mut constant_iv = if !plan.constant_iv.is_empty() {
            base64::engine::general_purpose::STANDARD
                .decode(plan.constant_iv.trim())
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        // The CDN's own `sidx` normally sits between the init and the first fragment.
        let gap_start = plan.init_range.end + 1;
        let gap_end = plan.ranges[0].start;
        let fetch_gap = async {
            if gap_end > gap_start && gap_end - gap_start <= 256 * 1024 {
                fetch_range_bytes(&self.client, &plan.cdn_url, gap_start, gap_end - 1, 20, 2).await
            } else {
                None
            }
        };
        let (raw_init_opt, raw_seg0_opt, gap_opt) = tokio::join!(
            fetch_init_range(
                &self.client,
                &plan.cdn_url,
                plan.init_range.start,
                plan.init_range.end
            ),
            fetch_range_bytes(
                &self.client,
                &plan.cdn_url,
                plan.ranges[0].start,
                plan.ranges[0].end,
                20,
                2
            ),
            fetch_gap,
        );

        let mut init = raw_init_opt.ok_or_else(|| "hybrid init fetch failed".to_string())?;
        let mut seg0 = raw_seg0_opt.ok_or_else(|| "hybrid seg0 fetch failed".to_string())?;

        let mut iv_size = plan.iv_size;
        if plan.encrypted {
            if let Ok(tenc) = patch_init_segment(&mut init) {
                iv_size = tenc.iv_size;
                if !tenc.constant_iv.is_empty() {
                    constant_iv = tenc.constant_iv;
                }
            }
        }
        slog(&format!("hybrid init {} {}b", self.name, init.len()));

        if plan.encrypted {
            if let Some(ref key) = key_bytes {
                decrypt_segment(
                    &mut seg0,
                    key,
                    iv_size,
                    &constant_iv,
                    plan.ranges[0].start as usize,
                );
            }
        }

        let seg_sum: u64 = plan.ranges.iter().map(|r| r.end - r.start + 1).sum();
        // Without a front index, ffmpeg's mov demuxer walks every fragment on open,
        // so audio can't start until the whole track has downloaded.
        let index = self.hybrid_front_index(&plan, gap_opt.as_deref());
        let total =
            init.len() as u64 + index.as_ref().map_or(0, |v| v.len() as u64) + seg_sum;

        let mut file = tokio::fs::File::create(&part_path)
            .await
            .map_err(|e| e.to_string())?;
        file.write_all(&init).await.map_err(|e| e.to_string())?;
        if let Some(ref idx) = index {
            file.write_all(idx).await.map_err(|e| e.to_string())?;
        }
        self.total_bytes.store(total, Ordering::Release);
        self.total_known.store(true, Ordering::Release);
        self.total_ready.notify_waiters();
        slog(&format!("hybrid size {} total={}", self.name, total));

        file.write_all(&seg0).await.map_err(|e| e.to_string())?;
        file.flush().await.map_err(|e| e.to_string())?;

        let file = Arc::new(Mutex::new(file));
        let client = self.client.clone();
        let cdn_url = plan.cdn_url.clone();
        let ranges = Arc::new(plan.ranges.clone());
        let encrypted = plan.encrypted;
        let const_iv_arc = Arc::new(constant_iv);
        let write_target = Arc::clone(&file);

        let ok = fetch_windowed(
            ranges.len(),
            1,
            Some(Duration::from_secs(120)),
            move |idx| {
                let c = client.clone();
                let url = cdn_url.clone();
                let r = ranges[idx];
                let const_iv = Arc::clone(&const_iv_arc);
                async move {
                    let mut bytes = fetch_range_bytes(&c, &url, r.start, r.end, 20, 2).await?;
                    if encrypted {
                        if let Some(ref key) = key_bytes {
                            decrypt_segment(&mut bytes, key, iv_size, &const_iv, r.start as usize);
                        }
                    }
                    Some(bytes)
                }
            },
            move |_idx, chunk| {
                let file = Arc::clone(&write_target);
                async move {
                    let mut f = file.lock().await;
                    if f.write_all(&chunk).await.is_err() {
                        return Err(());
                    }
                    if f.flush().await.is_err() {
                        return Err(());
                    }
                    Ok(())
                }
            },
        )
        .await;

        if !ok {
            return Err("hybrid segments fetch failed".to_string());
        }

        drop(file);
        let published = match self.publish_part().await {
            Ok(()) => true,
            Err(error) => {
                slog(&format!("assemble publish partial {}: {error}", self.name));
                false
            }
        };
        self.done.store(true, Ordering::Release);
        let done_msg = if published {
            format!("assemble done {}", self.name)
        } else {
            format!("assemble done {} publish=partial", self.name)
        };
        slog(&done_msg);
        Ok(())
    }

    async fn resolve_sizes(&self, plan: &DashPlan) -> Option<Vec<usize>> {
        if SIDX_DISABLED.load(Ordering::Acquire) {
            return None;
        }
        if let Some(cached) = self.read_size_cache(plan).await {
            slog(&format!(
                "size-memo hit {} segments={}",
                self.name,
                cached.len()
            ));
            return Some(cached);
        }
        let sizes = self.probe_sizes(plan).await?;
        self.write_size_cache(plan, &sizes).await;
        Some(sizes)
    }

    async fn probe_sizes(&self, plan: &DashPlan) -> Option<Vec<usize>> {
        let mut sizes = vec![0usize; plan.segment_count];
        for base in (0..plan.segment_count).step_by(PROBE_WINDOW) {
            if self.failed.load(Ordering::Acquire) {
                return None;
            }
            let end = (base + PROBE_WINDOW).min(plan.segment_count);
            let mut futs = Vec::with_capacity(end - base);
            for i in base..end {
                let url = segment_url_for(&plan.media_template, plan.start_number + i as u64);
                let client = self.client.clone();
                futs.push(tokio::spawn(async move {
                    (i, probe_length(&client, &url).await)
                }));
            }
            for f in futs {
                let Ok((idx, len_opt)) = f.await else {
                    return None;
                };
                let len = len_opt?;
                if len == 0 {
                    return None;
                }
                sizes[idx] = len;
            }
        }
        Some(sizes)
    }

    fn front_index(
        &self,
        plan: &DashPlan,
        init: &[u8],
        first_segment: &[u8],
        sizes: Option<&[usize]>,
    ) -> Option<Vec<u8>> {
        if SIDX_DISABLED.load(Ordering::Acquire) {
            return None;
        }
        let sizes = sizes?;
        if sizes.len() != plan.segment_count {
            return None;
        }
        let info = parse_fragment_init(init)?;
        let durations = media_durations(plan, info.timescale)?;
        let first_tick = parse_fragment_decode_time(first_segment).unwrap_or(0);
        let refs: Vec<SidxReference> = sizes
            .iter()
            .zip(durations.iter())
            .map(|(&s, &d)| SidxReference {
                size: s as u64,
                duration: d,
            })
            .collect();
        let index = build_segment_index(info.track_id, info.timescale, first_tick, &refs)?;
        slog(&format!(
            "index {} track={} ts={} entries={} bytes={}",
            self.name,
            info.track_id,
            info.timescale,
            sizes.len(),
            index.len()
        ));
        Some(index)
    }

    /// Re-emit the CDN's `sidx` (found in the init→first-fragment gap) as a flat index
    /// placed directly before the first fragment. Only when it describes exactly our ranges.
    fn hybrid_front_index(&self, plan: &HybridPlan, gap: Option<&[u8]>) -> Option<Vec<u8>> {
        if SIDX_DISABLED.load(Ordering::Acquire) {
            return None;
        }
        let parsed = match gap.and_then(parse_segment_index) {
            Some(p) => p,
            None => {
                slog(&format!("hybrid index {} none (no sidx in gap)", self.name));
                return None;
            }
        };
        let sizes_match = parsed.references.len() == plan.ranges.len()
            && parsed
                .references
                .iter()
                .zip(plan.ranges.iter())
                .all(|(r, range)| r.size == range.end - range.start + 1);
        if !sizes_match {
            slog(&format!(
                "hybrid index {} skipped: sidx refs={} ranges={} mismatch",
                self.name,
                parsed.references.len(),
                plan.ranges.len()
            ));
            return None;
        }
        let index = build_segment_index(
            parsed.reference_id,
            parsed.timescale,
            parsed.earliest_presentation_time,
            &parsed.references,
        )?;
        slog(&format!(
            "hybrid index {} entries={} bytes={}",
            self.name,
            parsed.references.len(),
            index.len()
        ));
        Some(index)
    }

    fn assert_segment_size(
        &self,
        index: usize,
        bytes: &[u8],
        expected: Option<&[usize]>,
    ) -> Result<(), String> {
        let Some(exp) = expected else {
            return Ok(());
        };
        if index >= exp.len() || bytes.len() == exp[index] {
            return Ok(());
        }
        SIDX_DISABLED.store(true, Ordering::Release);
        let path = size_cache_path_for(&self.name);
        tokio::spawn(async move {
            let _ = tokio::fs::remove_file(path).await;
        });
        slog(&format!(
            "size-mismatch {} index={} expected={} got={}",
            self.name,
            index,
            exp[index],
            bytes.len()
        ));
        Err("segment size mismatch".to_string())
    }

    async fn read_size_cache(&self, plan: &DashPlan) -> Option<Vec<usize>> {
        let raw = tokio::fs::read_to_string(size_cache_path_for(&self.name))
            .await
            .ok()?;
        let memo: SizeMemo = serde_json::from_str(&raw).ok()?;
        if memo.v != SIZE_CACHE_VERSION
            || memo.segments != plan.segment_count
            || memo.sizes.len() != plan.segment_count
            || memo.sizes.iter().any(|&n| n == 0)
        {
            return None;
        }
        Some(memo.sizes)
    }

    async fn write_size_cache(&self, plan: &DashPlan, sizes: &[usize]) {
        let path = size_cache_path_for(&self.name);
        if let Some(parent) = path.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        let memo = SizeMemo {
            v: SIZE_CACHE_VERSION,
            segments: plan.segment_count,
            sizes: sizes.to_vec(),
        };
        if let Ok(json) = serde_json::to_string(&memo) {
            let _ = tokio::fs::write(path, json).await;
        }
    }

    fn complete_file_sync(&self) -> Option<PathBuf> {
        let f = self.final_path();
        if f.exists() {
            return Some(f);
        }
        let p = self.part_path();
        if p.exists() {
            return Some(p);
        }
        None
    }

    async fn await_complete_file(&self) -> Option<PathBuf> {
        if self.failed.load(Ordering::Acquire) {
            return None;
        }
        if self.done.load(Ordering::Acquire) {
            return self.complete_file_sync();
        }
        let _ = tokio::time::timeout(Duration::from_secs(180), self.completion.notified()).await;
        if !self.done.load(Ordering::Acquire) || self.failed.load(Ordering::Acquire) {
            return None;
        }
        self.complete_file_sync()
    }

    async fn await_total(&self) -> Option<u64> {
        if self.total_known.load(Ordering::Acquire) {
            let v = self.total_bytes.load(Ordering::Acquire);
            return if v > 0 { Some(v) } else { None };
        }
        if self.done.load(Ordering::Acquire) || self.failed.load(Ordering::Acquire) {
            return None;
        }
        let _ = tokio::time::timeout(Duration::from_secs(15), self.total_ready.notified()).await;
        if self.total_known.load(Ordering::Acquire) {
            let v = self.total_bytes.load(Ordering::Acquire);
            if v > 0 {
                return Some(v);
            }
        }
        None
    }

    async fn await_range_available(&self, offset: u64, need: u64) -> Option<PathBuf> {
        let started = Instant::now();
        let deadline = started + Duration::from_secs(180);
        let mut logged = false;
        loop {
            if !logged && started.elapsed() >= Duration::from_secs(1) {
                logged = true;
                slog(&format!("STALL {} range {offset}+{need} not downloaded yet", self.name));
            }
            if self.failed.load(Ordering::Acquire) {
                return None;
            }
            if self.done.load(Ordering::Acquire) {
                return self.complete_file_sync();
            }
            let part = self.part_path();
            if let Ok(meta) = tokio::fs::metadata(&part).await {
                if meta.len() >= offset.saturating_add(need) {
                    return Some(part);
                }
            }
            if Instant::now() >= deadline {
                slog(&format!("STALL {} range {offset}+{need} gave up after 180s", self.name));
                return None;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn resolve_readable_path(&self) -> Option<PathBuf> {
        let part = self.part_path();
        let fin = self.final_path();
        if self.done.load(Ordering::Acquire) {
            if fin.exists() {
                Some(fin)
            } else if part.exists() {
                Some(part)
            } else {
                None
            }
        } else if part.exists() {
            Some(part)
        } else if fin.exists() {
            Some(fin)
        } else {
            None
        }
    }
}

fn active_snapshot_dummy() {}

fn media_durations(plan: &DashPlan, media_timescale: u32) -> Option<Vec<u64>> {
    if plan.durations.len() != plan.segment_count || plan.timescale == 0 {
        return None;
    }
    let ts = media_timescale as u64;
    if plan.timescale == ts {
        return Some(plan.durations.clone());
    }
    Some(
        plan.durations
            .iter()
            .map(|&d| ((d as f64 * ts as f64) / plan.timescale as f64).round() as u64)
            .collect(),
    )
}

async fn probe_length(client: &reqwest::Client, url: &str) -> Option<usize> {
    if let Ok(resp) = client
        .head(url)
        .timeout(Duration::from_secs(5))
        .send()
        .await
    {
        if let Some(val) = resp
            .headers()
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
        {
            if let Ok(n) = val.trim().parse::<usize>() {
                if n > 0 {
                    return Some(n);
                }
            }
        }
    }
    if let Ok(resp) = client
        .get(url)
        .header(RANGE, "bytes=0-0")
        .timeout(Duration::from_secs(5))
        .send()
        .await
    {
        if let Some(cr) = resp
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
        {
            if let Some(caps) = CONTENT_RANGE_TOTAL_RE.captures(cr) {
                if let Some(total) = caps.get(1).and_then(|m| m.as_str().parse::<usize>().ok()) {
                    if total > 0 {
                        return Some(total);
                    }
                }
            }
        }
        let status = resp.status();
        if status == reqwest::StatusCode::OK {
            if let Ok(bytes) = resp.bytes().await {
                if !bytes.is_empty() {
                    return Some(bytes.len());
                }
            }
        }
    }
    None
}

async fn read_file_slice(path: &PathBuf, start: u64, len: usize) -> std::io::Result<Vec<u8>> {
    let mut file = tokio::fs::File::open(path).await?;
    file.seek(std::io::SeekFrom::Start(start)).await?;
    let mut buf = vec![0u8; len];
    let mut read_total = 0;
    while read_total < len {
        let n = file.read(&mut buf[read_total..]).await?;
        if n == 0 {
            break;
        }
        read_total += n;
    }
    buf.truncate(read_total);
    Ok(buf)
}

fn stream_file_range(path: PathBuf, start: u64, length: u64) -> Body {
    let state = (path, start, length, false);
    let s = stream::unfold(state, |(path, mut offset, mut remaining, opened_once)| async move {
        if remaining == 0 {
            return None;
        }
        let _ = opened_once;
        let to_read = remaining.min(65_536) as usize;
        let Ok(chunk) = read_file_slice(&path, offset, to_read).await else {
            return None;
        };
        if chunk.is_empty() {
            return None;
        }
        offset += chunk.len() as u64;
        remaining -= chunk.len() as u64;
        Some((
            Ok::<_, Infallible>(axum::body::Bytes::from(chunk)),
            (path, offset, remaining, true),
        ))
    });
    Body::from_stream(s)
}

fn stream_live_session(session: Arc<Session>, start_offset: u64, live_total: Option<u64>) -> Body {
    let s = stream::unfold(
        (session, start_offset, live_total),
        |(session, mut offset, live_total)| async move {
            // When mpv is left waiting for bytes, that is the buffering the user sees.
            let mut stall: Option<Instant> = None;
            let mut stall_logged = false;
            loop {
                let waited = stall.get_or_insert_with(Instant::now).elapsed();
                if !stall_logged && waited >= Duration::from_secs(1) {
                    stall_logged = true;
                    let have = tokio::fs::metadata(session.part_path()).await.map_or(0, |m| m.len());
                    slog(&format!(
                        "STALL {} mpv waiting at {offset}, downloaded {have}/{}",
                        session.name,
                        session.total_bytes.load(Ordering::Acquire)
                    ));
                }
                if let Some(tot) = live_total {
                    if offset >= tot {
                        return None;
                    }
                }
                if let Some(path) = session.resolve_readable_path() {
                    session.open_readers.fetch_add(1, Ordering::AcqRel);
                    let meta_res = tokio::fs::metadata(&path).await;
                    let chunk_res = if let Ok(meta) = meta_res {
                        let mut file_len = meta.len();
                        if let Some(tot) = live_total {
                            file_len = file_len.min(tot);
                        }
                        if offset < file_len {
                            let want = (file_len - offset).min(65_536) as usize;
                            read_file_slice(&path, offset, want).await
                        } else {
                            Ok(Vec::new())
                        }
                    } else {
                        Err(std::io::Error::new(
                            std::io::ErrorKind::NotFound,
                            "transient open",
                        ))
                    };
                    session.open_readers.fetch_sub(1, Ordering::AcqRel);

                    match chunk_res {
                        Ok(chunk) if !chunk.is_empty() => {
                            if stall_logged {
                                slog(&format!(
                                    "STALL {} resumed at {offset} after {}ms",
                                    session.name,
                                    waited.as_millis()
                                ));
                            }
                            offset += chunk.len() as u64;
                            if !session.first_byte_logged.swap(true, Ordering::AcqRel) {
                                slog(&format!("first-byte {}", session.name));
                            }
                            return Some((
                                Ok::<_, Infallible>(axum::body::Bytes::from(chunk)),
                                (session, offset, live_total),
                            ));
                        }
                        Err(_) if !session.failed.load(Ordering::Acquire) => {
                            tokio::time::sleep(Duration::from_millis(50)).await;
                            continue;
                        }
                        _ => {}
                    }
                }
                if session.failed.load(Ordering::Acquire) {
                    return None;
                }
                if session.done.load(Ordering::Acquire) {
                    if let Some(f) = session.complete_file_sync() {
                        if let Ok(meta) = tokio::fs::metadata(&f).await {
                            if offset < meta.len() {
                                continue;
                            }
                        }
                    }
                    return None;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        },
    );
    Body::from_stream(s)
}

#[derive(Clone)]
struct VideoProxyEntry {
    client: reqwest::Client,
    url: String,
    mime_type: String,
    request_headers: HashMap<String, String>,
    content_length: Arc<Mutex<Option<u64>>>,
}

#[derive(Clone)]
struct ServerState {
    auth_token: String,
    sessions: Arc<Mutex<HashMap<String, Arc<Session>>>>,
    video_streams: Arc<Mutex<HashMap<u64, VideoProxyEntry>>>,
}

#[derive(Deserialize)]
struct TokenQuery {
    token: Option<String>,
}

async fn serve_audio(
    State(state): State<ServerState>,
    AxumPath(filename): AxumPath<String>,
    Query(query): Query<TokenQuery>,
    headers: HeaderMap,
) -> Response {
    if query.token.as_deref() != Some(state.auth_token.as_str()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(name) = filename
        .strip_suffix(".m4a")
        .or_else(|| filename.strip_suffix(".flac"))
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let session = {
        let guard = state.sessions.lock().await;
        guard.get(name).cloned()
    };
    let Some(session) = session else {
        return StatusCode::NOT_FOUND.into_response();
    };

    if let Some(range_raw) = headers.get(RANGE).and_then(|v| v.to_str().ok()) {
        let Some(caps) = RANGE_HEADER_RE.captures(range_raw.trim()) else {
            return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
        };
        let Ok(start) = caps[1].parse::<u64>() else {
            return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
        };
        let end_opt = if caps[2].is_empty() {
            None
        } else {
            caps[2].parse::<u64>().ok()
        };

        if session.done.load(Ordering::Acquire) {
            return serve_range_from_complete_file(&session, start, end_opt).await;
        }
        if session.failed.load(Ordering::Acquire) {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        if let Some(resp) = proxy_far_range(&session, start, end_opt).await {
            return resp;
        }
        if let Some(end) = end_opt {
            return serve_range_progressive(&session, start, end).await;
        }
        return serve_live(session, start, true).await;
    }

    if session.done.load(Ordering::Acquire) {
        let fin = session.final_path();
        if let Ok(meta) = tokio::fs::metadata(&fin).await {
            let len = meta.len();
            return Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, session.content_type)
                .header(header::CONTENT_LENGTH, len.to_string())
                .body(stream_file_range(fin, 0, len))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
        }
    }
    serve_live(session, 0, false).await
}

const VIDEO_FIRST_CHUNK: u64 = 1 << 20;
const VIDEO_CHUNK: u64 = 4 << 20;

fn parse_query_clen(url: &str) -> Option<u64> {
    let query = url.split_once('?')?.1;
    query.split('&').find_map(|kv| {
        let val = kv.strip_prefix("clen=")?;
        val.parse::<u64>().ok().filter(|&n| n > 0)
    })
}

async fn probe_video_length(entry: &VideoProxyEntry) -> Option<u64> {
    if let Some(len) = *entry.content_length.lock().await {
        return Some(len);
    }
    if let Some(clen) = parse_query_clen(&entry.url) {
        *entry.content_length.lock().await = Some(clen);
        return Some(clen);
    }
    let mut req = entry.client.get(&entry.url).header(RANGE, "bytes=0-0");
    for (k, v) in &entry.request_headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let resp = req.send().await.ok()?;
    if !resp.status().is_success() && resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        return None;
    }
    let total = resp
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|cr| CONTENT_RANGE_TOTAL_RE.captures(cr))
        .and_then(|caps| caps[1].parse::<u64>().ok())
        .or_else(|| {
            resp.headers()
                .get(CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|cl| cl.trim().parse::<u64>().ok())
                .filter(|&n| n > 1)
        });
    if let Some(len) = total {
        *entry.content_length.lock().await = Some(len);
    }
    total
}

fn stream_chunked_video(entry: VideoProxyEntry, start: u64, end: u64) -> Body {
    use std::pin::Pin;
    struct State {
        entry: VideoProxyEntry,
        pos: u64,
        end: u64,
        first: bool,
        stalls: u8,
        active: Option<Pin<Box<dyn futures_util::Stream<Item = Result<axum::body::Bytes, reqwest::Error>> + Send>>>,
        chunk_end: u64,
    }
    let init = State {
        entry,
        pos: start,
        end,
        first: true,
        stalls: 0,
        active: None,
        chunk_end: 0,
    };
    let s = stream::unfold(init, |mut st| async move {
        loop {
            if st.pos > st.end {
                return None;
            }
            if let Some(ref mut inner) = st.active {
                match inner.next().await {
                    Some(Ok(bytes)) if !bytes.is_empty() => {
                        st.pos = st.pos.saturating_add(bytes.len() as u64);
                        return Some((Ok::<_, Infallible>(bytes), st));
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(_)) | None => {
                        st.active = None;
                        if st.pos <= st.chunk_end {
                            st.stalls = st.stalls.saturating_add(1);
                            if st.stalls > 5 {
                                return None;
                            }
                        }
                    }
                }
            }
            let size = if st.first {
                st.first = false;
                VIDEO_FIRST_CHUNK
            } else {
                VIDEO_CHUNK
            };
            st.chunk_end = st.pos.saturating_add(size - 1).min(st.end);
            let mut fetched = None;
            for attempt in 0..3u64 {
                if attempt > 0 {
                    tokio::time::sleep(Duration::from_millis(200 * attempt)).await;
                }
                let mut req = st
                    .entry
                    .client
                    .get(&st.entry.url)
                    .header(RANGE, format!("bytes={}-{}", st.pos, st.chunk_end));
                for (k, v) in &st.entry.request_headers {
                    req = req.header(k.as_str(), v.as_str());
                }
                match req.send().await {
                    Ok(resp)
                        if resp.status().is_success()
                            || resp.status() == reqwest::StatusCode::PARTIAL_CONTENT =>
                    {
                        fetched = Some(Box::pin(resp.bytes_stream())
                            as Pin<Box<dyn futures_util::Stream<Item = Result<axum::body::Bytes, reqwest::Error>> + Send>>);
                        break;
                    }
                    Ok(resp) => {
                        slog(&format!(
                            "video upstream status={} range={}-{}",
                            resp.status(),
                            st.pos,
                            st.chunk_end
                        ));
                    }
                    Err(err) => {
                        slog(&format!(
                            "video upstream err={err} range={}-{}",
                            st.pos,
                            st.chunk_end
                        ));
                    }
                }
            }
            let Some(stream_box) = fetched else {
                return None;
            };
            st.active = Some(stream_box);
        }
    });
    Body::from_stream(s)
}

async fn serve_video_options() -> Response {
    Response::builder()
        .status(StatusCode::NO_CONTENT)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, HEAD, OPTIONS")
        .header(header::ACCESS_CONTROL_ALLOW_HEADERS, "Range")
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "Content-Length, Content-Range, Accept-Ranges",
        )
        .body(Body::empty())
        .unwrap_or_else(|_| StatusCode::NO_CONTENT.into_response())
}

async fn serve_video(
    method: Method,
    State(state): State<ServerState>,
    AxumPath(filename): AxumPath<String>,
    Query(query): Query<TokenQuery>,
    headers: HeaderMap,
) -> Response {
    if query.token.as_deref() != Some(state.auth_token.as_str()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let id_str = filename
        .strip_suffix(".mp4")
        .or_else(|| filename.strip_suffix(".webm"))
        .unwrap_or(&filename);
    let Ok(id) = id_str.parse::<u64>() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let entry = {
        let guard = state.video_streams.lock().await;
        guard.get(&id).cloned()
    };
    let Some(entry) = entry else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let Some(total) = probe_video_length(&entry).await else {
        slog(&format!("video probe_length failed for id={id}"));
        return StatusCode::BAD_GATEWAY.into_response();
    };
    if total == 0 {
        return StatusCode::BAD_GATEWAY.into_response();
    }

    let range_req = headers
        .get(RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| {
            let caps = RANGE_HEADER_RE.captures(raw.trim())?;
            let start = caps[1].parse::<u64>().ok()?;
            let end = if caps[2].is_empty() {
                None
            } else {
                caps[2].parse::<u64>().ok()
            };
            Some((start, end))
        });

    let (start, end, is_partial) = match range_req {
        Some((s, e)) => (s, e.unwrap_or(total - 1).min(total - 1), true),
        None => (0, total - 1, false),
    };

    if start >= total || end < start {
        return Response::builder()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, format!("bytes */{total}"))
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::RANGE_NOT_SATISFIABLE.into_response());
    }

    let body_len = end - start + 1;
    let mut builder = Response::builder()
        .status(if is_partial {
            StatusCode::PARTIAL_CONTENT
        } else {
            StatusCode::OK
        })
        .header(header::CONTENT_TYPE, entry.mime_type.as_str())
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "Content-Length, Content-Range, Accept-Ranges",
        )
        .header(header::CONTENT_LENGTH, body_len.to_string());
    if is_partial {
        builder = builder.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{total}"));
    }

    if method == Method::HEAD {
        return builder
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    builder
        .body(stream_chunked_video(entry, start, end))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn serve_range_from_complete_file(
    session: &Session,
    start: u64,
    end: Option<u64>,
) -> Response {
    let Some(file) = session.await_complete_file().await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let Ok(meta) = tokio::fs::metadata(&file).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let length = meta.len();
    if start >= length {
        return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    }
    let last = end.unwrap_or(length - 1).min(length - 1);
    if last < start {
        return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    }
    let chunk_len = last - start + 1;
    Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header(header::CONTENT_TYPE, session.content_type)
        .header(header::CONTENT_RANGE, format!("bytes {start}-{last}/{length}"))
        .header(header::CONTENT_LENGTH, chunk_len.to_string())
        .body(stream_file_range(file, start, chunk_len))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// How far past the downloaded prefix a range may start and still be served
/// from the local file (the parallel fetcher covers that much in well under a second).
const FAR_RANGE_BYTES: u64 = 2 * 1024 * 1024;

/// A seek ahead, or a demuxer reading the file's tail (MP3 ID3v1), would
/// otherwise wait for the whole download. Fetch that range from the host instead.
async fn proxy_far_range(session: &Session, start: u64, end: Option<u64>) -> Option<Response> {
    let url = session.direct_url.get()?;
    let have = tokio::fs::metadata(session.part_path()).await.map_or(0, |m| m.len());
    if start <= have.saturating_add(FAR_RANGE_BYTES) {
        return None;
    }
    let range = end.map_or_else(|| format!("bytes={start}-"), |e| format!("bytes={start}-{e}"));
    let upstream = match session.client.get(url).header(RANGE, &range).send().await {
        Ok(r) => r,
        Err(e) => {
            slog(&format!("far-range {} {range} upstream failed: {e}", session.name));
            return None;
        }
    };
    slog(&format!(
        "far-range {} {range} (downloaded {have}) -> host HTTP {}",
        session.name,
        upstream.status()
    ));
    if upstream.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        return None;
    }
    let mut builder = Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header(header::CONTENT_TYPE, session.content_type)
        .header(header::ACCEPT_RANGES, "bytes");
    for name in [CONTENT_RANGE, CONTENT_LENGTH] {
        if let Some(value) = upstream.headers().get(&name) {
            builder = builder.header(name.as_str(), value.as_bytes());
        }
    }
    builder.body(Body::from_stream(upstream.bytes_stream())).ok()
}

async fn serve_range_progressive(session: &Session, start: u64, end: u64) -> Response {
    if end < start {
        return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    }
    if session.done.load(Ordering::Acquire) {
        return serve_range_from_complete_file(session, start, Some(end)).await;
    }
    let Some(total) = session.await_total().await else {
        return serve_range_from_complete_file(session, start, Some(end)).await;
    };
    if start >= total {
        return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    }
    let last = end.min(total - 1);
    let need = last - start + 1;
    let Some(file) = session.await_range_available(start, need).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if session.done.load(Ordering::Acquire) {
        return serve_range_from_complete_file(session, start, Some(end)).await;
    }
    Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header(header::CONTENT_TYPE, session.content_type)
        .header(header::CONTENT_RANGE, format!("bytes {start}-{last}/{total}"))
        .header(header::CONTENT_LENGTH, need.to_string())
        .body(stream_file_range(file, start, need))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn serve_live(session: Arc<Session>, start_offset: u64, partial: bool) -> Response {
    if partial {
        if session.done.load(Ordering::Acquire) {
            return serve_range_from_complete_file(&session, start_offset, None).await;
        }
        let Some(total) = session.await_total().await else {
            return serve_range_from_complete_file(&session, start_offset, None).await;
        };
        if start_offset >= total {
            return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
        }
        return Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_TYPE, session.content_type)
            .header(
                header::CONTENT_RANGE,
                format!("bytes {start_offset}-{}/{total}", total - 1),
            )
            .body(stream_live_session(session, start_offset, Some(total)))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, session.content_type)
        .body(stream_live_session(session, start_offset, None))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// Process-wide loopback server for addon DASH / hybrid CENC streams and
/// chunked YouTube music-video proxying.
pub struct LocalMediaServer {
    port: Mutex<Option<u16>>,
    auth_token: OnceLock<String>,
    sessions: Arc<Mutex<HashMap<String, Arc<Session>>>>,
    active_partials: Arc<Mutex<HashSet<String>>>,
    video_streams: Arc<Mutex<HashMap<u64, VideoProxyEntry>>>,
    video_next: AtomicU64,
}

impl Default for LocalMediaServer {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalMediaServer {
    pub fn new() -> Self {
        Self {
            port: Mutex::new(None),
            auth_token: OnceLock::new(),
            sessions: Arc::new(Mutex::new(HashMap::new())),
            active_partials: Arc::new(Mutex::new(HashSet::new())),
            video_streams: Arc::new(Mutex::new(HashMap::new())),
            video_next: AtomicU64::new(1),
        }
    }

    pub fn global() -> &'static Arc<Self> {
        static INSTANCE: OnceLock<Arc<LocalMediaServer>> = OnceLock::new();
        INSTANCE.get_or_init(|| Arc::new(LocalMediaServer::new()))
    }

    fn token(&self) -> &str {
        self.auth_token.get_or_init(|| {
            let mut buf = [0u8; 16];
            rand::thread_rng().fill_bytes(&mut buf);
            hex::encode(buf)
        })
    }

    pub async fn ensure_started(&self) -> Result<u16, String> {
        let mut guard = self.port.lock().await;
        if let Some(p) = *guard {
            return Ok(p);
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let token = self.token().to_string();
        let state = ServerState {
            auth_token: token,
            sessions: Arc::clone(&self.sessions),
            video_streams: Arc::clone(&self.video_streams),
        };
        let app = Router::new()
            .route("/a/{filename}", get(serve_audio))
            .route("/v/{filename}", get(serve_video).options(serve_video_options))
            .with_state(state);
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        *guard = Some(port);
        Ok(port)
    }

    pub async fn url_for(
        &self,
        client: reqwest::Client,
        manifest_xml: &str,
        cache_name: &str,
    ) -> Option<String> {
        let port = self.ensure_started().await.ok()?;
        let safe = sanitize_name(cache_name);
        let session = {
            let mut guard = self.sessions.lock().await;
            if guard.len() > 256 {
                Self::evict_old_locked(&mut guard);
            }
            if let Some(existing) = guard.get(&safe) {
                if existing.failed.load(Ordering::Acquire) {
                    guard.remove(&safe);
                    slog(&format!("evict failed session {safe} (retry will be fresh)"));
                } else if existing.file_gone() {
                    guard.remove(&safe);
                    slog(&format!("evict stale session {safe} (assembled file pruned)"));
                }
            }
            let entry = guard
                .entry(safe.clone())
                .or_insert_with(|| Session::new_dash(client, safe.clone(), manifest_xml.to_string()));
            Arc::clone(entry)
        };
        session.kickoff(Arc::clone(&self.active_partials));
        Some(format!(
            "http://127.0.0.1:{port}/a/{safe}.m4a?token={}",
            self.token()
        ))
    }

    pub async fn url_for_hybrid(
        &self,
        client: reqwest::Client,
        hybrid_plan: HybridPlan,
        cache_name: &str,
    ) -> Option<String> {
        let port = self.ensure_started().await.ok()?;
        let safe = sanitize_name(cache_name);
        let session = {
            let mut guard = self.sessions.lock().await;
            if guard.len() > 256 {
                Self::evict_old_locked(&mut guard);
            }
            if let Some(existing) = guard.get(&safe) {
                if existing.failed.load(Ordering::Acquire) {
                    guard.remove(&safe);
                    slog(&format!("evict failed hybrid session {safe} (retry will be fresh)"));
                } else if existing.file_gone() {
                    guard.remove(&safe);
                    slog(&format!("evict stale hybrid session {safe}"));
                }
            }
            let entry = guard
                .entry(safe.clone())
                .or_insert_with(|| Session::new_hybrid(client, safe.clone(), hybrid_plan));
            Arc::clone(entry)
        };
        session.kickoff(Arc::clone(&self.active_partials));
        Some(format!(
            "http://127.0.0.1:{port}/a/{safe}.m4a?token={}",
            self.token()
        ))
    }

    pub async fn url_for_direct(
        &self,
        client: reqwest::Client,
        url: &str,
        cache_name: &str,
        ext: &'static str,
        content_type: &'static str,
    ) -> Option<String> {
        let port = self.ensure_started().await.ok()?;
        let safe = sanitize_name(cache_name);
        let session = {
            let mut guard = self.sessions.lock().await;
            if guard.len() > 256 {
                Self::evict_old_locked(&mut guard);
            }
            if let Some(existing) = guard.get(&safe) {
                if existing.failed.load(Ordering::Acquire) {
                    guard.remove(&safe);
                    slog(&format!("evict failed direct session {safe} (retry will be fresh)"));
                } else if existing.file_gone() {
                    guard.remove(&safe);
                    slog(&format!("evict stale direct session {safe}"));
                }
            }
            let entry = guard.entry(safe.clone()).or_insert_with(|| {
                Session::new_direct(client, safe.clone(), url.to_string(), ext, content_type)
            });
            Arc::clone(entry)
        };
        session.kickoff(Arc::clone(&self.active_partials));
        Some(format!(
            "http://127.0.0.1:{port}/a/{safe}.{ext}?token={}",
            self.token()
        ))
    }

    /// Serve an already-cached `.m4a` or `.flac` file on disk without any remote request.
    pub async fn url_for_cached_file(&self, cache_name: &str, ext: &str) -> Option<String> {
        let (ext_static, content_type) = match ext {
            "flac" => ("flac", "audio/flac"),
            "m4a" => ("m4a", "audio/mp4"),
            _ => return None,
        };
        let safe = sanitize_name(cache_name);
        let final_path = assembled_path_with_ext(&safe, ext_static);
        let meta = tokio::fs::metadata(&final_path).await.ok()?;
        if !meta.is_file() || meta.len() <= 1024 {
            return None;
        }
        let port = self.ensure_started().await.ok()?;
        let mut guard = self.sessions.lock().await;
        if guard.len() > 256 {
            Self::evict_old_locked(&mut guard);
        }
        if let Some(existing) = guard.get(&safe) {
            if existing.failed.load(Ordering::Acquire) {
                guard.remove(&safe);
            }
        }
        guard
            .entry(safe.clone())
            .or_insert_with(|| Session::new_cached(safe.clone(), ext_static, content_type, meta.len()));
        Some(format!(
            "http://127.0.0.1:{port}/a/{safe}.{ext_static}?token={}",
            self.token()
        ))
    }

    pub async fn evict(&self, cache_name: &str) {
        let safe = sanitize_name(cache_name);
        if let Some(session) = self.sessions.lock().await.remove(&safe) {
            session.cancel.store(true, Ordering::Release);
        }
        let _ = tokio::fs::remove_file(assembled_path_with_ext(&safe, "m4a")).await;
        let _ = tokio::fs::remove_file(assembled_path_with_ext(&safe, "flac")).await;
        let _ = tokio::fs::remove_file(assembled_path_with_ext(&safe, "part")).await;
        slog(&format!("evicted session and disk cache for {safe}"));
    }

    fn video_http_client(fallback: reqwest::Client) -> reqwest::Client {
        static VIDEO_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
        VIDEO_CLIENT
            .get_or_init(|| {
                reqwest::Client::builder()
                    .connect_timeout(Duration::from_secs(10))
                    .read_timeout(Duration::from_secs(15))
                    .redirect(reqwest::redirect::Policy::limited(10))
                    .build()
                    .unwrap_or(fallback)
            })
            .clone()
    }

    pub async fn url_for_video(
        &self,
        client: reqwest::Client,
        url: &str,
        mime_type: &str,
        request_headers: HashMap<String, String>,
    ) -> Option<String> {
        let port = self.ensure_started().await.ok()?;
        let id = self.video_next.fetch_add(1, Ordering::AcqRel);
        let ext = if mime_type.contains("webm") {
            "webm"
        } else {
            "mp4"
        };
        let entry = VideoProxyEntry {
            client: Self::video_http_client(client),
            url: url.to_string(),
            mime_type: mime_type.to_string(),
            request_headers,
            content_length: Arc::new(Mutex::new(parse_query_clen(url))),
        };
        {
            let mut guard = self.video_streams.lock().await;
            if guard.len() > 128 {
                let min_keep = id.saturating_sub(96);
                guard.retain(|k, _| *k >= min_keep);
            }
            guard.insert(id, entry);
        }
        Some(format!(
            "http://127.0.0.1:{port}/v/{id}.{ext}?token={}",
            self.token()
        ))
    }

    pub async fn clear_all(&self) {
        let sessions: Vec<Arc<Session>> = {
            let mut guard = self.sessions.lock().await;
            guard.drain().map(|(_, session)| session).collect()
        };
        for session in sessions {
            session.cancel.store(true, Ordering::Release);
        }
        for dir in [assembled_dir(), layout_dir()] {
            let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
                continue;
            };
            while let Ok(Some(entry)) = entries.next_entry().await {
                let path = entry.path();
                if path.is_file() {
                    let _ = tokio::fs::remove_file(&path).await;
                }
            }
        }
        slog("cleared all lossless audio disk cache");
    }

    fn evict_old_locked(guard: &mut HashMap<String, Arc<Session>>) {
        let keys: Vec<String> = guard.keys().cloned().collect();
        for k in keys {
            if guard.len() <= 192 {
                break;
            }
            let stale = guard
                .get(&k)
                .map(|s| s.done.load(Ordering::Acquire) || s.failed.load(Ordering::Acquire))
                .unwrap_or(false);
            if stale {
                if let Some(removed) = guard.remove(&k) {
                    removed.cancel.store(true, Ordering::Release);
                }
            }
        }
    }
}
