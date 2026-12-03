//! Hybrid CENC (ISO-BMFF AES-128-CTR) init patching and segment decryption.
//!
//! Mirrors `LastWave Desktop`'s `lib/features/addons/hybrid_cenc.dart`.

use aes::cipher::{KeyIvInit, StreamCipher};
use serde::Deserialize;

type Aes128Ctr = ctr::Ctr128BE<aes::Aes128>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecryptError(pub String);

impl std::fmt::Display for DecryptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DecryptError: {}", self.0)
    }
}

impl std::error::Error for DecryptError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct ByteRange {
    pub start: u64,
    pub end: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HybridPlan {
    pub cdn_url: String,
    pub init_range: ByteRange,
    pub ranges: Vec<ByteRange>,
    pub key: String,
    pub iv_size: u8,
    pub constant_iv: String,
    pub encrypted: bool,
}

impl HybridPlan {
    pub fn from_json(val: Option<&serde_json::Value>) -> Option<Self> {
        let obj = val?.as_object()?;
        let cdn_url = obj
            .get("cdnUrl")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if cdn_url.is_empty() {
            return None;
        }
        let init_obj = obj.get("initRange")?.as_object()?;
        let init_start = init_obj.get("start").and_then(|v| v.as_u64()).unwrap_or(0);
        let init_end = init_obj.get("end").and_then(|v| v.as_u64()).unwrap_or(0);

        let raw_ranges = obj.get("ranges")?.as_array()?;
        let mut ranges = Vec::with_capacity(raw_ranges.len());
        for r in raw_ranges {
            let Some(ro) = r.as_object() else {
                continue;
            };
            let s = ro.get("start").and_then(|v| v.as_u64()).unwrap_or(0);
            let e = ro.get("end").and_then(|v| v.as_u64()).unwrap_or(0);
            ranges.push(ByteRange { start: s, end: e });
        }
        if ranges.is_empty() {
            return None;
        }
        let iv_size = obj
            .get("ivSize")
            .and_then(|v| v.as_u64())
            .map(|n| n.min(16) as u8)
            .unwrap_or(16);
        Some(Self {
            cdn_url,
            init_range: ByteRange {
                start: init_start,
                end: init_end,
            },
            ranges,
            key: obj
                .get("key")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            iv_size,
            constant_iv: obj
                .get("constantIv")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            encrypted: obj
                .get("encrypted")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        })
    }
}

#[derive(Debug, Clone)]
pub struct TencInfo {
    pub iv_size: u8,
    pub constant_iv: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Subsample {
    pub clear: usize,
    pub enc: usize,
}

#[derive(Debug, Clone)]
pub struct SencEntry {
    pub iv: Vec<u8>,
    pub subsamples: Vec<Subsample>,
}

#[derive(Debug, Clone)]
pub struct CencBox {
    pub type_code: String,
    pub start: usize,
    pub content_start: usize,
    pub end: usize,
}

const AUDIO_SAMPLE_ENTRY_HEADER: usize = 36;
const PROTECTION_BOXES: [&str; 3] = ["senc", "saiz", "saio"];
const SENC_SUBSAMPLES_FLAG: u32 = 0x000002;

fn u16_be(buf: &[u8], off: usize) -> Option<u16> {
    let s = buf.get(off..off + 2)?;
    Some(u16::from_be_bytes([s[0], s[1]]))
}

fn u32_be(buf: &[u8], off: usize) -> Option<u32> {
    let s = buf.get(off..off + 4)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn u64_be(buf: &[u8], off: usize) -> Option<u64> {
    let s = buf.get(off..off + 8)?;
    Some(u64::from_be_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}

fn write_ascii(buf: &mut [u8], off: usize, s: &str) {
    let bytes = s.as_bytes();
    if off + bytes.len() <= buf.len() {
        buf[off..off + bytes.len()].copy_from_slice(bytes);
    }
}

fn ascii(buf: &[u8], off: usize, len: usize) -> String {
    buf.get(off..off + len)
        .map(|s| s.iter().map(|&b| b as char).collect())
        .unwrap_or_default()
}

pub fn iter_boxes(buf: &[u8], start: usize, end: usize) -> Vec<CencBox> {
    let limit = end.min(buf.len());
    let mut off = start;
    let mut out = Vec::new();
    while off + 8 <= limit {
        let Some(raw_size) = u32_be(buf, off) else {
            break;
        };
        let type_code = ascii(buf, off + 4, 4);
        let (size, header) = if raw_size == 1 {
            if off + 16 > limit {
                break;
            }
            let Some(large) = u64_be(buf, off + 8) else {
                break;
            };
            let Ok(sz) = usize::try_from(large) else {
                break;
            };
            (sz, 16)
        } else if raw_size == 0 {
            (limit - off, 8)
        } else {
            (raw_size as usize, 8)
        };
        if size < header || off.saturating_add(size) > limit {
            break;
        }
        out.push(CencBox {
            type_code,
            start: off,
            content_start: off + header,
            end: off + size,
        });
        off += size;
    }
    out
}

pub fn find_box(buf: &[u8], start: usize, end: usize, type_code: &str) -> Option<CencBox> {
    iter_boxes(buf, start, end)
        .into_iter()
        .find(|b| b.type_code == type_code)
}

pub fn find_path(buf: &[u8], start: usize, end: usize, path: &[&str]) -> Option<CencBox> {
    let mut cur_start = start;
    let mut cur_end = end;
    let mut found = None;
    for t in path {
        let b = find_box(buf, cur_start, cur_end, t)?;
        cur_start = b.content_start;
        cur_end = b.end;
        found = Some(b);
    }
    found
}

pub fn parse_tenc(buf: &[u8], content_start: usize, box_end: usize) -> Result<TencInfo, DecryptError> {
    if content_start + 8 + 16 > box_end || box_end > buf.len() {
        return Err(DecryptError("tenc box truncated".to_string()));
    }
    let is_protected = buf[content_start + 6];
    let iv_size = buf[content_start + 7];
    let mut constant_iv = Vec::new();
    if iv_size == 0 && is_protected != 0 {
        let off = content_start + 8 + 16;
        if off < box_end {
            let civ_size = buf[off] as usize;
            if off + 1 + civ_size <= box_end {
                constant_iv = buf[off + 1..off + 1 + civ_size].to_vec();
            }
        }
    }
    Ok(TencInfo {
        iv_size,
        constant_iv,
    })
}

pub fn patch_init_segment(buf: &mut [u8]) -> Result<TencInfo, DecryptError> {
    let len = buf.len();
    let moov = find_box(buf, 0, len, "moov")
        .ok_or_else(|| DecryptError("no moov box found".to_string()))?;
    let stsd = find_path(
        buf,
        moov.content_start,
        moov.end,
        &["trak", "mdia", "minf", "stbl", "stsd"],
    )
    .ok_or_else(|| DecryptError("no moov/trak/mdia/minf/stbl/stsd box".to_string()))?;

    let mut iv_size = None;
    let mut constant_iv = Vec::new();

    if stsd.content_start + 8 <= stsd.end {
        let entries = iter_boxes(buf, stsd.content_start + 8, stsd.end);
        for entry in entries {
            let child_start = entry.start + AUDIO_SAMPLE_ENTRY_HEADER;
            if child_start >= entry.end {
                continue;
            }
            let Some(sinf) = find_box(buf, child_start, entry.end, "sinf") else {
                continue;
            };
            if let Some(frma) = find_box(buf, sinf.content_start, sinf.end, "frma") {
                if frma.content_start + 4 <= frma.end {
                    let orig = ascii(buf, frma.content_start, 4);
                    write_ascii(buf, entry.start + 4, &orig);
                }
            }
            if let Some(schm) = find_box(buf, sinf.content_start, sinf.end, "schm") {
                if schm.content_start + 8 <= schm.end {
                    let scheme = ascii(buf, schm.content_start + 4, 4);
                    if scheme != "cenc" {
                        return Err(DecryptError(format!(
                            "unsupported protection scheme {scheme}; only cenc is supported"
                        )));
                    }
                }
            }
            if let Some(tenc) = find_path(buf, sinf.content_start, sinf.end, &["schi", "tenc"]) {
                let info = parse_tenc(buf, tenc.content_start, tenc.end)?;
                iv_size = Some(info.iv_size);
                constant_iv = info.constant_iv;
            }
            write_ascii(buf, sinf.start + 4, "free");
        }
    }

    let iv_size = iv_size
        .ok_or_else(|| DecryptError("no protected sample entry / tenc found in moov".to_string()))?;
    Ok(TencInfo {
        iv_size,
        constant_iv,
    })
}

pub fn parse_senc(buf: &[u8], content_start: usize, box_end: usize, iv_size: u8) -> Vec<SencEntry> {
    if content_start + 8 > box_end || box_end > buf.len() {
        return Vec::new();
    }
    let flags = ((buf[content_start + 1] as u32) << 16)
        | ((buf[content_start + 2] as u32) << 8)
        | (buf[content_start + 3] as u32);
    let Some(sample_count) = u32_be(buf, content_start + 4) else {
        return Vec::new();
    };
    let mut off = content_start + 8;
    let iv_len = iv_size as usize;
    let mut entries = Vec::with_capacity((sample_count as usize).min(16_384));

    for _ in 0..sample_count {
        if off + iv_len > box_end {
            break;
        }
        let iv = if iv_len > 0 {
            buf[off..off + iv_len].to_vec()
        } else {
            Vec::new()
        };
        off += iv_len;

        let mut subsamples = Vec::new();
        if (flags & SENC_SUBSAMPLES_FLAG) != 0 {
            let Some(sub_count) = u16_be(buf, off) else {
                break;
            };
            off += 2;
            for _ in 0..sub_count {
                if off + 6 > box_end {
                    break;
                }
                let clear = u16_be(buf, off).unwrap_or(0) as usize;
                let enc = u32_be(buf, off + 2).unwrap_or(0) as usize;
                subsamples.push(Subsample { clear, enc });
                off += 6;
            }
        }
        entries.push(SencEntry { iv, subsamples });
    }
    entries
}

pub fn normalize_iv(iv: &[u8], constant_iv: &[u8]) -> [u8; 16] {
    let src = if iv.is_empty() { constant_iv } else { iv };
    let mut out = [0u8; 16];
    let n = src.len().min(16);
    out[..n].copy_from_slice(&src[..n]);
    out
}

pub fn import_content_key(hex_key: &str) -> Result<[u8; 16], DecryptError> {
    let trimmed = hex_key.trim();
    let no_prefix = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    let clean: String = no_prefix
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect();
    if clean.len() != 32 {
        return Err(DecryptError(format!(
            "content key must be 16 bytes of hex, got {} bytes",
            clean.len() / 2
        )));
    }
    let decoded = hex::decode(&clean)
        .map_err(|e| DecryptError(format!("invalid content key hex: {e}")))?;
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&decoded);
    Ok(bytes)
}

pub fn decrypt_sample(
    buf: &mut [u8],
    position: usize,
    size: usize,
    iv16: &[u8; 16],
    subsamples: &[Subsample],
    key_bytes: &[u8; 16],
) {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    if subsamples.is_empty() {
        ranges.push((position, size));
    } else {
        let mut off = position;
        for sub in subsamples {
            off = off.saturating_add(sub.clear);
            if sub.enc > 0 {
                ranges.push((off, sub.enc));
            }
            off = off.saturating_add(sub.enc);
        }
    }

    let total: usize = ranges.iter().map(|&(_, len)| len).sum();
    if total == 0 {
        return;
    }

    let mut packed = Vec::with_capacity(total);
    for &(off, len) in &ranges {
        if off + len > buf.len() {
            return;
        }
        packed.extend_from_slice(&buf[off..off + len]);
    }

    let Ok(mut cipher) = Aes128Ctr::new_from_slices(key_bytes, iv16) else {
        return;
    };
    cipher.apply_keystream(&mut packed);

    let mut read = 0usize;
    for &(off, len) in &ranges {
        buf[off..off + len].copy_from_slice(&packed[read..read + len]);
        read += len;
    }
}

fn process_traf(
    buf: &mut [u8],
    traf: &CencBox,
    moof_start_in_file: usize,
    segment_start: usize,
    iv_size: u8,
    constant_iv: &[u8],
    key_bytes: &[u8; 16],
) {
    let Some(tfhd) = find_box(buf, traf.content_start, traf.end, "tfhd") else {
        return;
    };
    if tfhd.content_start + 8 > tfhd.end {
        return;
    }
    let tfhd_flags = u32_be(buf, tfhd.content_start).unwrap_or(0) & 0x00FF_FFFF;
    let mut off = tfhd.content_start + 8;
    let mut base_data_offset: Option<usize> = None;
    let mut default_size: usize = 0;

    if (tfhd_flags & 0x000001) != 0 {
        if let Some(v) = u64_be(buf, off) {
            base_data_offset = usize::try_from(v).ok();
        }
        off += 8;
    }
    if (tfhd_flags & 0x000002) != 0 {
        off += 4;
    }
    if (tfhd_flags & 0x000008) != 0 {
        off += 4;
    }
    if (tfhd_flags & 0x000010) != 0 {
        default_size = u32_be(buf, off).unwrap_or(0) as usize;
    }

    let Some(senc) = find_box(buf, traf.content_start, traf.end, "senc") else {
        return;
    };
    let senc_entries = parse_senc(buf, senc.content_start, senc.end, iv_size);
    if senc_entries.is_empty() {
        return;
    }

    let base = base_data_offset.unwrap_or(moof_start_in_file) as isize;
    let mut sample_index = 0usize;

    let child_boxes = iter_boxes(buf, traf.content_start, traf.end);
    for box_item in &child_boxes {
        if box_item.type_code != "trun" || box_item.content_start + 8 > box_item.end {
            continue;
        }
        let trun_flags = u32_be(buf, box_item.content_start).unwrap_or(0) & 0x00FF_FFFF;
        let count = u32_be(buf, box_item.content_start + 4).unwrap_or(0) as usize;
        let mut toff = box_item.content_start + 8;
        let mut data_offset: isize = 0;

        if (trun_flags & 0x000001) != 0 {
            if let Some(raw) = u32_be(buf, toff) {
                data_offset = (raw as i32) as isize;
            }
            toff += 4;
        }
        if (trun_flags & 0x000004) != 0 {
            toff += 4;
        }

        let mut pos = base + data_offset;
        for _ in 0..count {
            if toff > box_item.end {
                break;
            }
            let mut sample_size = default_size;
            if (trun_flags & 0x000100) != 0 {
                toff += 4;
            }
            if (trun_flags & 0x000200) != 0 {
                sample_size = u32_be(buf, toff).unwrap_or(0) as usize;
                toff += 4;
            }
            if (trun_flags & 0x000400) != 0 {
                toff += 4;
            }
            if (trun_flags & 0x000800) != 0 {
                toff += 4;
            }

            let entry = senc_entries.get(sample_index);
            let iv = entry.map(|e| e.iv.as_slice()).unwrap_or(&[]);
            let subsamples = entry.map(|e| e.subsamples.as_slice()).unwrap_or(&[]);

            if !iv.is_empty() || !constant_iv.is_empty() {
                let buffer_pos = pos - segment_start as isize;
                if buffer_pos >= 0 {
                    let bpos = buffer_pos as usize;
                    if bpos.saturating_add(sample_size) <= buf.len() {
                        let iv16 = normalize_iv(iv, constant_iv);
                        decrypt_sample(buf, bpos, sample_size, &iv16, subsamples, key_bytes);
                    }
                }
            }
            pos += sample_size as isize;
            sample_index += 1;
        }
    }

    // Strip protection boxes
    for box_item in &child_boxes {
        if PROTECTION_BOXES.contains(&box_item.type_code.as_str()) {
            write_ascii(buf, box_item.start + 4, "free");
            continue;
        }
        if (box_item.type_code == "sbgp" || box_item.type_code == "sgpd")
            && box_item.content_start + 8 <= box_item.end
            && ascii(buf, box_item.content_start + 4, 4) == "seig"
        {
            write_ascii(buf, box_item.start + 4, "free");
        }
    }
}

pub fn decrypt_segment(
    buf: &mut [u8],
    key_bytes: &[u8; 16],
    iv_size: u8,
    constant_iv: &[u8],
    segment_start: usize,
) {
    let mut pending_moof: Option<CencBox> = None;
    let top = iter_boxes(buf, 0, buf.len());
    for box_item in top {
        if box_item.type_code == "moof" {
            pending_moof = Some(box_item);
            continue;
        }
        if box_item.type_code == "mdat" {
            if let Some(moof) = pending_moof.take() {
                let moof_start_in_file = segment_start + moof.start;
                for child in iter_boxes(buf, moof.content_start, moof.end) {
                    if child.type_code == "traf" {
                        process_traf(
                            buf,
                            &child,
                            moof_start_in_file,
                            segment_start,
                            iv_size,
                            constant_iv,
                            key_bytes,
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hybrid_plan_parses_valid_json() {
        let json = serde_json::json!({
            "cdnUrl": "https://cdn.example/track.mp4",
            "initRange": { "start": 0, "end": 700 },
            "ranges": [
                { "start": 701, "end": 2000 },
                { "start": 2001, "end": 3500 }
            ],
            "key": "00112233445566778899aabbccddeeff",
            "ivSize": 8,
            "constantIv": "",
            "encrypted": true
        });
        let plan = HybridPlan::from_json(Some(&json)).unwrap();
        assert_eq!(plan.cdn_url, "https://cdn.example/track.mp4");
        assert_eq!(plan.ranges.len(), 2);
        assert!(plan.encrypted);
        assert_eq!(plan.iv_size, 8);
    }

    #[test]
    fn import_key_and_aes_ctr_roundtrip() {
        let key = import_content_key("0x00112233445566778899aabbccddeeff").unwrap();
        let iv8 = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let iv16 = normalize_iv(&iv8, &[]);

        let original = b"hello world cenc clear+enc payload!".to_vec();
        let mut buf = original.clone();
        // Encrypt with same AES-128-CTR (CTR is symmetric)
        let subsamples = vec![
            Subsample { clear: 6, enc: 10 },
            Subsample { clear: 4, enc: 15 },
        ];
        decrypt_sample(&mut buf, 0, original.len(), &iv16, &subsamples, &key);
        assert_ne!(buf, original);
        assert_eq!(&buf[..6], &original[..6]);

        // Decrypt back
        decrypt_sample(&mut buf, 0, original.len(), &iv16, &subsamples, &key);
        assert_eq!(buf, original);
    }
}
