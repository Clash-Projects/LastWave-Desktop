use std::collections::HashSet;
use std::sync::OnceLock;

/// Shared matching vocabulary for the two YouTube/addon matchers.
///
/// Safety note: these words only ever *demote* a candidate that carries
/// them unasked (penalty, pool exclusion, faithful-version veto). A
/// request that names the word itself ("Live Forever", "Stereo Hearts",
/// "Part of Me", "Tribute") always matches itself exactly, so genuine
/// titles containing these words are unaffected.
pub struct MatchVocab;

impl MatchVocab {
    /// Language names that appear in titles/albums of per-language releases
    /// (one soundtrack released in Telugu / Hindi / Tamil under the same
    /// title and artist). Port of Native's `LANGUAGE_TOKENS`.
    pub const LANGUAGE_TOKENS: &'static [&'static str] = &[
        "telugu",
        "tamil",
        "hindi",
        "kannada",
        "malayalam",
        "punjabi",
        "marathi",
        "gujarati",
        "bengali",
        "bhojpuri",
        "odia",
        "oriya",
        "assamese",
        "urdu",
        "sanskrit",
        "haryanvi",
        "rajasthani",
        "maithili",
        "tulu",
        "konkani",
        "sindhi",
        "kashmiri",
        "pahari",
        "nepali",
        "sinhala",
        "sinhalese",
        "english",
        "spanish",
        "espanol",
        "castellano",
        "french",
        "francais",
        "german",
        "deutsch",
        "italian",
        "italiano",
        "portuguese",
        "portugues",
        "japanese",
        "korean",
        "chinese",
        "mandarin",
        "cantonese",
        "cantopop",
        "mandopop",
        "arabic",
        "turkish",
        "persian",
        "farsi",
        "russian",
        "indonesian",
        "malay",
        "thai",
        "vietnamese",
        "tagalog",
        "filipino",
    ];

    /// Version billing words (excluding [`Self::LANGUAGE_TOKENS`], which are
    /// included in [`Self::version_words`]).
    pub const BASE_VERSION_WORDS: &'static [&'static str] = &[
        // Core versions
        "live",
        "remix",
        "karaoke",
        "cover",
        "instrumental",
        "slowed",
        "sped",
        "nightcore",
        "acoustic",
        "demo",
        "edit",
        "remaster",
        "remastered",
        "mono",
        "stereo",
        "version",
        "deluxe",
        "bonus",
        "mix",
        "extended",
        "radio",
        "clean",
        "explicit",
        "original",
        "orchestral",
        "unplugged",
        "rerecorded",
        "anniversary",
        "edition",
        // Android VERSION_WORDS + identity variants
        "remixes",
        "rmx",
        "refix",
        "flip",
        "bootleg",
        "mashup",
        "medley",
        "concert",
        "vocals",
        "vocal",
        "acapella",
        "acappella",
        "backing",
        "stems",
        "stem",
        "reprise",
        "remake",
        "rework",
        "reverb",
        "lofi",
        "symphonic",
        "part",
        "pt",
        "chapter",
        "atmos",
        "dolby",
        "spatial",
        "tribute",
        "chopped",
        "screwed",
        "boosted",
        "8d",
        "session",
        "unreleased",
        "instrumentals",
        "offvocal",
        "minus",
        "bgm",
        "piano",
        "guitar",
        "violin",
        "cello",
        "lullaby",
        "ringtone",
        "8bit",
        // Dubbed / translated releases
        "dub",
        "dubbed",
    ];

    /// Label filler that never distinguishes recordings: parental tags,
    /// upload/packaging labels and the bare feat keywords left over after
    /// the credit itself is removed. Real version billing is NOT here.
    pub const NEUTRAL_WORDS: &'static [&'static str] = &[
        "explicit",
        "clean",
        "official",
        "audio",
        "video",
        "visualizer",
        "lyrics",
        "lyric",
        "lyrical",
        "hd",
        "hq",
        "4k",
        "track",
        "music",
        "song",
        "songs",
        "full",
        "mv",
        "ost",
        "soundtrack",
        "feat",
        "ft",
    ];

    /// Cached set of all version words (base version words + language tokens).
    pub fn version_words() -> &'static HashSet<&'static str> {
        static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
        SET.get_or_init(|| {
            let mut set = HashSet::with_capacity(
                Self::BASE_VERSION_WORDS.len() + Self::LANGUAGE_TOKENS.len(),
            );
            set.extend(Self::BASE_VERSION_WORDS.iter().copied());
            set.extend(Self::LANGUAGE_TOKENS.iter().copied());
            set
        })
    }

    /// Cached set of [`Self::LANGUAGE_TOKENS`].
    pub fn language_tokens() -> &'static HashSet<&'static str> {
        static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
        SET.get_or_init(|| Self::LANGUAGE_TOKENS.iter().copied().collect())
    }

    /// Cached set of [`Self::NEUTRAL_WORDS`].
    pub fn neutral_words() -> &'static HashSet<&'static str> {
        static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
        SET.get_or_init(|| Self::NEUTRAL_WORDS.iter().copied().collect())
    }

    /// Normalizes Unicode compatibility forms (NFKC), lowercases, and folds
    /// Latin combining diacritics (`É -> e`, `ñ -> n`) without stripping
    /// non-Latin vowel signs/matras (Hindi, Tamil, Telugu, Arabic) or splitting
    /// Korean Hangul syllables / Japanese dakuten.
    pub fn fold_latin_diacritics(s: &str) -> String {
        use unicode_normalization::UnicodeNormalization;
        let mut out = String::with_capacity(s.len());
        for ch in s.nfkc() {
            if ch <= '\u{024F}' && !ch.is_ascii() {
                for d in std::iter::once(ch).nfd() {
                    if !matches!(d, '\u{0300}'..='\u{036F}') {
                        for lc in d.to_lowercase() {
                            out.push(lc);
                        }
                    }
                }
            } else if matches!(ch, '\u{0300}'..='\u{036F}') {
                // Ignore combining diacritic marks on already-decomposed Latin bases.
            } else {
                for lc in ch.to_lowercase() {
                    out.push(lc);
                }
            }
        }
        out
    }

    /// Languages a title/album names, by script and by language word.
    /// Port of Native's `extractLanguages`.
    pub fn languages_of(raw: &str) -> HashSet<String> {
        if raw.trim().is_empty() {
            return HashSet::new();
        }
        let mut out = HashSet::new();
        let mut has_cjk_ideograph = false;
        let mut has_kana = false;

        for ch in raw.chars() {
            match ch {
                '\u{0C00}'..='\u{0C7F}' => {
                    out.insert("telugu".to_string());
                }
                '\u{0B80}'..='\u{0BFF}' => {
                    out.insert("tamil".to_string());
                }
                '\u{0C80}'..='\u{0CFF}' => {
                    out.insert("kannada".to_string());
                }
                '\u{0D00}'..='\u{0D7F}' => {
                    out.insert("malayalam".to_string());
                }
                '\u{0A00}'..='\u{0A7F}' => {
                    out.insert("punjabi".to_string());
                }
                '\u{0980}'..='\u{09FF}' => {
                    out.insert("bengali".to_string());
                }
                '\u{0A80}'..='\u{0AFF}' => {
                    out.insert("gujarati".to_string());
                }
                '\u{0B00}'..='\u{0B7F}' => {
                    out.insert("odia".to_string());
                }
                '\u{0900}'..='\u{097F}' => {
                    out.insert("hindi".to_string());
                }
                '\u{0E00}'..='\u{0E7F}' => {
                    out.insert("thai".to_string());
                }
                '\u{0400}'..='\u{04FF}' => {
                    out.insert("russian".to_string());
                }
                '\u{AC00}'..='\u{D7AF}'
                | '\u{1100}'..='\u{11FF}'
                | '\u{3130}'..='\u{318F}' => {
                    out.insert("korean".to_string());
                }
                '\u{3040}'..='\u{309F}' | '\u{30A0}'..='\u{30FF}' => {
                    has_kana = true;
                    out.insert("japanese".to_string());
                }
                '\u{4E00}'..='\u{9FFF}' => {
                    has_cjk_ideograph = true;
                }
                _ => {}
            }
        }

        out.extend(Self::explicit_languages_of(raw));

        if has_cjk_ideograph && !has_kana && !out.contains("japanese") && !out.contains("korean") {
            out.insert("chinese".to_string());
        }

        out
    }

    /// Explicit language words/tags mentioned in a title or album (excluding
    /// script inference so native-script originals aren't confused with dubs).
    pub fn explicit_languages_of(raw: &str) -> HashSet<String> {
        let mut out = HashSet::new();
        if raw.trim().is_empty() {
            return out;
        }
        let tokens = Self::language_tokens();
        let folded = Self::fold_latin_diacritics(raw);
        let sanitized: String = folded
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c.is_whitespace() {
                    c
                } else {
                    ' '
                }
            })
            .collect();

        for w in sanitized.split_whitespace() {
            if tokens.contains(w) {
                out.insert(w.to_string());
            }
            match w {
                "panjabi" => {
                    out.insert("punjabi".to_string());
                }
                "bangla" => {
                    out.insert("bengali".to_string());
                }
                "espanol" | "castellano" => {
                    out.insert("spanish".to_string());
                }
                "francais" => {
                    out.insert("french".to_string());
                }
                "deutsch" => {
                    out.insert("german".to_string());
                }
                "italiano" => {
                    out.insert("italian".to_string());
                }
                "portugues" => {
                    out.insert("portuguese".to_string());
                }
                "farsi" => {
                    out.insert("persian".to_string());
                }
                "sinhalese" => {
                    out.insert("sinhala".to_string());
                }
                "filipino" => {
                    out.insert("tagalog".to_string());
                }
                "mandarin" | "cantonese" | "mandopop" | "cantopop" => {
                    out.insert("chinese".to_string());
                }
                _ => {}
            }
        }
        out
    }
}
