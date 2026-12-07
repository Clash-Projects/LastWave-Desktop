//! AutoEq headphone database (github.com/jaakkopasanen/AutoEq): search the
//! results index and download a headphone's `ParametricEQ.txt`.

use std::time::Duration;

use serde::Serialize;
use tokio::sync::OnceCell;

use crate::models::equalizer_models::ParametricEq;

const RESULTS_URL: &str = "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results";
const SEARCH_LIMIT: usize = 40;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoEqEntry {
    pub name: String,
    /// Who measured it, e.g. "oratory1990" or "crinacle on GRAS 43AG-7".
    pub source: String,
    /// Index path, e.g. "./oratory1990/over-ear/Sennheiser%20HD%20600".
    pub path: String,
}

/// Parses `results/INDEX.md` lines like
/// `- [Sennheiser HD 600](./oratory1990/over-ear/Sennheiser%20HD%20600) by oratory1990`.
pub fn parse_index(md: &str) -> Vec<AutoEqEntry> {
    md.lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("- [")?;
            let (name, rest) = rest.split_once("](")?;
            // Paths may contain parentheses, so split on the last ") by ".
            let (path, source) = rest.rsplit_once(") by ")?;
            if !path.starts_with("./") || path.contains("..") || path.contains('?') {
                return None;
            }
            Some(AutoEqEntry {
                name: name.to_string(),
                source: source.trim().to_string(),
                path: path.to_string(),
            })
        })
        .collect()
}

/// Entries whose name contains every query word; names starting with the
/// query come first, then shorter names.
pub fn search(entries: &[AutoEqEntry], query: &str, limit: usize) -> Vec<AutoEqEntry> {
    let query = query.trim().to_lowercase();
    let terms: Vec<&str> = query.split_whitespace().collect();
    if terms.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<(bool, usize, &AutoEqEntry)> = entries
        .iter()
        .filter_map(|e| {
            let name = e.name.to_lowercase();
            terms
                .iter()
                .all(|t| name.contains(t))
                .then(|| (!name.starts_with(&query), e.name.len(), e))
        })
        .collect();
    hits.sort_by_key(|&(not_prefix, len, _)| (not_prefix, len));
    hits.into_iter()
        .take(limit)
        .map(|(_, _, e)| e.clone())
        .collect()
}

pub struct AutoEqClient {
    http: reqwest::Client,
    // shortcut: the ~850 KB index is cached for the session only; cache it
    // on disk if repeated launches make the first search feel slow.
    index: OnceCell<Vec<AutoEqEntry>>,
}

impl AutoEqClient {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            index: OnceCell::new(),
        }
    }

    async fn index(&self) -> Result<&[AutoEqEntry], String> {
        self.index
            .get_or_try_init(|| async {
                let text = self.get_text(&format!("{RESULTS_URL}/INDEX.md")).await?;
                let entries = parse_index(&text);
                if entries.is_empty() {
                    return Err("The AutoEq headphone list came back empty".to_string());
                }
                Ok(entries)
            })
            .await
            .map(Vec::as_slice)
    }

    pub async fn search(&self, query: &str) -> Result<Vec<AutoEqEntry>, String> {
        Ok(search(self.index().await?, query, SEARCH_LIMIT))
    }

    /// Downloads and parses the parametric EQ for an index `path`.
    pub async fn fetch(&self, path: &str) -> Result<ParametricEq, String> {
        // Only paths from the index are fetched, never an arbitrary URL.
        let entry = self
            .index()
            .await?
            .iter()
            .find(|e| e.path == path)
            .cloned()
            .ok_or_else(|| "That headphone isn't in the AutoEq list".to_string())?;
        let dir = entry.path.trim_start_matches("./");
        let folder = dir.rsplit('/').next().unwrap_or(dir);
        let text = self
            .get_text(&format!("{RESULTS_URL}/{dir}/{folder}%20ParametricEQ.txt"))
            .await?;
        ParametricEq::parse(&entry.name, &entry.source, &text)
            .ok_or_else(|| format!("AutoEq has no parametric EQ for {}", entry.name))
    }

    async fn get_text(&self, url: &str) -> Result<String, String> {
        let resp = self
            .http
            .get(url)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(|e| format!("Couldn't reach AutoEq: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!(
                "AutoEq download failed (HTTP {})",
                resp.status().as_u16()
            ));
        }
        resp.text()
            .await
            .map_err(|e| format!("AutoEq download failed: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDEX: &str = "# Index\n\
        This is a list of all equalization profiles.\n\
        \n\
        - [Sennheiser HD 600](./oratory1990/over-ear/Sennheiser%20HD%20600) by oratory1990\n\
        - [Sennheiser HD 600](./crinacle/GRAS%2043AG-7%20over-ear/Sennheiser%20HD%20600) by crinacle on GRAS 43AG-7\n\
        - [1MORE Aero (ANC Off)](./HypetheSonics/GRAS%20RA0045%20in-ear/1MORE%20Aero%20(ANC%20Off)) by HypetheSonics on GRAS RA0045\n\
        - [Sennheiser HD 650 Custom](./x/over-ear/Sennheiser%20HD%20650%20Custom) by x\n\
        - [Evil](https://example.com/x) by nobody\n\
        - [Escape](./../../etc) by nobody\n";

    #[test]
    fn parses_index_lines_including_parentheses_and_rejects_foreign_paths() {
        let entries = parse_index(INDEX);
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[1].source, "crinacle on GRAS 43AG-7");
        assert_eq!(entries[2].name, "1MORE Aero (ANC Off)");
        assert_eq!(
            entries[2].path,
            "./HypetheSonics/GRAS%20RA0045%20in-ear/1MORE%20Aero%20(ANC%20Off)"
        );
    }

    #[test]
    fn search_matches_all_words_and_ranks_prefix_then_length() {
        let entries = parse_index(INDEX);
        let hits = search(&entries, "hd 6", 10);
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[2].name, "Sennheiser HD 650 Custom");
        assert_eq!(
            search(&entries, "aero anc", 10)[0].name,
            "1MORE Aero (ANC Off)"
        );
        assert!(search(&entries, "   ", 10).is_empty());
        assert_eq!(search(&entries, "hd", 1).len(), 1);
    }
}
