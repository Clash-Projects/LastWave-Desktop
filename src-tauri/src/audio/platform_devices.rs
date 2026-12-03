use std::collections::{BTreeSet, HashSet};

use serde_json::Value;

use crate::models::dac_device::DacDevice;
use crate::models::pcm_format::PcmFormat;

const STANDARD_PCM_RATES: &[i32] = &[44100, 48000, 88200, 96000, 176400, 192000];
const EXTENDED_PCM_RATES: &[i32] = &[
    44100, 48000, 88200, 96000, 176400, 192000, 352800, 384000, 705600, 768000,
];
const STANDARD_BIT_DEPTHS: &[i32] = &[16, 24, 32];

/// Standard integer PCM capabilities used when the backend does not expose
/// an explicit hardware rate/depth matrix (CoreAudio/PipeWire physical sinks).
pub fn standard_pcm_formats() -> Vec<PcmFormat> {
    build_pcm_formats(STANDARD_PCM_RATES, STANDARD_BIT_DEPTHS, 2)
}

fn build_pcm_formats(rates: &[i32], depths: &[i32], channels: i32) -> Vec<PcmFormat> {
    let mut set = BTreeSet::new();
    for &rate in rates {
        if rate <= 0 {
            continue;
        }
        for &depth in depths {
            if matches!(depth, 16 | 24 | 32) {
                set.insert((rate, depth));
            }
        }
    }
    set.into_iter()
        .map(|(rate, depth)| PcmFormat::new(rate, depth, channels))
        .collect()
}

fn is_non_exclusive_virtual(id: &str, name: &str) -> bool {
    let id_l = id.to_ascii_lowercase();
    let name_l = name.to_ascii_lowercase();
    if id_l == "null" || id_l.ends_with("/auto_null") || id_l.ends_with(".null") {
        return true;
    }
    if id_l.starts_with("pulse/")
        || id_l.starts_with("sdl/")
        || id_l.starts_with("openal/")
        || id_l.starts_with("jack/")
        || id_l.starts_with("oss/")
    {
        return true;
    }
    if id_l.starts_with("alsa/dmix")
        || id_l.starts_with("alsa/plug")
        || id_l.starts_with("alsa/pulse")
        || id_l.starts_with("alsa/pipewire")
        || id_l == "alsa/default"
    {
        return true;
    }
    [
        "airplay",
        "bluetooth",
        "blackhole",
        "soundflower",
        "loopback",
        "virtual",
        "teams audio",
        "zoomaudio",
        "dummy output",
    ]
    .iter()
    .any(|kw| id_l.contains(kw) || name_l.contains(kw))
}

fn enrich_mpv_device(id: &str, description: &str) -> DacDevice {
    let id_l = id.to_ascii_lowercase();
    let virtual_or_mixer = is_non_exclusive_virtual(id, description);
    let exclusive_supported = if virtual_or_mixer {
        false
    } else {
        id_l.starts_with("coreaudio/")
            || id_l.starts_with("coreaudio_exclusive/")
            || id_l.starts_with("alsa/")
            || id_l.starts_with("pipewire/")
            || id_l.starts_with("wasapi/")
    };

    let formats = if exclusive_supported {
        standard_pcm_formats()
    } else {
        Vec::new()
    };

    DacDevice {
        id: id.to_string(),
        name: description.to_string(),
        is_default: false,
        exclusive_supported,
        hardware_volume: false,
        formats,
        ..Default::default()
    }
}

/// Converts libmpv's `audio-device-list` JSON into [`DacDevice`] entries with
/// backend-appropriate exclusive capabilities and PCM format matrices.
pub fn parse_mpv_audio_devices(json: &str) -> Vec<DacDevice> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let name = item.get("name")?.as_str()?.trim();
            if name.is_empty() || name == "auto" {
                return None;
            }
            let description = item
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .unwrap_or(name);
            Some(enrich_mpv_device(name, description))
        })
        .collect()
}

