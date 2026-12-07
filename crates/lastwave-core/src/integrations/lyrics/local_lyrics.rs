//! Lyrics that ship with a local file: an `.lrc` beside it (`song.flac.lrc`, which LastWave
//! downloads write, or `song.lrc`) or lyrics embedded in its tags (ID3 USLT, Vorbis LYRICS,
//! MP4 ©lyr). Read before any network provider, so local and downloaded songs have lyrics
//! offline and always match the file.

use std::path::Path;

use crate::models::lyrics_models::{parse_enhanced_lrc, parse_lrc, LyricLine, LyricsResult};

pub fn read_local_lyrics(path: &str) -> Option<LyricsResult> {
    let file = Path::new(path);
    if path.is_empty() || !file.is_file() {
        return None;
    }
    let sidecars = [format!("{path}.lrc"), file.with_extension("lrc").to_string_lossy().into_owned()];
    for sidecar in &sidecars {
        if let Ok(text) = std::fs::read_to_string(sidecar) {
            if let Some(res) = from_text(&text, "local-lrc") {
                return Some(res);
            }
        }
    }
    embedded(file).and_then(|text| from_text(&text, "local-tags"))
}

fn embedded(file: &Path) -> Option<String> {
    use lofty::prelude::{ItemKey, TaggedFileExt};
    let tagged = lofty::read_from_path(file).ok()?;
    tagged
        .tags()
        .iter()
        .find_map(|tag| tag.get_string(&ItemKey::Lyrics).map(str::to_string))
        .filter(|s| !s.trim().is_empty())
}

/// Timestamped text becomes synced lyrics; anything else plain lines.
fn from_text(text: &str, source: &str) -> Option<LyricsResult> {
    let text = text.trim_start_matches('\u{feff}');
    let synced = parse_lrc(text);
    if !synced.is_empty() {
        return Some(LyricsResult {
            lines: synced,
            is_synced: true,
            is_word_synced: !parse_enhanced_lrc(text).is_empty(),
            plain_lyrics: String::new(),
            is_instrumental: false,
            source: source.to_string(),
        });
    }
    let lines: Vec<LyricLine> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| LyricLine {
            time_ms: 0,
            duration_ms: 0,
            text: l.to_string(),
            syllables: Vec::new(),
            transliteration: String::new(),
            agent: None,
        })
        .collect();
    if lines.is_empty() {
        return None;
    }
    Some(LyricsResult {
        lines,
        is_synced: false,
        is_word_synced: false,
        plain_lyrics: text.to_string(),
        is_instrumental: false,
        source: source.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_sidecar_lrc_next_to_the_file() {
        let dir = std::env::temp_dir().join(format!("lw_local_lyrics_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let song = dir.join("song.flac");
        std::fs::write(&song, b"not really audio").unwrap();
        std::fs::write(dir.join("song.flac.lrc"), "[00:01.00]Hello\n[00:03.50]World\n").unwrap();
        let res = read_local_lyrics(&song.to_string_lossy()).expect("sidecar lyrics");
        assert!(res.is_synced);
        assert_eq!(res.lines.len(), 2);
        assert_eq!(res.lines[1].time_ms, 3500);
        assert_eq!(res.source, "local-lrc");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plain_text_becomes_unsynced_lines() {
        let res = from_text("first line\n\nsecond line\n", "local-tags").unwrap();
        assert!(!res.is_synced);
        assert_eq!(res.lines.len(), 2);
    }

    #[test]
    fn missing_file_has_no_lyrics() {
        assert!(read_local_lyrics("").is_none());
        assert!(read_local_lyrics("Z:/definitely/not/here.mp3").is_none());
    }
}
