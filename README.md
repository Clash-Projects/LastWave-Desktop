# Firebird

Tauri v2 Rust backend for LastWave Desktop.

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

### Native Linux plugin dialog layout check

```sh
node scripts/test-plugin-dialog-layout.mjs
```

Requires Python 3 with PyGObject, GTK 3, WebKit2 4.1 introspection bindings,
and a graphical display (or `xvfb-run`). The check renders the actual Svelte
detail modal in WebKitGTK and verifies content height, viewport fit, scrolling,
and header position with short/long READMEs, theme overrides, and UI scaling.