/// Converts a shared CoreAudio device ID (`coreaudio/<uid>`) into its
/// libmpv `coreaudio_exclusive` Hog Mode counterpart (`coreaudio_exclusive/<uid>`).
pub fn coreaudio_exclusive_device_id(mpv_device: &str) -> String {
    let trimmed = mpv_device.trim();
    if trimmed.is_empty() || trimmed == "auto" {
        return "auto".to_string();
    }
    if let Some(uid) = trimmed.strip_prefix("coreaudio/") {
        return format!("coreaudio_exclusive/{uid}");
    }
    trimmed.to_string()
}

/// Reverses `coreaudio_exclusive/<uid>` back to shared `coreaudio/<uid>`.
pub fn coreaudio_shared_device_id(mpv_device: &str) -> String {
    let trimmed = mpv_device.trim();
    if trimmed.is_empty() || trimmed == "auto" {
        return "auto".to_string();
    }
    if let Some(uid) = trimmed.strip_prefix("coreaudio_exclusive/") {
        return format!("coreaudio/{uid}");
    }
    trimmed.to_string()
}

// ---------------------------------------------------------------------------
// Linux ALSA procfs + PipeWire discovery
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlsaCard {
    pub index: u32,
    pub short_id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlsaPcmEntry {
    pub card: u32,
    pub device: u32,
    pub name: String,
}

/// Parses `/proc/asound/cards`.
pub fn parse_alsa_cards(cards_text: &str) -> Vec<AlsaCard> {
    let mut cards = Vec::new();
    for line in cards_text.lines() {
        let trimmed = line.trim_start();
        let Some((idx_str, rest)) = trimmed.split_once('[') else {
            continue;
        };
        let Ok(index) = idx_str.trim().parse::<u32>() else {
            continue;
        };
        let Some((short_raw, after_bracket)) = rest.split_once("]:") else {
            continue;
        };
        let short_id = short_raw.trim().to_string();
        let after = after_bracket.trim();
        let name = after
            .split_once(" - ")
            .map(|(_, friendly)| friendly.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or(after)
            .to_string();
        cards.push(AlsaCard {
            index,
            short_id,
            name,
        });
    }
    cards
}

/// Parses `/proc/asound/pcm` and retains playback-capable subdevices only.
pub fn parse_alsa_pcm(pcm_text: &str) -> Vec<AlsaPcmEntry> {
    let mut out = Vec::new();
    for line in pcm_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((id_part, rest)) = trimmed.split_once(':') else {
            continue;
        };
        let Some((card_s, dev_s)) = id_part.trim().split_once('-') else {
            continue;
        };
        let (Ok(card), Ok(device)) = (card_s.trim().parse::<u32>(), dev_s.trim().parse::<u32>()) else {
            continue;
        };
        let segments: Vec<&str> = rest.split(':').map(str::trim).collect();
        let has_playback = segments
            .iter()
            .any(|seg| seg.to_ascii_lowercase().contains("playback"));
        if !has_playback {
            continue;
        }
        let name = segments
            .first()
            .copied()
            .filter(|s| !s.is_empty())
            .unwrap_or("PCM")
            .to_string();
        out.push(AlsaPcmEntry { card, device, name });
    }
    out
}

fn bit_depth_from_alsa_format(fmt: &str) -> Option<i32> {
    let upper = fmt.trim().to_ascii_uppercase();
    if upper.contains("DSD") {
        return None;
    }
    if upper.contains("32") {
        Some(32)
    } else if upper.contains("24") {
        Some(24)
    } else if upper.contains("16") {
        Some(16)
    } else {
        None
    }
}

fn parse_alsa_rates_line(rates_part: &str) -> Vec<i32> {
    let lower = rates_part.to_ascii_lowercase();
    if lower.contains("continuous") {
        let nums: Vec<i32> = rates_part
            .split(|c: char| !c.is_ascii_digit())
            .filter_map(|s| s.parse::<i32>().ok())
            .collect();
        if let (Some(&min_r), Some(&max_r)) = (nums.first(), nums.get(1)) {
            return EXTENDED_PCM_RATES
                .iter()
                .copied()
                .filter(|&r| r >= min_r && r <= max_r)
                .collect();
        }
    }
    rates_part
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|s| s.parse::<i32>().ok())
        .filter(|&r| r >= 8000 && r <= 768000)
        .collect()
}

