//! Minimal ISO-BMFF (MP4) box reader plus the `sidx` builder the loopback
//! assembler needs to hand `libmpv` an indexed fMP4 file.

/// One top-level (or nested, via an explicit range) MP4 box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mp4Box {
    pub type_code: String,
    pub start: usize,
    pub size: usize,
    pub payload_start: usize,
}

impl Mp4Box {
    pub fn payload_end(&self) -> usize {
        self.start + self.size
    }
}

fn read_u32_be(bytes: &[u8], off: usize) -> Option<u32> {
    let slice = bytes.get(off..off + 4)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64_be(bytes: &[u8], off: usize) -> Option<u64> {
    let slice = bytes.get(off..off + 8)?;
    Some(u64::from_be_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn box_type_str(bytes: &[u8], off: usize) -> String {
    bytes
        .get(off..off + 4)
        .map(|s| s.iter().map(|&b| b as char).collect())
        .unwrap_or_default()
}

/// Walk the boxes in `bytes` between `start` and `end`.
///
/// Stops at the first truncated or invalid box instead of panicking.
pub fn read_mp4_boxes(bytes: &[u8], start: usize, end: Option<usize>) -> Vec<Mp4Box> {
    let mut out = Vec::new();
    let limit = end.unwrap_or(bytes.len()).min(bytes.len());
    if limit <= start || limit - start < 8 {
        return out;
    }
    let mut p = start;
    while p + 8 <= limit {
        let Some(raw_size) = read_u32_be(bytes, p) else {
            break;
        };
        let type_code = box_type_str(bytes, p + 4);
        let (size, header) = if raw_size == 1 {
            if p + 16 > limit {
                break;
            }
            let Some(large) = read_u64_be(bytes, p + 8) else {
                break;
            };
            let Ok(sz) = usize::try_from(large) else {
                break;
            };
            (sz, 16)
        } else if raw_size == 0 {
            (limit - p, 8)
        } else {
            (raw_size as usize, 8)
        };
        if size < header || p.saturating_add(size) > limit {
            break;
        }
        out.push(Mp4Box {
            type_code,
            start: p,
            size,
            payload_start: p + header,
        });
        p += size;
    }
    out
}

/// Track id + media timescale of an fMP4 init segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FragmentInitInfo {
    pub track_id: u32,
    pub timescale: u32,
}

/// Parse the `moov` of an init segment, preferring the audio (`soun`) track.
pub fn parse_fragment_init(init: &[u8]) -> Option<FragmentInitInfo> {
    let top = read_mp4_boxes(init, 0, None);
    let moov = first_box(&top, "moov")?;
    let moov_kids = read_mp4_boxes(init, moov.payload_start, Some(moov.payload_end()));
    let mut fallback = None;
    for trak in moov_kids {
        if trak.type_code != "trak" {
            continue;
        }
        let trak_kids = read_mp4_boxes(init, trak.payload_start, Some(trak.payload_end()));
        let Some(tkhd) = first_box(&trak_kids, "tkhd") else {
            continue;
        };
        let Some(mdia) = first_box(&trak_kids, "mdia") else {
            continue;
        };
        let Some(track_id) = read_track_id(init, tkhd) else {
            continue;
        };
        if track_id == 0 {
            continue;
        }
        let mdia_kids = read_mp4_boxes(init, mdia.payload_start, Some(mdia.payload_end()));
        let Some(mdhd) = first_box(&mdia_kids, "mdhd") else {
            continue;
        };
        let Some(timescale) = read_mdhd_timescale(init, mdhd) else {
            continue;
        };
        if timescale == 0 {
            continue;
        }
        let info = FragmentInitInfo {
            track_id,
            timescale,
        };
        if handler_type(init, first_box(&mdia_kids, "hdlr")) == "soun" {
            return Some(info);
        }
        if fallback.is_none() {
            fallback = Some(info);
        }
    }
    fallback
}

/// `tfdt.baseMediaDecodeTime` of the first fragment in `segment`.
pub fn parse_fragment_decode_time(segment: &[u8]) -> Option<u64> {
    let top = read_mp4_boxes(segment, 0, None);
    let moof = first_box(&top, "moof")?;
    for traf in read_mp4_boxes(segment, moof.payload_start, Some(moof.payload_end())) {
        if traf.type_code != "traf" {
            continue;
        }
        let kids = read_mp4_boxes(segment, traf.payload_start, Some(traf.payload_end()));
        let Some(tfdt) = first_box(&kids, "tfdt") else {
            continue;
        };
        if tfdt.payload_start + 4 > tfdt.payload_end() {
            continue;
        }
        let version = segment[tfdt.payload_start];
        if version == 1 {
            if tfdt.payload_start + 12 > tfdt.payload_end() {
                continue;
            }
            return read_u64_be(segment, tfdt.payload_start + 4);
        }
        return read_u32_be(segment, tfdt.payload_start + 4).map(u64::from);
    }
    None
}

/// One `sidx` reference: media subsegment byte length and duration in index ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SidxReference {
    pub size: u64,
    pub duration: u64,
}

/// Build a version-0 `sidx` describing every fragment from the end of the box to EOF.
pub fn build_segment_index(
    track_id: u32,
    timescale: u32,
    earliest_presentation_time: u64,
    references: &[SidxReference],
) -> Option<Vec<u8>> {
    if references.is_empty() || track_id == 0 || timescale == 0 {
        return None;
    }
    let ept = u32::try_from(earliest_presentation_time).ok()?;
    if references.len() > u16::MAX as usize {
        return None;
    }
    for r in references {
        if r.size == 0 || r.size > 0x7FFF_FFFF {
            return None;
        }
        if r.duration == 0 || r.duration > u32::MAX as u64 {
            return None;
        }
    }
    let byte_length = 32 + references.len() * 12;
    let mut out = vec![0u8; byte_length];
    out[0..4].copy_from_slice(&(byte_length as u32).to_be_bytes());
    out[4..8].copy_from_slice(b"sidx");
    // version 0, flags 0
    out[12..16].copy_from_slice(&track_id.to_be_bytes());
    out[16..20].copy_from_slice(&timescale.to_be_bytes());
    out[20..24].copy_from_slice(&ept.to_be_bytes());
    out[24..28].copy_from_slice(&0u32.to_be_bytes()); // first_offset
    out[28..30].copy_from_slice(&0u16.to_be_bytes()); // reserved
    out[30..32].copy_from_slice(&(references.len() as u16).to_be_bytes());

    let mut p = 32;
    for r in references {
        out[p..p + 4].copy_from_slice(&(r.size as u32).to_be_bytes());
        out[p + 4..p + 8].copy_from_slice(&(r.duration as u32).to_be_bytes());
        // starts_with_SAP = 1, SAP_type = 1
        out[p + 8..p + 12].copy_from_slice(&0x9000_0000u32.to_be_bytes());
        p += 12;
    }
    Some(out)
}

/// A parsed `sidx`: reference id, timescale, earliest presentation time, media references.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentIndex {
    pub reference_id: u32,
    pub timescale: u32,
    pub earliest_presentation_time: u64,
    pub references: Vec<SidxReference>,
}

