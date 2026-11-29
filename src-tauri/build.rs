use std::path::Path;
use std::process::Command;

// Same prebuilt libmpv frameworks media_kit_libs_macos_audio bundles.
const MPV_VERSION: &str = "v0.7.3";
const MPV_SHA256: &str = "6097b2ea894802f15ff5e61ff1d3d12f2a022668db518f4d08015223cb022b86";

fn main() {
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

    run(Command::new("curl").arg("-fsSL").arg(&url).arg("-o").arg(&tarball), "download libmpv");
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