fn channels_supports_stereo(channels_part: &str) -> bool {
    let trimmed = channels_part.trim();
    if let Ok(ch) = trimmed.parse::<i32>() {
        return ch >= 2;
    }
    let nums: Vec<i32> = trimmed
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|s| s.parse::<i32>().ok())
        .collect();
    if let (Some(&min_c), Some(&max_c)) = (nums.first(), nums.get(1)) {
        return min_c <= 2 && max_c >= 2;
    }
    true
}

/// Parses `/proc/asound/card<N>/stream<D>` `Playback:` section into [`PcmFormat`] list.
pub fn parse_alsa_stream_formats(stream_text: &str) -> Vec<PcmFormat> {
    let mut in_playback = false;
    let mut set = BTreeSet::new();
    let mut cur_depth: Option<i32> = None;
    let mut cur_stereo = true;
    let mut cur_rates: Vec<i32> = Vec::new();

    let flush = |depth: Option<i32>, stereo: bool, rates: &mut Vec<i32>, out: &mut BTreeSet<(i32, i32)>| {
        if stereo {
            if let Some(d) = depth {
                for &r in rates.iter() {
                    out.insert((r, d));
                }
            }
        }
        rates.clear();
    };

    for raw in stream_text.lines() {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("Playback:") {
            in_playback = true;
            cur_depth = None;
            cur_stereo = true;
            cur_rates.clear();
            continue;
        }
        if trimmed.eq_ignore_ascii_case("Capture:") {
            if in_playback {
                flush(cur_depth, cur_stereo, &mut cur_rates, &mut set);
                break;
            }
            continue;
        }
        if !in_playback {
            continue;
        }
        if trimmed.starts_with("Altset ") || trimmed.starts_with("Interface ") {
            flush(cur_depth, cur_stereo, &mut cur_rates, &mut set);
            cur_depth = None;
            cur_stereo = true;
        } else if let Some(val) = trimmed.strip_prefix("Format:") {
            if let Some(d) = bit_depth_from_alsa_format(val) {
                cur_depth = Some(d);
            }
        } else if let Some(val) = trimmed.strip_prefix("Bits:") {
            if let Ok(b) = val.trim().parse::<i32>() {
                if matches!(b, 16 | 24 | 32) {
                    cur_depth = Some(b);
                }
            }
        } else if let Some(val) = trimmed.strip_prefix("Channels:") {
            cur_stereo = channels_supports_stereo(val);
        } else if let Some(val) = trimmed.strip_prefix("Rates:") {
            cur_rates.extend(parse_alsa_rates_line(val));
        }
    }
    if in_playback {
        flush(cur_depth, cur_stereo, &mut cur_rates, &mut set);
    }

    set.into_iter()
        .map(|(r, d)| PcmFormat::new(r, d, 2))
        .collect()
}