/// Find and parse the first `sidx` box in `bytes` (v0 or v1).
///
/// Returns `None` for nested indexes (reference_type = 1), which can't be re-emitted flat.
pub fn parse_segment_index(bytes: &[u8]) -> Option<SegmentIndex> {
    let top = read_mp4_boxes(bytes, 0, None);
    let sidx = first_box(&top, "sidx")?;
    let p0 = sidx.payload_start;
    let end = sidx.payload_end();
    let version = *bytes.get(p0)?;
    let reference_id = read_u32_be(bytes, p0 + 4)?;
    let timescale = read_u32_be(bytes, p0 + 8)?;
    let (ept, mut p) = if version == 0 {
        (u64::from(read_u32_be(bytes, p0 + 12)?), p0 + 20)
    } else {
        (read_u64_be(bytes, p0 + 12)?, p0 + 28)
    };
    // reserved(2) + reference_count(2)
    let count = u16::from_be_bytes([*bytes.get(p + 2)?, *bytes.get(p + 3)?]) as usize;
    p += 4;
    if timescale == 0 || count == 0 || p + count * 12 > end {
        return None;
    }
    let mut references = Vec::with_capacity(count);
    for _ in 0..count {
        let word = read_u32_be(bytes, p)?;
        if word & 0x8000_0000 != 0 {
            return None;
        }
        references.push(SidxReference {
            size: u64::from(word & 0x7FFF_FFFF),
            duration: u64::from(read_u32_be(bytes, p + 4)?),
        });
        p += 12;
    }
    Some(SegmentIndex {
        reference_id,
        timescale,
        earliest_presentation_time: ept,
        references,
    })
}

