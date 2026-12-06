//! Multi-connection fetcher for progressive addon streams.
//!
//! Addon hosts cap speed per connection, so one connection buffers. The first
//! 256 KB range is fetched alone: it gives mpv its first bytes right away and
//! reports the file size and whether `Range` is honoured. The rest is first
//! streamed over one connection; only if that is under realtime or stalls is
//! the remainder fetched by 16 (rising to 32 while slow but moving) concurrent 256 KB range requests. Chunks land
//! out of order but are written to the loopback session's `.part` file only as
//! a contiguous prefix, so mpv never reads a hole. A chunk that gets 429/503 or
//! fails is fetched again, never dropped; 429/503 also halves concurrency. If
//! the host stops cooperating the fetch carries on with one connection from the
//! last written byte. `cancel` is checked by every worker and the writer.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::SeekFrom;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::header::{CONTENT_RANGE, RANGE};
use reqwest::StatusCode;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio::sync::Mutex;
use tokio::task::JoinSet;

const CHUNK_SIZE: u64 = 256 * 1024;
const MIN_CONCURRENCY: usize = 16;
const MAX_CONCURRENCY: usize = 32;
/// Below this aggregate rate the pool grows from 16 to 32 connections.
const RAMP_BYTES_PER_SEC: u64 = 1024 * 1024;
const SAMPLE_BYTES: u64 = 1024 * 1024;
/// Chunks held ahead of the write head, per connection, so one slow
/// connection does not stall the others.
const LOOKAHEAD_PER_CONNECTION: usize = 4;
const CHUNK_ATTEMPTS: u32 = 4;
/// A 256 KB range that takes longer than this means the host has stalled (it is
/// ~21 KB/s on one connection); waiting the old 30 s per try let a dead host hold
/// a track for minutes before playback fell back.
const FETCH_TIMEOUT_SECS: u64 = 12;

#[derive(Clone, Copy)]
pub struct Config {
    pub chunk_size: u64,
    pub min_concurrency: usize,
    pub max_concurrency: usize,
    pub realtime_bytes_per_sec: u64,
    pub sample_bytes: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            chunk_size: CHUNK_SIZE,
            min_concurrency: MIN_CONCURRENCY,
            max_concurrency: MAX_CONCURRENCY,
            realtime_bytes_per_sec: RAMP_BYTES_PER_SEC,
            sample_bytes: SAMPLE_BYTES,
        }
    }
}

enum ChunkResult {
    /// Body, whether the server honoured the range, total size if reported.
    Data(Vec<u8>, bool, Option<u64>),
    Backpressure,
    End,
}

type OnTotal = Arc<dyn Fn(u64) + Send + Sync>;

/// Per-track counters, logged as one summary line so a buffering report
/// shows which of throttling, errors, a slow host or a fallback was the cause.
struct Stats {
    tag: String,
    started: Instant,
    retries: u32,
    throttled: u32,
    peak_connections: usize,
    mode: &'static str,
}

impl Stats {
    fn log(&self, line: &str) {
        log(&format!("{} +{}ms {line}", self.tag, self.started.elapsed().as_millis()));
    }
}

fn log(line: &str) {
    crate::storage::trace_crumb::TraceCrumb::write(&format!("adaptive-addon {line}"));
}

async fn fetch_range(client: &reqwest::Client, url: &str, start: u64, len: u64) -> Result<ChunkResult, String> {
    let end = start.saturating_add(len).saturating_sub(1);
    let response = client
        .get(url)
        .header(RANGE, format!("bytes={start}-{end}"))
        .timeout(Duration::from_secs(FETCH_TIMEOUT_SECS))
        .send()
        .await
        .map_err(|e| format!("range request failed: {e}"))?;
    match response.status() {
        StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => return Ok(ChunkResult::Backpressure),
        StatusCode::RANGE_NOT_SATISFIABLE => return Ok(ChunkResult::End),
        status if !status.is_success() => return Err(format!("range request HTTP {status}")),
        _ => {}
    }
    let content_range = response
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let honored = response.status() == StatusCode::PARTIAL_CONTENT
        && content_range
            .as_deref()
            .is_some_and(|value| value.trim_start().to_ascii_lowercase().starts_with(&format!("bytes {start}-")));
    // On a 206 the file size is in Content-Range; on a plain 200 it is Content-Length.
    let total_hint = if honored {
        content_range
            .as_deref()
            .and_then(|value| value.rsplit('/').next())
            .and_then(|tail| tail.trim().parse::<u64>().ok())
    } else {
        response.content_length()
    };
    let bytes = response
        .bytes()
        .await
        .map_err(|e| format!("range body read failed: {e}"))?;
    Ok(ChunkResult::Data(bytes.to_vec(), honored, total_hint))
}

