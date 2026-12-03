# LastWave Desktop

Desktop YouTube Music client built with **Rust** and **Tauri v2** for Windows, Linux, and macOS — featuring Bit-Perfect playback, Automix, Lossless addons, and advanced audiophile features.

## Structure

- [`crates/firebird-models/`](crates/firebird-models) — Pure Rust domain models (`firebird-models` crate)
- [`src-tauri/`](src-tauri) — Tauri v2 backend (`storage`, `extractor`, `audio`, `integrations`, `commands`)
- [`docs/architecture.md`](docs/architecture.md) — Module & workspace overview
- [`scripts/`](scripts) — Workspace check & test scripts
- [`.github/workflows/ci.yml`](.github/workflows/ci.yml) — Cross-platform CI checks

## Development

```powershell
# Check & run all workspace unit tests
.\scripts\check.ps1
```

## libmpv runtime

Windows x64 builds automatically download and verify a pinned, self-contained
[libmpv audio DLL](https://github.com/media-kit/libmpv-win32-audio-build/releases/tag/2023-09-24).
The first build requires internet access and Windows' built-in `curl` and `tar`.
For offline builds or other Windows architectures, place a compatible
`libmpv-2.dll` (and any dependent DLLs) in `src-tauri/resources/libmpv/` first.

Linux development and Deb/RPM packages use the system libmpv. Package dependencies
install it automatically (`libmpv2 | libmpv1` on Debian/Ubuntu, `mpv-libs` on Fedora).
For development, install the runtime matching your distribution:

```sh
sudo apt-get install libmpv2 # Ubuntu 22.04: libmpv1
# Fedora: sudo dnf install mpv-libs
```

Linux builds produce Deb/RPM packages by default; these contain no bundled libmpv.
AppImage and portable builds explicitly stage libmpv and its dependencies:

```sh
sudo apt-get install libmpv-dev pkg-config patchelf
# Fedora: sudo dnf install mpv-devel pkgconf-pkg-config patchelf
bash scripts/prepare-libmpv-linux.sh
bun run tauri build --bundles appimage --config src-tauri/tauri.appimage.conf.json
```

The staging script writes `src-tauri/resources/libmpv/` with relative library search
paths. Only the AppImage config and CI portable artifacts include this directory.
Use the oldest supported distribution when staging portable libraries (CI uses
Ubuntu 22.04); glibc and graphics drivers come from the target system. Run the staging
script again to refresh the libraries after upgrading libmpv.

When distributing a bare executable manually, copy the staged directory beside it
as `libmpv/`. Linux development always uses system libmpv; Windows development also
searches the source resources directory.
Installed builds use Tauri's resource directory, including inside an AppImage.
The player and audio analyzer share the same library loader. If loading fails,
the in-app playback notification includes the native loader's diagnostic details.

### Native Linux plugin dialog layout check

```sh
node scripts/test-plugin-dialog-layout.mjs
```

Requires Python 3 with PyGObject, GTK 3, WebKit2 4.1 introspection bindings,
and a graphical display (or `xvfb-run`). The check renders the actual Svelte
detail modal in WebKitGTK and verifies content height, viewport fit, scrolling,
and header position with short/long READMEs, theme overrides, and UI scaling.
