# Release updater

The updater reads GitHub's latest published release, then downloads its `latest.json`
asset. The manifest version must match the release tag without its leading `v`.
Releases without a manifest are not offered as updates.

`platforms` maps `OS-ARCH` to package entries. Supported OS values are `linux`,
`windows`, and `macos`; architectures are `x86_64` and `aarch64`. Each package
contains `name`, `downloadUrl`, and `size` (bytes). Linux uses `deb`, `rpm`, or
`appimage`; Windows uses `setup` or `portable`; macOS uses `archive` (currently the universal DMG).
Only packages for the running app's compiled OS and architecture appear in the picker.
The default package follows the detected installation type. Windows portable builds select the matching portable ZIP, which is downloaded and
revealed for manual extraction. Older manifests without a portable entry offer the
setup installer instead.

On version tags, both Windows jobs ZIP their prepared portable folders and upload
`LastWave_VERSION_x64-portable.zip` / `LastWave_arm64_VERSION-portable.zip` (CI renames ARM assets so they sort after x64: pre-3.1 updaters took the first match) to the
draft release. Each ZIP contains a `lastwave/` folder with the executable and assets.

CI waits for the Windows x64/ARM64, Linux x64, and macOS build jobs, generates the manifest from the
release's actual asset URLs and sizes, and uploads it to the draft release. Verify
that the manifest job succeeded before publishing the draft. Missing expected assets
fail generation rather than publishing a partial manifest.

To regenerate manually from release metadata:

```sh
RELEASE_ID=$(gh release view v3.1.0 --repo Clash-Projects/LastWave-Desktop --json databaseId --jq '.databaseId')
gh api "repos/Clash-Projects/LastWave-Desktop/releases/${RELEASE_ID}" > /tmp/lastwave-release.json
python3 scripts/generate-update-manifest.py < /tmp/lastwave-release.json > latest.json
```

The root `latest.json` is generated and ignored by Git. The 3.0.0 test fixture lives
in `src-tauri/src/integrations/updates/fixtures/` and is independent of release output.
The existing download path checks advertised file sizes; manifests do not add
cryptographic signatures.