/// `fetch_range` with retries on network errors and 429/503.
async fn fetch_range_retry(
    client: &reqwest::Client,
    url: &str,
    start: u64,
    len: u64,
    cancel: &AtomicBool,
    stats: &mut Stats,
) -> Result<ChunkResult, String> {
    let mut last_err = String::new();
    for attempt in 1..=CHUNK_ATTEMPTS {
        if cancel.load(Ordering::Acquire) {
            return Ok(ChunkResult::End);
        }
        match fetch_range(client, url, start, len).await {
            Ok(ChunkResult::Backpressure) => {
                stats.throttled += 1;
                last_err = "HTTP 429/503".into();
            }
            Ok(other) => return Ok(other),
            Err(e) => last_err = e,
        }
        stats.retries += 1;
        stats.log(&format!("range @{start} attempt {attempt}/{CHUNK_ATTEMPTS} failed: {last_err}"));
        tokio::time::sleep(Duration::from_millis(250 * u64::from(attempt))).await;
    }
    Err(last_err)
}

async fn write_at(file: &Arc<Mutex<tokio::fs::File>>, offset: u64, bytes: &[u8]) -> Result<(), String> {
    let mut guard = file.lock().await;
    guard
        .seek(SeekFrom::Start(offset))
        .await
        .map_err(|e| format!("seek failed: {e}"))?;
    guard
        .write_all(bytes)
        .await
        .map_err(|e| format!("write failed: {e}"))?;
    Ok(())
}

/// One connection, one bounded range at a time. Used when the host does not
/// honour `Range` or will not tolerate parallel requests. Returns bytes written.
async fn fetch_sequential(
    client: &reqwest::Client,
    url: &str,
    file: &Arc<Mutex<tokio::fs::File>>,
    mut offset: u64,
    total: Option<u64>,
    cancel: &AtomicBool,
    on_total: &OnTotal,
    config: Config,
    stats: &mut Stats,
) -> Result<u64, String> {
    stats.mode = "single";
    stats.peak_connections = stats.peak_connections.max(1);
    let mut total_reported = total.is_some();
    let mut sample_start = Instant::now();
    let mut sample_from = offset;
    loop {
        if sample_start.elapsed() >= Duration::from_secs(2) {
            let rate = (offset - sample_from) * 1_000 / sample_start.elapsed().as_millis().max(1) as u64;
            stats.log(&format!("single conn {}KB/s, at {offset}/{total:?}", rate / 1024));
            sample_start = Instant::now();
            sample_from = offset;
        }
        if cancel.load(Ordering::Acquire) || total.is_some_and(|t| offset >= t) {
            return Ok(offset);
        }
        let len = total
            .map_or(config.chunk_size, |t| config.chunk_size.min(t - offset))
            .max(1);
        match fetch_range_retry(client, url, offset, len, cancel, stats).await? {
            ChunkResult::End | ChunkResult::Backpressure => return Ok(offset),
            ChunkResult::Data(bytes, honored, total_hint) => {
                if !total_reported {
                    if let Some(n) = total_hint.filter(|&n| n > 0) {
                        on_total(n);
                        total_reported = true;
                    }
                }
                if bytes.is_empty() {
                    return Ok(offset);
                }
                if !honored {
                    // The server sent the whole file; it can only be used from zero.
                    if offset != 0 {
                        return Err("server stopped honouring Range mid-file".into());
                    }
                    write_at(file, 0, &bytes).await?;
                    return Ok(bytes.len() as u64);
                }
                write_at(file, offset, &bytes).await?;
                offset += bytes.len() as u64;
                if (bytes.len() as u64) < len {
                    return Ok(offset);
                }
            }
        }
    }
}

