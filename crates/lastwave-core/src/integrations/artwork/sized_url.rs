//! CDN thumbnail requests, ported from Tauri's `src/lib/artworkUrl.ts`.
use regex::Regex;
use std::sync::LazyLock;

pub fn bucket(edge: u32) -> u32 {
    [96, 160, 320, 480, 600, 1024, 1400, 2000]
        .into_iter()
        .find(|&size| edge <= size)
        .unwrap_or(2000)
}

/// Rewrite only recognized CDN paths; preserve query strings and unknown URLs.
pub fn sized_artwork_url(raw: &str, edge: u32) -> String {
    static APPLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+x\d+bb").unwrap());
    static DEEZER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(/images/(?:cover|artist)/[0-9a-f]+/)\d+x\d+-").unwrap());
    static SPOTIFY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"ab67616d0000(?:b273|1e02|4851|82c1)").unwrap());
    static GOOGLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"=(?:w\d+-h\d+|s\d+)([^?#]*)$").unwrap());
    static GOOGLE_PATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/w\d+-h\d+/").unwrap());
    let raw = raw.trim();
    let Ok(url) = url::Url::parse(raw) else {
        return raw.to_string();
    };
    if !matches!(url.scheme(), "http" | "https") {
        return raw.to_string();
    }
    let host = url.host_str().unwrap_or("");
    let is_host = |domain: &str| {
        host == domain || host.strip_suffix(domain).is_some_and(|s| s.ends_with('.'))
    };
    let px = bucket(edge);
    // Work on the original string to avoid re-encoding signed query parameters.
    let end = raw.find(['?', '#']).unwrap_or(raw.len());
    let (path, tail) = raw.split_at(end);
    let next = if is_host("mzstatic.com") || is_host("apple.com") {
        APPLE
            .replace_all(path, format!("{px}x{px}bb"))
            .to_string()
            .replace("{w}", &px.to_string())
            .replace("{h}", &px.to_string())
            .replace("{f}", "jpg")
    } else if is_host("dzcdn.net") || is_host("deezer.com") {
        let px = px.min(1900);
        DEEZER
            .replace(path, format!("${{1}}{px}x{px}-"))
            .to_string()
    } else if is_host("scdn.co") || is_host("spotifycdn.com") {
        let id = if px <= 96 {
            "ab67616d00004851"
        } else if px <= 300 {
            "ab67616d00001e02"
        } else if px <= 640 {
            "ab67616d0000b273"
        } else {
            "ab67616d000082c1"
        };
        SPOTIFY.replace(path, id).to_string()
    } else if is_host("googleusercontent.com") || is_host("ggpht.com") {
        if GOOGLE.is_match(path) {
            GOOGLE
                .replace(path, |caps: &regex::Captures| {
                    let crop = if caps[1].contains("-c") { "-c" } else { "" };
                    if caps[0].starts_with("=s") {
                        format!("=s{px}{crop}")
                    } else {
                        format!("=w{px}-h{px}{crop}-l95-rj")
                    }
                })
                .to_string()
        } else {
            GOOGLE_PATH
                .replace(path, format!("/w{px}-h{px}/"))
                .to_string()
        }
    } else if is_host("ytimg.com") {
        // hqdefault is 4:3 with black bars baked in; both of these are 16:9.
        // Old videos have no hq720, so callers retry the original URL.
        let frame = if px < 300 { "mqdefault" } else { "hq720" };
        path.replace("hqdefault", frame)
    } else {
        path.to_string()
    };
    format!("{next}{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_requests_match_tauri() {
        for (input, edge, expected) in [
            (
                "https://is1.mzstatic.com/x/3000x3000bb.jpg",
                80,
                "https://is1.mzstatic.com/x/96x96bb.jpg",
            ),
            (
                "https://lh3.googleusercontent.com/a=w1200-h1200-c-k?sig=abc%2F#x",
                80,
                "https://lh3.googleusercontent.com/a=w96-h96-c-l95-rj?sig=abc%2F#x",
            ),
            (
                "https://yt3.ggpht.com/a=s1200-c",
                128,
                "https://yt3.ggpht.com/a=s160-c",
            ),
            (
                "https://lh3.googleusercontent.com/w1200-h1200/a",
                256,
                "https://lh3.googleusercontent.com/w320-h320/a",
            ),
            (
                "https://cdn.dzcdn.net/images/cover/abcd/1900x1900-80.jpg",
                80,
                "https://cdn.dzcdn.net/images/cover/abcd/96x96-80.jpg",
            ),
            (
                "https://i.scdn.co/image/ab67616d000082c1abcd",
                80,
                "https://i.scdn.co/image/ab67616d00004851abcd",
            ),
            (
                "https://i.ytimg.com/vi/id/hqdefault.jpg",
                80,
                "https://i.ytimg.com/vi/id/mqdefault.jpg",
            ),
            (
                "https://i.ytimg.com/vi/id/hqdefault.jpg",
                1024,
                "https://i.ytimg.com/vi/id/hq720.jpg",
            ),
            (
                "https://other.example/1200x1200bb.jpg",
                80,
                "https://other.example/1200x1200bb.jpg",
            ),
            (
                "https://evil.example/x/googleusercontent.com/a=s1200",
                80,
                "https://evil.example/x/googleusercontent.com/a=s1200",
            ),
            ("/tmp/cover.jpg", 80, "/tmp/cover.jpg"),
            ("data:image/png;base64,abc", 80, "data:image/png;base64,abc"),
        ] {
            assert_eq!(sized_artwork_url(input, edge), expected);
        }
    }
}