/// Parses `/proc/asound/card<N>/codec#<K>` HDA `Audio Output` nodes.
pub fn parse_alsa_codec_formats(codec_text: &str) -> Vec<PcmFormat> {
    let mut in_audio_out = false;
    let mut in_pcm = false;
    let mut rates: Vec<i32> = Vec::new();
    let mut depths: Vec<i32> = Vec::new();
    let mut set = BTreeSet::new();

    let flush = |rates: &mut Vec<i32>, depths: &mut Vec<i32>, out: &mut BTreeSet<(i32, i32)>| {
        for &r in rates.iter() {
            for &d in depths.iter() {
                if matches!(d, 16 | 24 | 32) {
                    out.insert((r, d));
                }
            }
        }
        rates.clear();
        depths.clear();
    };

    for raw in codec_text.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with("Node 0x") {
            flush(&mut rates, &mut depths, &mut set);
            in_audio_out = trimmed.contains("[Audio Output]");
            in_pcm = false;
            continue;
        }
        if !in_audio_out {
            continue;
        }
        if trimmed.starts_with("PCM:") {
            in_pcm = true;
            continue;
        }
        if in_pcm {
            if let Some((_, list)) = trimmed.split_once("]:") {
                if trimmed.starts_with("rates") {
                    rates.extend(parse_alsa_rates_line(list));
                } else if trimmed.starts_with("bits") {
                    for tok in list.split_whitespace() {
                        if let Ok(b) = tok.parse::<i32>() {
                            // Normalize 20-bit HDA transport into 24-bit container.
                            let mapped = if b == 20 { 24 } else { b };
                            if matches!(mapped, 16 | 24 | 32) && !depths.contains(&mapped) {
                                depths.push(mapped);
                            }
                        }
                    }
                }
            } else if !trimmed.starts_with("formats") {
                in_pcm = false;
            }
        }
    }
    flush(&mut rates, &mut depths, &mut set);

    set.into_iter()
        .map(|(r, d)| PcmFormat::new(r, d, 2))
        .collect()
}

/// Builds direct ALSA hardware [`DacDevice`] records (`alsa/hw:CARD=...,DEV=...`)
/// using card/pcm metadata and a caller-supplied format reader per `(card, device)`.
pub fn build_alsa_devices<F>(
    cards: &[AlsaCard],
    pcm_entries: &[AlsaPcmEntry],
    mut read_formats: F,
) -> Vec<DacDevice>
where
    F: FnMut(u32, u32) -> Vec<PcmFormat>,
{
    let mut playback_counts: std::collections::HashMap<u32, usize> =
        std::collections::HashMap::new();
    for entry in pcm_entries {
        *playback_counts.entry(entry.card).or_insert(0) += 1;
    }

    pcm_entries
        .iter()
        .map(|entry| {
            let card = cards.iter().find(|c| c.index == entry.card);
            let id = match card.map(|c| c.short_id.as_str()).filter(|s| !s.is_empty()) {
                Some(short_id) => format!("alsa/hw:CARD={short_id},DEV={}", entry.device),
                None => format!("alsa/hw:{},{}", entry.card, entry.device),
            };
            let card_name = card
                .map(|c| c.name.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("ALSA Audio");
            let single_dev = playback_counts.get(&entry.card).copied().unwrap_or(1) <= 1;
            let name = if single_dev
                || entry.name.eq_ignore_ascii_case("USB Audio")
                || entry.name.eq_ignore_ascii_case(card_name)
            {
                format!("{card_name} [ALSA]")
            } else {
                format!("{card_name} — {} [ALSA]", entry.name)
            };
            let probed = read_formats(entry.card, entry.device);
            let formats = if probed.is_empty() {
                standard_pcm_formats()
            } else {
                probed
            };
            DacDevice {
                id,
                name,
                is_default: false,
                exclusive_supported: true,
                hardware_volume: false,
                formats,
                ..Default::default()
            }
        })
        .collect()
}

/// Combines libmpv's `audio-device-list` (e.g. `pipewire/...`) with direct ALSA
/// hardware devices discovered from `/proc/asound`.
pub fn merge_linux_devices(mpv_devices: Vec<DacDevice>, alsa_devices: Vec<DacDevice>) -> Vec<DacDevice> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut merged = Vec::new();

    for mut dev in alsa_devices {
        if seen.insert(dev.id.clone()) {
            dev.is_default = false;
            merged.push(dev);
        }
    }
    for dev in mpv_devices {
        if seen.insert(dev.id.clone()) {
            merged.push(dev);
        }
    }

    // Prefer PipeWire non-null device first, then ALSA hardware, when marking default.
    if !merged.iter().any(|d| d.is_default) {
        if let Some(pw) = merged
            .iter_mut()
            .find(|d| d.id.starts_with("pipewire/") && d.exclusive_supported)
        {
            pw.is_default = true;
        } else if let Some(first_excl) = merged.iter_mut().find(|d| d.exclusive_supported) {
            first_excl.is_default = true;
        } else if let Some(first) = merged.first_mut() {
            first.is_default = true;
        }
    }

    merged
}