fn first_box<'a>(boxes: &'a [Mp4Box], type_code: &str) -> Option<&'a Mp4Box> {
    boxes.iter().find(|b| b.type_code == type_code)
}

fn read_track_id(bytes: &[u8], tkhd: &Mp4Box) -> Option<u32> {
    if tkhd.payload_start + 4 > tkhd.payload_end() {
        return None;
    }
    let version = bytes[tkhd.payload_start];
    let offset = if version == 1 { 20 } else { 12 };
    if tkhd.payload_start + offset + 4 > tkhd.payload_end() {
        return None;
    }
    read_u32_be(bytes, tkhd.payload_start + offset)
}

fn read_mdhd_timescale(bytes: &[u8], mdhd: &Mp4Box) -> Option<u32> {
    if mdhd.payload_start + 4 > mdhd.payload_end() {
        return None;
    }
    let version = bytes[mdhd.payload_start];
    let offset = if version == 1 { 20 } else { 12 };
    if mdhd.payload_start + offset + 4 > mdhd.payload_end() {
        return None;
    }
    read_u32_be(bytes, mdhd.payload_start + offset)
}

fn handler_type(bytes: &[u8], hdlr: Option<&Mp4Box>) -> String {
    let Some(hdlr) = hdlr else {
        return String::new();
    };
    let at = hdlr.payload_start + 8;
    if at + 4 > hdlr.payload_end() {
        return String::new();
    }
    box_type_str(bytes, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_and_walk_sidx() {
        let sidx = build_segment_index(
            1,
            48000,
            0,
            &[
                SidxReference {
                    size: 1200,
                    duration: 48000,
                },
                SidxReference {
                    size: 1400,
                    duration: 48000,
                },
            ],
        )
        .unwrap();
        assert_eq!(sidx.len(), 32 + 24);
        let boxes = read_mp4_boxes(&sidx, 0, None);
        assert_eq!(boxes.len(), 1);
        assert_eq!(boxes[0].type_code, "sidx");
        assert_eq!(boxes[0].size, sidx.len());
    }

    #[test]
    fn parse_round_trips_built_sidx_after_leading_box() {
        let refs = [
            SidxReference { size: 1200, duration: 48000 },
            SidxReference { size: 1400, duration: 47000 },
        ];
        let sidx = build_segment_index(2, 44100, 512, &refs).unwrap();
        // A `free` box before the index, as CDN gaps sometimes carry.
        let mut bytes = vec![0, 0, 0, 8, b'f', b'r', b'e', b'e'];
        bytes.extend_from_slice(&sidx);
        let parsed = parse_segment_index(&bytes).unwrap();
        assert_eq!(parsed.reference_id, 2);
        assert_eq!(parsed.timescale, 44100);
        assert_eq!(parsed.earliest_presentation_time, 512);
        assert_eq!(parsed.references, refs.to_vec());
        assert!(parse_segment_index(&bytes[..bytes.len() - 4]).is_none());
    }

    #[test]
    fn reject_oversized_sidx_reference() {
        assert!(build_segment_index(
            1,
            48000,
            0,
            &[SidxReference {
                size: 0x8000_0000,
                duration: 100
            }]
        )
        .is_none());
    }
}
