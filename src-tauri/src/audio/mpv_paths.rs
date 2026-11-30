use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static RESOURCE_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Tauri's resource location differs between portable, installed and AppImage builds.
pub fn set_resource_dir(path: PathBuf) {
    let _ = RESOURCE_DIR.set(path);
}

pub(crate) fn libmpv_search_dirs() -> Vec<PathBuf> {
    // Linux development uses the package manager's library, even if a portable
    // bundle was staged in the same checkout earlier.
    if cfg!(all(target_os = "linux", debug_assertions)) {
        return Vec::new();
    }
    let mut roots = Vec::new();
    if let Some(dir) = RESOURCE_DIR.get() {
        roots.push(dir.clone());
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            roots.push(dir.to_path_buf());
            #[cfg(target_os = "macos")]
            {
                roots.push(dir.join("../Frameworks"));
                roots.push(dir.join("../Resources"));
            }
        }
    }
    // Absolute source path also works for `cargo run` from an unrelated directory.
    #[cfg(debug_assertions)]
    roots.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")));
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd.join("src-tauri"));
        roots.push(cwd);
    }
    #[cfg(target_os = "macos")]
    for dir in ["/opt/homebrew/lib", "/usr/local/lib", "/opt/local/lib"] {
        roots.push(PathBuf::from(dir));
    }
    libmpv_dirs_from_roots(&roots)
}

fn libmpv_dirs_from_roots(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for root in roots {
        for suffix in ["libmpv", "resources/libmpv", "resources", "lib", "frameworks", ""] {
            let dir = root.join(suffix);
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_bundled_libraries_in_resource_and_portable_layouts() {
        let root = PathBuf::from("application");
        let dirs = libmpv_dirs_from_roots(&[root.clone(), root.clone()]);
        assert!(dirs.contains(&root.join("libmpv")));
        assert!(dirs.contains(&root.join("resources/libmpv")));
        assert!(dirs.contains(&root.join("resources")));
        assert!(dirs.contains(&root));
        assert_eq!(dirs.len(), 6, "duplicate resource roots must be deduplicated");
    }
}

/// Demuxer on-disk cache dir (mpv `cache-dir`). mpv's default location
/// fails to create on some setups (`Failed to create file cache` on
/// every open), so the app pins an explicit dir it creates itself.
pub fn mpv_cache_dir() -> PathBuf {
    std::env::temp_dir().join("lastwave").join("mpv-cache")
}

/// String form of [`mpv_cache_dir`].
pub fn mpv_cache_dir_path() -> String {
    mpv_cache_dir().to_string_lossy().into_owned()
}

/// Best-effort recursive mkdir. Never fails/panics; empty or whitespace-only
/// path is a no-op.
pub fn ensure_dir_exists(path: &Path) {
    let raw = path.to_string_lossy();
    if raw.trim().is_empty() {
        return;
    }
    let _ = std::fs::create_dir_all(path);
}

/// Async best-effort recursive mkdir matching Dart's `Future<void> ensureDirExists(String path)`.
pub async fn ensure_dir_exists_async(path: &str) {
    if path.trim().is_empty() {
        return;
    }
    let _ = tokio::fs::create_dir_all(path).await;
}