#[cfg(target_os = "linux")]
fn discover_linux_alsa_devices() -> Vec<DacDevice> {
    let Ok(cards_text) = std::fs::read_to_string("/proc/asound/cards") else {
        return Vec::new();
    };
    let Ok(pcm_text) = std::fs::read_to_string("/proc/asound/pcm") else {
        return Vec::new();
    };
    let cards = parse_alsa_cards(&cards_text);
    let pcms = parse_alsa_pcm(&pcm_text);
    build_alsa_devices(&cards, &pcms, |card_idx, dev_idx| {
        let stream_path = format!("/proc/asound/card{card_idx}/stream{dev_idx}");
        if let Ok(stream_text) = std::fs::read_to_string(&stream_path) {
            let parsed = parse_alsa_stream_formats(&stream_text);
            if !parsed.is_empty() {
                return parsed;
            }
        }
        if dev_idx == 0 {
            if let Ok(stream_text) = std::fs::read_to_string(format!("/proc/asound/card{card_idx}/stream0")) {
                let parsed = parse_alsa_stream_formats(&stream_text);
                if !parsed.is_empty() {
                    return parsed;
                }
            }
        }
        if let Ok(codec_text) = std::fs::read_to_string(format!("/proc/asound/card{card_idx}/codec#0")) {
            let parsed = parse_alsa_codec_formats(&codec_text);
            if !parsed.is_empty() {
                return parsed;
            }
        }
        Vec::new()
    })
}

// ---------------------------------------------------------------------------
// macOS CoreAudio profiler enrichment
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreAudioProfile {
    pub name: String,
    pub is_default: bool,
    pub exclusive_supported: bool,
    pub sample_rate_hz: Option<i32>,
    pub is_output: bool,
}

fn collect_profiler_items<'a>(value: &'a Value, out: &mut Vec<&'a Value>) {
    match value {
        Value::Array(arr) => {
            for v in arr {
                collect_profiler_items(v, out);
            }
        }
        Value::Object(map) => {
            if map.contains_key("_items") {
                if let Some(items) = map.get("_items") {
                    collect_profiler_items(items, out);
                }
            } else if map.contains_key("_name") {
                out.push(value);
            }
        }
        _ => {}
    }
}

/// Parses `system_profiler SPAudioDataType -json` output.
pub fn parse_macos_profiler_json(json: &str) -> Vec<CoreAudioProfile> {
    let Ok(root) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let Some(data) = root.get("SPAudioDataType") else {
        return Vec::new();
    };
    let mut raw_items = Vec::new();
    collect_profiler_items(data, &mut raw_items);

    raw_items
        .into_iter()
        .filter_map(|item| {
            let name = item.get("_name")?.as_str()?.trim().to_string();
            if name.is_empty() {
                return None;
            }
            let outputs = item
                .get("coreaudio_device_output")
                .and_then(Value::as_i64)
                .unwrap_or_else(|| {
                    if item.get("coreaudio_output_source").is_some()
                        || item.get("coreaudio_default_audio_output_device").is_some()
                    {
                        2
                    } else {
                        0
                    }
                });
            let is_output = outputs > 0;
            if !is_output {
                return None;
            }
            let is_default = item
                .get("coreaudio_default_audio_output_device")
                .and_then(Value::as_str)
                .is_some_and(|v| v == "spaudio_yes");
            let transport = item
                .get("coreaudio_device_transport")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let exclusive_supported = !transport.contains("bluetooth")
                && !transport.contains("airplay")
                && !transport.contains("virtual")
                && !is_non_exclusive_virtual("", &name);
            let sample_rate_hz = item
                .get("coreaudio_device_srate")
                .and_then(Value::as_i64)
                .filter(|&r| r >= 8000 && r <= 768000)
                .map(|r| r as i32);

            Some(CoreAudioProfile {
                name,
                is_default,
                exclusive_supported,
                sample_rate_hz,
                is_output,
            })
        })
        .collect()
}

