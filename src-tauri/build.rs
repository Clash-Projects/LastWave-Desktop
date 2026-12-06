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
            if !native_libs.join("libmpv-2.dll").is_file() {
                assert_eq!(std::env::var("CARGO_CFG_TARGET_ARCH").as_deref(), Ok("x86_64"),
                    "Automatic libmpv download supports Windows x64; supply resources/libmpv/libmpv-2.dll for your target architecture");
                fetch_windows_mpv(&native_libs);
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
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        // cef-dll-sys stages Chromium beside the executable, including for dev
        // and portable builds. Resolve libcef without a global loader override.
        println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN");
        stage_linux_cef();
    }
    tauri_build::build();
}

/// Pinned, self-contained audio build: FFmpeg dependencies are linked into the DLL.
fn fetch_windows_mpv(out: &Path) {
    const URL: &str = "https://github.com/media-kit/libmpv-win32-audio-build/releases/download/2023-09-24/mpv-dev-x86_64-20230924-git-652a1dd.7z";
    const SHA256: &str = "583af5a291fc99ae2641794ede1955c368eb4c19dc05f4f0a9c7f9456edeb6a8";
    let tmp = Path::new(&std::env::var("OUT_DIR").unwrap()).join("libmpv-windows");
    std::fs::create_dir_all(&tmp).unwrap();
    let archive = tmp.join("libmpv.7z");
    // --retry alone skips non-standard failures (CI once got HTTP 618 and the build died).
    run(Command::new("curl").args(["-fL", "--retry", "5", "--retry-all-errors", "--retry-delay", "5", "--connect-timeout", "15", "--max-time", "300", URL, "-o"]).arg(&archive), "download Windows libmpv");
    let checksum = format!("{:x}", Sha256::digest(std::fs::read(&archive).expect("read libmpv archive")));
    assert_eq!(checksum, SHA256, "Windows libmpv archive checksum mismatch");
    // Windows' built-in bsdtar supports 7z; no separate 7-Zip install is needed.
    run(Command::new("tar").arg("-xf").arg(&archive).arg("-C").arg(&tmp).arg("libmpv-2.dll"), "extract Windows libmpv");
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

/// CEF's alpha build script assumes Cargo's older OUT_DIR layout. Stage its
/// distribution beside our executable on both old and new Cargo versions.
fn stage_linux_cef() {
    let source = std::env::var_os("DEP_TAURI_RUNTIME_CEF_CEF_DIR")
        .expect("CEF runtime must expose its binary distribution");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let destination = out.ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "build"))
        .and_then(Path::parent)
        .expect("Cargo build directory");
    stage_cef_directory(Path::new(&source), destination);
}

fn stage_cef_directory(source: &Path, destination: &Path) {
    std::fs::create_dir_all(destination).expect("create CEF runtime directory");
    for entry in std::fs::read_dir(source).expect("read CEF distribution") {
        let entry = entry.expect("CEF distribution entry");
        let path = entry.path();
        let target = destination.join(entry.file_name());
        if path.is_file() {
            println!("cargo:rerun-if-changed={}", path.display());
            if target.exists() {
                std::fs::remove_file(&target).expect("replace staged CEF file");
            }
            // Avoid duplicating the large Chromium library on the same filesystem.
            if std::fs::hard_link(&path, &target).is_err() {
                std::fs::copy(&path, &target).expect("stage CEF runtime file");
            }
        } else if entry.file_name() == "locales" {
            stage_cef_directory(&path, &target);
        }
    }
}