enum ParallelExit {
    Done(u64),
    /// Continue with one connection from this offset.
    Fallback(u64),
}

/// Parallel phase over `[base, total)`. Chunks may arrive in any order but are
/// written only as a contiguous prefix, which is all the live reader needs.
/// Streams `bytes={base}-` over one connection while it keeps up with
/// `realtime_bytes_per_sec`. Returns how far it got; anything short of `total`
/// means it was too slow, stalled or failed, and the caller goes parallel from there.
#[allow(clippy::too_many_arguments)]
async fn fetch_open_ended(
    client: &reqwest::Client,
    url: &str,
    file: &Arc<Mutex<tokio::fs::File>>,
    base: u64,
    total: u64,
    cancel: &AtomicBool,
    config: Config,
    stats: &mut Stats,
) -> Result<u64, String> {
    stats.mode = "stream";
    let started = Instant::now();
    let mut offset = base;
    let response = match tokio::time::timeout(
        Duration::from_secs(FETCH_TIMEOUT_SECS),
        client.get(url).header(RANGE, format!("bytes={base}-")).send(),
    )
    .await
    {
        Ok(Ok(r)) if r.status() == StatusCode::PARTIAL_CONTENT => r,
        Ok(Ok(r)) => {
            stats.log(&format!("stream: HTTP {}, going parallel", r.status()));
            return Ok(offset);
        }
        Ok(Err(e)) => {
            stats.log(&format!("stream: request failed ({e}), going parallel"));
            return Ok(offset);
        }
        Err(_) => {
            stats.log("stream: no response, going parallel");
            return Ok(offset);
        }
    };
    let mut response = response;
    let mut checked = false;
    while offset < total {
        if cancel.load(Ordering::Acquire) {
            return Ok(offset);
        }
        let chunk = match tokio::time::timeout(Duration::from_secs(FETCH_TIMEOUT_SECS), response.chunk()).await {
            Ok(Ok(Some(bytes))) => bytes,
            Ok(Ok(None)) => break,
            Ok(Err(e)) => {
                stats.log(&format!("stream: body failed at {offset} ({e}), going parallel"));
                return Ok(offset);
            }
            Err(_) => {
                stats.log(&format!("stream: stalled at {offset}, going parallel"));
                return Ok(offset);
            }
        };
        let take = chunk.len().min((total - offset) as usize);
        write_at(file, offset, &chunk[..take]).await?;
        offset += take as u64;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        if !checked && elapsed_ms >= 3_000 {
            checked = true;
            let rate = (offset - base) * 1_000 / elapsed_ms;
            stats.log(&format!("stream: {}KB/s on one connection", rate / 1024));
            if rate < config.realtime_bytes_per_sec {
                return Ok(offset);
            }
        }
    }
    Ok(offset)
}