/// Applies `system_profiler` metadata onto CoreAudio [`DacDevice`] entries from mpv.
pub fn enrich_macos_devices(
    mut mpv_devices: Vec<DacDevice>,
    profiles: &[CoreAudioProfile],
) -> Vec<DacDevice> {
    for dev in &mut mpv_devices {
        if let Some(profile) = profiles.iter().find(|p| {
            p.name.eq_ignore_ascii_case(&dev.name)
                || dev.name.to_ascii_lowercase().contains(&p.name.to_ascii_lowercase())
        }) {
            if profile.is_default {
                dev.is_default = true;
            }
            dev.exclusive_supported = profile.exclusive_supported;
            if dev.exclusive_supported {
                let mut rates: Vec<i32> = STANDARD_PCM_RATES.to_vec();
                if let Some(sr) = profile.sample_rate_hz {
                    if !rates.contains(&sr) {
                        rates.push(sr);
                    }
                }
                dev.formats = build_pcm_formats(&rates, STANDARD_BIT_DEPTHS, 2);
            } else {
                dev.formats.clear();
            }
        }
    }

    if !mpv_devices.iter().any(|d| d.is_default) {
        if let Some(first_excl) = mpv_devices
            .iter_mut()
            .find(|d| d.exclusive_supported && d.id.starts_with("coreaudio"))
        {
            first_excl.is_default = true;
        } else if let Some(first) = mpv_devices.first_mut() {
            first.is_default = true;
        }
    }

    mpv_devices
}

#[cfg(target_os = "macos")]
fn read_macos_profiles() -> Vec<CoreAudioProfile> {
    let Ok(output) = std::process::Command::new("system_profiler")
        .args(["SPAudioDataType", "-json"])
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let Ok(json) = std::str::from_utf8(&output.stdout) else {
        return Vec::new();
    };
    parse_macos_profiler_json(json)
}

