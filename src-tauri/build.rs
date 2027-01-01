use std::path::Path;
use std::process::Command;
use sha2::{Digest, Sha256};

// Same prebuilt libmpv frameworks media_kit_libs_macos_audio bundles.
const MPV_VERSION: &str = "v0.7.3";
const MPV_SHA256: &str = "6097b2ea894802f15ff5e61ff1d3d12f2a022668db518f4d08015223cb022b86";

fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let native_libs = Path::new(&manifest_dir).join("resources/libmpv");
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("windows") => {
            println!("cargo:rerun-if-changed={}", native_libs.join("libmpv-2.dll").display());
            // The guard is arch-agnostic: a DLL staged by an earlier build for
            // a different arch is reused as-is. CI checks out fresh, but when
            // switching local targets (x64 <-> aarch64), delete
            // resources/libmpv/libmpv-2.dll to force a re-fetch.
            if !native_libs.join("libmpv-2.dll").is_file() {
                match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
                    Ok("x86_64") => fetch_windows_mpv(&native_libs),
                    // Same pin the release workflow has shipped for Windows
                    // ARM64 since v3.0.0 (shinchiro 20261111, mpv
                    // v0.42.0-38-gbcde6b93c), verified here so local
                    // `cargo build --target aarch64-pc-windows-msvc` stops
                    // panicking and CI keeps a single download path.
                    Ok("aarch64") => fetch_windows_mpv_arm64(&native_libs),
                    Ok(other) => panic!(
                        "Automatic libmpv download supports Windows x64 and ARM64, not {other}; supply resources/libmpv/libmpv-2.dll for your target architecture"
                    ),
                    Err(_) => panic!(
                        "CARGO_CFG_TARGET_ARCH is unset; supply resources/libmpv/libmpv-2.dll for your target architecture"
                    ),
                }
            }
        }
        _ => {}
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        let frameworks = Path::new(&dir).join("frameworks");
        println!("cargo:rerun-if-changed={}", frameworks.join("Mpv.framework").display());
        if !frameworks.join("Mpv.framework").exists() {
            fetch_mpv_frameworks(&frameworks);
        }
        // Bundled Mpv.framework and its ffmpeg deps use @rpath install names.
        println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/../Frameworks");
        // `tauri dev` runs the bare binary from target/, outside any .app.
        if std::env::var("PROFILE").as_deref() == Ok("debug") {
            println!("cargo:rustc-link-arg=-Wl,-rpath,{}", frameworks.display());
        }
    }
    tauri_build::build();
}

/// Pinned, self-contained audio build: FFmpeg dependencies are linked into the DLL.
fn fetch_windows_mpv(out: &Path) {
    fetch_mpv_7z(
        "https://github.com/media-kit/libmpv-win32-audio-build/releases/download/2023-09-24/mpv-dev-x86_64-20230924-git-652a1dd.7z",
        "583af5a291fc99ae2641794ede1955c368eb4c19dc05f4f0a9c7f9456edeb6a8",
        "libmpv-windows",
        out,
    );
}

/// Windows on ARM: the archive the release workflow has pinned since v3.0.0
/// (shinchiro 20261111, mpv v0.42.0-38-gbcde6b93c). `libmpv-2.dll` sits at
/// the archive root, like the x64 build.
fn fetch_windows_mpv_arm64(out: &Path) {
    fetch_mpv_7z(
        "https://github.com/shinchiro/mpv-winbuild-cmake/releases/download/20261111/mpv-dev-aarch64-20261111-git-bcde6b93cc.7z",
        "a42c1cebf7366a957c7c321a20df414b80d4a55bbc65ded032d78b749c8d6445",
        "libmpv-windows-arm64",
        out,
    );
}

/// Download a pinned libmpv 7z, verify its SHA-256, and stage `libmpv-2.dll`.
fn fetch_mpv_7z(url: &str, sha256: &str, tmp_name: &str, out: &Path) {
    let tmp = Path::new(&std::env::var("OUT_DIR").unwrap()).join(tmp_name);
    std::fs::create_dir_all(&tmp).unwrap();
    let archive = tmp.join("libmpv.7z");
    // --retry alone skips non-standard failures (CI once got HTTP 618 and the build died).
    run(Command::new("curl").args(["-fL", "--retry", "5", "--retry-all-errors", "--retry-delay", "5", "--connect-timeout", "15", "--max-time", "300", url, "-o"]).arg(&archive), "download libmpv");
    let checksum = format!("{:x}", Sha256::digest(std::fs::read(&archive).expect("read libmpv archive")));
    assert!(checksum == sha256, "libmpv archive checksum mismatch for {url}: expected {sha256}, got {checksum}");
    // Windows' built-in bsdtar supports 7z; no separate 7-Zip install is needed.
    run(Command::new("tar").arg("-xf").arg(&archive).arg("-C").arg(&tmp).arg("libmpv-2.dll"), "extract libmpv");
    std::fs::create_dir_all(out).unwrap();
    std::fs::copy(tmp.join("libmpv-2.dll"), out.join("libmpv-2.dll")).expect("stage libmpv DLL");
}

/// Download, verify and unpack the universal macOS slices into `out`.
/// Uses curl/shasum/tar, which ship with macOS.
fn fetch_mpv_frameworks(out: &Path) {
    let name = format!("libmpv-xcframeworks_{MPV_VERSION}_macos-universal-audio-full");
    let url = format!(
        "https://github.com/media-kit/libmpv-darwin-build/releases/download/{MPV_VERSION}/{name}.tar.gz"
    );
    let tmp = Path::new(&std::env::var("OUT_DIR").unwrap()).join("libmpv-fetch");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let tarball = tmp.join("libmpv.tar.gz");

    run(Command::new("curl").args(["-fsSL", "--retry", "5", "--retry-all-errors", "--retry-delay", "5"]).arg(&url).arg("-o").arg(&tarball), "download libmpv");
    let sum = Command::new("shasum").args(["-a", "256"]).arg(&tarball).output().expect("run shasum");
    let sum = String::from_utf8_lossy(&sum.stdout);
    assert!(sum.starts_with(MPV_SHA256), "libmpv tarball checksum mismatch: {sum}");
    run(Command::new("tar").arg("-xzf").arg(&tarball).arg("-C").arg(&tmp), "extract libmpv");

    let _ = std::fs::remove_dir_all(out);
    std::fs::create_dir_all(out).unwrap();
    for entry in std::fs::read_dir(tmp.join(&name)).unwrap() {
        let slice = entry.unwrap().path().join("macos-arm64_x86_64");
        for fw in std::fs::read_dir(&slice).unwrap() {
            // cp -R keeps the framework's internal symlinks intact.
            run(Command::new("cp").arg("-R").arg(fw.unwrap().path()).arg(out), "copy framework");
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

fn run(cmd: &mut Command, what: &str) {
    let status = cmd.status().unwrap_or_else(|e| panic!("{what}: {e}"));
    assert!(status.success(), "{what} failed: {status}");
}
