# Release updater

The updater reads GitHub's latest published release, then downloads its `latest.json`
asset. The manifest version must match the release tag without its leading `v`.
Releases without a manifest are not offered as updates.

`platforms` maps `OS-ARCH` to package entries. Supported OS values are `linux`,
`windows`, and `macos`; architectures are `x86_64` and `aarch64`. Each package
contains `name`, `downloadUrl`, and `size` (bytes). Linux uses `deb`, `rpm`, or
`appimage`; Windows uses `setup`; macOS uses `archive` (currently the universal DMG).
Only packages for the running app's compiled OS and architecture appear in the picker.
The default package follows the detected installation type. Windows portable builds
currently offer the setup installer.

CI waits for all five build jobs, generates the manifest from the
release's actual asset URLs and sizes, and uploads it to the draft release. Verify
that the manifest job succeeded before publishing the draft. Missing expected assets
fail generation rather than publishing a partial manifest.

To regenerate manually from release metadata:

```sh
gh api repos/Clash-Projects/LastWave-Desktop/releases/tags/v3.0.0 > /tmp/lastwave-release.json
python3 scripts/generate-update-manifest.py < /tmp/lastwave-release.json > latest.json
```

The root `latest.json` is generated and ignored by Git. The 3.0.0 test fixture lives
in `src-tauri/src/integrations/updates/fixtures/` and is independent of release output.
The existing download path checks advertised file sizes; manifests do not add
cryptographic signatures.