/// Discovers and enriches audio devices on the current non-Windows platform.
pub fn probe_platform_devices(mpv_json: Option<&str>) -> Vec<DacDevice> {
    let mpv_devices = mpv_json.map(parse_mpv_audio_devices).unwrap_or_default();

    #[cfg(target_os = "linux")]
    {
        let alsa = discover_linux_alsa_devices();
        merge_linux_devices(mpv_devices, alsa)
    }

    #[cfg(target_os = "macos")]
    {
        let profiles = read_macos_profiles();
        enrich_macos_devices(mpv_devices, &profiles)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        mpv_devices
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_linux_alsa_cards_pcm_and_stream_formats() {
        let cards_txt = "\
 0 [PCH            ]: HDA-Intel - HDA Intel PCH
                      HDA Intel PCH at 0xdf220000 irq 136
 1 [D90            ]: USB-Audio - Topping D90
                      Topping D90 at usb-0000:00:14.0-2, high speed
";
        let pcm_txt = "\
00-00: ALC1220 Analog : ALC1220 Analog : playback 1 : capture 1
01-00: USB Audio : USB Audio : playback 1
02-00: USB Mic : USB Audio : capture 1
";
        let stream_txt = "\
Topping D90 at usb-0000:00:14.0-2, high speed : USB Audio

Playback:
  Status: Stop
  Interface 1
    Altset 1
    Format: S32_LE
    Channels: 2
    Rates: 44100, 48000, 88200, 96000, 176400, 192000, 384000
  Interface 1
    Altset 2
    Format: S24_3LE
    Channels: 2
    Rates: 44100, 96000
  Interface 1
    Altset 3
    Format: DSD_U32_BE
    Channels: 2
    Rates: 44100

Capture:
  Status: Stop
  Interface 2
    Altset 1
    Format: S16_LE
    Channels: 1
    Rates: 8000
";
        let cards = parse_alsa_cards(cards_txt);
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[1].short_id, "D90");
        assert_eq!(cards[1].name, "Topping D90");

        let pcms = parse_alsa_pcm(pcm_txt);
        assert_eq!(pcms.len(), 2); // capture-only USB Mic skipped

        let devs = build_alsa_devices(&cards, &pcms, |card, _| {
            if card == 1 {
                parse_alsa_stream_formats(stream_txt)
            } else {
                Vec::new()
            }
        });
        assert_eq!(devs.len(), 2);
        assert_eq!(devs[0].id, "alsa/hw:CARD=PCH,DEV=0");
        assert_eq!(devs[1].id, "alsa/hw:CARD=D90,DEV=0");
        assert_eq!(devs[1].name, "Topping D90 [ALSA]");
        assert!(devs[1].exclusive_supported);
        assert!(devs[1].supports(&PcmFormat::new(384000, 32, 2)));
        assert!(devs[1].supports(&PcmFormat::new(96000, 24, 2)));
        assert!(!devs[1].supports(&PcmFormat::new(8000, 16, 2)));
    }

    #[test]
    fn merges_linux_pipewire_and_alsa_default_preference() {
        let mpv_json = r#"[
            {"name":"auto","description":"Autoselect device"},
            {"name":"pipewire/alsa_output.usb-Topping_D90","description":"Topping D90 PipeWire"},
            {"name":"pulse/alsa_output.pci","description":"Pulse Analog"}
        ]"#;
        let mpv_devs = parse_mpv_audio_devices(mpv_json);
        assert!(mpv_devs[0].exclusive_supported);
        assert!(!mpv_devs[1].exclusive_supported); // pulse/ is mixer-only

        let alsa = vec![DacDevice {
            id: "alsa/hw:CARD=D90,DEV=0".to_string(),
            name: "Topping D90 [ALSA]".to_string(),
            exclusive_supported: true,
            formats: standard_pcm_formats(),
            ..Default::default()
        }];
        let merged = merge_linux_devices(mpv_devs, alsa);
        assert_eq!(merged.len(), 3);
        let default_dev = merged.iter().find(|d| d.is_default).unwrap();
        assert!(default_dev.id.starts_with("pipewire/"));
    }

    #[test]
    fn parses_macos_profiler_and_rewrites_coreaudio_exclusive_id() {
        assert_eq!(
            coreaudio_exclusive_device_id("coreaudio/AppleUSBAudioEngine:Qudelix"),
            "coreaudio_exclusive/AppleUSBAudioEngine:Qudelix"
        );
        assert_eq!(
            coreaudio_shared_device_id("coreaudio_exclusive/AppleUSBAudioEngine:Qudelix"),
            "coreaudio/AppleUSBAudioEngine:Qudelix"
        );
        assert_eq!(coreaudio_exclusive_device_id("auto"), "auto");

        let profiler_json = r#"{
            "SPAudioDataType": [{
                "_items": [
                    {
                        "_name": "MacBook Pro Microphone",
                        "coreaudio_device_input": 1
                    },
                    {
                        "_name": "USB DAC 384K",
                        "coreaudio_default_audio_output_device": "spaudio_yes",
                        "coreaudio_device_output": 2,
                        "coreaudio_device_srate": 384000,
                        "coreaudio_device_transport": "coreaudio_device_type_usb"
                    },
                    {
                        "_name": "AirPods Pro",
                        "coreaudio_device_output": 2,
                        "coreaudio_device_srate": 48000,
                        "coreaudio_device_transport": "coreaudio_device_type_bluetooth"
                    }
                ]
            }]
        }"#;
        let profiles = parse_macos_profiler_json(profiler_json);
        assert_eq!(profiles.len(), 2);

        let mpv_json = r#"[
            {"name":"coreaudio/USB-DAC-UID","description":"USB DAC 384K"},
            {"name":"coreaudio/BT-UID","description":"AirPods Pro"}
        ]"#;
        let enriched = enrich_macos_devices(parse_mpv_audio_devices(mpv_json), &profiles);
        assert!(enriched[0].is_default);
        assert!(enriched[0].exclusive_supported);
        assert!(enriched[0].supports(&PcmFormat::new(384000, 32, 2)));
        assert!(!enriched[1].exclusive_supported);
        assert!(enriched[1].formats.is_empty());
    }
}