async fn fetch_parallel(
    client: &reqwest::Client,
    url: &str,
    file: &Arc<Mutex<tokio::fs::File>>,
    base: u64,
    total: u64,
    cancel: &Arc<AtomicBool>,
    config: Config,
    stats: &mut Stats,
) -> Result<ParallelExit, String> {
    stats.mode = "parallel";
    let chunk_count = (total - base).div_ceil(config.chunk_size);
    let chunk_start = |index: u64| base + index * config.chunk_size;
    let chunk_len = |index: u64| config.chunk_size.min(total - chunk_start(index));

    let mut jobs: JoinSet<(u64, Result<ChunkResult, String>)> = JoinSet::new();
    let mut ready: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
    let mut requeue: VecDeque<u64> = VecDeque::new();
    let mut attempts: HashMap<u64, u32> = HashMap::new();
    let mut next_index = 0u64;
    let mut write_index = 0u64;
    let mut concurrency = config.min_concurrency.max(1);
    let mut ramped = false;
    let mut last_cut: Option<Instant> = None;
    let mut sample_start = Instant::now();
    let mut sample_bytes = 0u64;

    // Drain the pool and hand the rest to the single-connection path.
    macro_rules! fallback {
        ($why:expr) => {{
            jobs.abort_all();
            stats.log(&format!("FALLBACK {}, continuing on one connection", $why));
            return Ok(ParallelExit::Fallback(chunk_start(write_index).min(total)));
        }};
    }

    loop {
        if cancel.load(Ordering::Acquire) {
            jobs.abort_all();
            return Ok(ParallelExit::Done(chunk_start(write_index).min(total)));
        }

        // Fill the pool: retries first (they are the oldest gaps), then new chunks,
        // never more than `concurrency` in flight nor too far ahead of the writer.
        let lookahead = (concurrency * LOOKAHEAD_PER_CONNECTION) as u64;
        stats.peak_connections = stats.peak_connections.max(concurrency);
        while jobs.len() < concurrency {
            let index = if let Some(i) = requeue.pop_front() {
                i
            } else if next_index < chunk_count && next_index < write_index + lookahead {
                next_index += 1;
                next_index - 1
            } else {
                break;
            };
            let client = client.clone();
            let url = url.to_string();
            let (start, len) = (chunk_start(index), chunk_len(index));
            let cancel = Arc::clone(cancel);
            jobs.spawn(async move {
                if cancel.load(Ordering::Acquire) {
                    return (index, Ok(ChunkResult::End));
                }
                (index, fetch_range(&client, &url, start, len).await)
            });
        }

        // Write the contiguous prefix that has arrived.
        while let Some(chunk) = ready.remove(&write_index) {
            write_at(file, chunk_start(write_index), &chunk).await?;
            sample_bytes += chunk.len() as u64;
            write_index += 1;
        }
        if write_index >= chunk_count {
            jobs.abort_all();
            return Ok(ParallelExit::Done(total));
        }

        let elapsed_ms = sample_start.elapsed().as_millis().max(1) as u64;
        if sample_bytes >= config.sample_bytes || elapsed_ms >= 1_000 {
            let rate = sample_bytes * 1_000 / elapsed_ms;
            sample_bytes = 0;
            sample_start = Instant::now();
            stats.log(&format!(
                "{}KB/s, {} conns ({} in flight), written {}/{total}, {} ahead, {} queued for retry",
                rate / 1024,
                concurrency,
                jobs.len(),
                chunk_start(write_index).min(total),
                ready.len(),
                requeue.len()
            ));
            // 0 B/s means the host stalled on every connection at once: more connections only add load.
            if !ramped && rate > 0 && rate < config.realtime_bytes_per_sec && concurrency < config.max_concurrency {
                concurrency = config.max_concurrency;
                ramped = true;
                stats.log(&format!("under {}KB/s, raising to {concurrency} conns", config.realtime_bytes_per_sec / 1024));
            }
            stats.peak_connections = stats.peak_connections.max(concurrency);
        }

        let Some(joined) = jobs.join_next().await else {
            tokio::time::sleep(Duration::from_millis(25)).await;
            continue;
        };
        let (index, result) = match joined {
            Ok(pair) => pair,
            Err(err) if err.is_cancelled() => continue,
            Err(err) => return Err(format!("range worker failed: {err}")),
        };
        match result {
            Ok(ChunkResult::Data(bytes, true, _)) if bytes.len() as u64 == chunk_len(index) => {
                ready.insert(index, bytes);
            }
            Ok(ChunkResult::Data(_, false, _)) => fallback!("server ignored Range on a parallel request"),
            Ok(ChunkResult::Backpressure) => {
                // One burst of 429s from a pool of requests counts as one signal.
                stats.throttled += 1;
                if last_cut.map_or(true, |t| t.elapsed() >= Duration::from_secs(1)) {
                    concurrency = (concurrency / 2).max(1);
                    last_cut = Some(Instant::now());
                    stats.log(&format!("HTTP 429/503 on chunk {index}, cutting to {concurrency} conns"));
                }
                if concurrency == 1 {
                    fallback!("server refuses parallel requests");
                }
                requeue.push_front(index);
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            Ok(ChunkResult::End) if cancel.load(Ordering::Acquire) => {}
            // Short body, early 416 or a network error: fetch that chunk again.
            other => {
                let n = attempts.entry(index).or_insert(0);
                *n += 1;
                stats.retries += 1;
                stats.log(&format!("chunk {index} attempt {n} failed: {}", match &other {
                    Err(e) => e.clone(),
                    Ok(ChunkResult::Data(b, _, _)) => format!("short body {}B of {}B", b.len(), chunk_len(index)),
                    _ => "range not satisfiable".to_string(),
                }));
                if *n >= CHUNK_ATTEMPTS {
                    fallback!(format!("chunk {index} failed {n} times ({})", match other {
                        Err(e) => e,
                        _ => "short or empty body".to_string(),
                    }));
                }
                requeue.push_front(index);
            }
        }
    }
}

/// Fetches a direct addon URL into `file` and returns the total byte count.
pub async fn fetch_adaptive(
    tag: &str,
    client: &reqwest::Client,
    url: &str,
    file: Arc<Mutex<tokio::fs::File>>,
    total: Option<u64>,
    cancel: Arc<AtomicBool>,
    on_total: OnTotal,
    config: Config,
) -> Result<u64, String> {
    let mut stats = Stats {
        tag: tag.to_string(),
        started: Instant::now(),
        retries: 0,
        throttled: 0,
        peak_connections: 1,
        mode: "probe",
    };
    let result = fetch_adaptive_inner(client, url, &file, total, &cancel, &on_total, config, &mut stats).await;
    let secs = stats.started.elapsed().as_secs_f64().max(0.001);
    match &result {
        Ok(n) => stats.log(&format!(
            "DONE {n}B in {secs:.1}s ({}KB/s), mode {}, peak {} conns, {} retries, {} throttled{}",
            (*n as f64 / secs / 1024.0) as u64,
            stats.mode,
            stats.peak_connections,
            stats.retries,
            stats.throttled,
            if cancel.load(Ordering::Acquire) { ", cancelled" } else { "" }
        )),
        Err(e) => stats.log(&format!(
            "FAILED after {secs:.1}s in mode {}: {e} ({} retries, {} throttled)",
            stats.mode, stats.retries, stats.throttled
        )),
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn fetch_adaptive_inner(
    client: &reqwest::Client,
    url: &str,
    file: &Arc<Mutex<tokio::fs::File>>,
    total: Option<u64>,
    cancel: &Arc<AtomicBool>,
    on_total: &OnTotal,
    config: Config,
    stats: &mut Stats,
) -> Result<u64, String> {
    // Probe: the first range alone, so playback can start on it immediately.
    let probe_len = total.map_or(config.chunk_size, |t| config.chunk_size.min(t)).max(1);
    let (bytes, honored, hint) = match fetch_range_retry(client, url, 0, probe_len, cancel, stats).await? {
        ChunkResult::Data(bytes, honored, hint) => (bytes, honored, hint),
        ChunkResult::End | ChunkResult::Backpressure => {
            stats.log("probe: host says empty (416)");
            return Ok(0);
        }
    };
    stats.log(&format!(
        "probe: {}B, range {}, size {}",
        bytes.len(),
        if honored { "honoured" } else { "IGNORED (whole file sent, no parallel possible)" },
        hint.map_or("unknown".to_string(), |n| n.to_string())
    ));
    let total = total.or(hint).filter(|&n| n > 0);
    if let Some(n) = total {
        on_total(n);
    }
    write_at(file, 0, &bytes).await?;
    let written = bytes.len() as u64;
    // No Range support (whole file came back) or the file fit in one range.
    if !honored || written < probe_len || total.is_some_and(|t| written >= t) {
        return Ok(written);
    }
    let Some(total) = total else {
        stats.log("size unknown (no Content-Range total), single connection");
        return fetch_sequential(client, url, file, written, None, cancel, on_total, config, stats).await;
    };
    // One plain request first: some hosts re-fetch the whole track upstream for every range,
    // so 16 ranges mean 16 full downloads and the host stalls all of them.
    let written = fetch_open_ended(client, url, file, written, total, cancel, config, stats).await?;
    if written >= total || cancel.load(Ordering::Acquire) {
        return Ok(written);
    }
    stats.log(&format!(
        "parallel: {} conns x {}KB ranges from {written}",
        config.min_concurrency,
        config.chunk_size / 1024
    ));
    match fetch_parallel(client, url, file, written, total, cancel, config, stats).await? {
        ParallelExit::Done(n) => Ok(n),
        ParallelExit::Fallback(from) => {
            fetch_sequential(client, url, file, from, Some(total), cancel, on_total, config, stats).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    /// Tiny HTTP server that serves `body` with Range support and answers
    /// every 5th request with 429, to prove a throttled chunk is not lost.
    /// Open-ended ranges (`bytes=N-`) get 503 unless `open_ended_ok`, to force parallel mode.
    async fn serve(body: Arc<Vec<u8>>, open_ended_ok: bool) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let body = Arc::clone(&body);
                let hits = Arc::clone(&hits);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                    let hit = hits.fetch_add(1, Ordering::SeqCst);
                    if hit > 0 && hit % 5 == 0 {
                        let _ = sock
                            .write_all(b"HTTP/1.1 429 Too Many Requests\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                            .await;
                        return;
                    }
                    let range = req.split("range: bytes=").nth(1).and_then(|r| r.lines().next()).unwrap();
                    let (s, e) = range.trim().split_once('-').unwrap();
                    if e.is_empty() && !open_ended_ok {
                        let _ = sock
                            .write_all(b"HTTP/1.1 503 Service Unavailable
content-length: 0
connection: close

")
                            .await;
                        return;
                    }
                    let s: usize = s.parse().unwrap();
                    let e: usize = e.parse::<usize>().unwrap_or(usize::MAX).min(body.len() - 1);
                    let head = format!(
                        "HTTP/1.1 206 Partial Content\r\ncontent-range: bytes {s}-{e}/{}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        body.len(),
                        e - s + 1
                    );
                    let _ = sock.write_all(head.as_bytes()).await;
                    let _ = sock.write_all(&body[s..=e]).await;
                });
            }
        });
        format!("http://{addr}/track")
    }

    #[tokio::test]
    async fn parallel_fetch_is_complete_and_ordered_despite_429s() {
        fetch_is_complete(false, "par").await;
    }

    #[tokio::test]
    async fn one_connection_stream_is_complete() {
        fetch_is_complete(true, "one").await;
    }

    async fn fetch_is_complete(open_ended_ok: bool, name: &str) {
        let body: Arc<Vec<u8>> = Arc::new((0..3_000_123u32).map(|i| (i % 251) as u8).collect());
        let url = serve(Arc::clone(&body), open_ended_ok).await;
        let path = std::env::temp_dir().join(format!("lw-adaptive-{name}-{}.part", std::process::id()));
        let file = Arc::new(Mutex::new(tokio::fs::File::create(&path).await.unwrap()));
        let seen_total = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&seen_total);
        let config = Config { chunk_size: 64 * 1024, min_concurrency: 8, max_concurrency: 16, ..Config::default() };
        let written = fetch_adaptive(
            "test",
            &reqwest::Client::new(),
            &url,
            Arc::clone(&file),
            None,
            Arc::new(AtomicBool::new(false)),
            Arc::new(move |n| seen.store(n as usize, Ordering::SeqCst)),
            config,
        )
        .await
        .unwrap();
        file.lock().await.flush().await.unwrap();
        assert_eq!(written, body.len() as u64);
        assert_eq!(seen_total.load(Ordering::SeqCst), body.len());
        assert_eq!(tokio::fs::read(&path).await.unwrap(), *body);
        let _ = tokio::fs::remove_file(&path).await;
    }
}
