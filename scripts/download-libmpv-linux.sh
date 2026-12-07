#!/usr/bin/env bash
set -euo pipefail

repo_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
mapfile -t release < <(python3 - "$repo_dir/scripts/libmpv-linux-release.json" <<'PY'
import json, re, sys
with open(sys.argv[1]) as file:
    release = json.load(file)
assert re.fullmatch(r'v[0-9][A-Za-z0-9._-]*', release['tag'])
assert re.fullmatch(r'[0-9a-f]{64}', release['sha256'])
print(release['tag'])
print(release['sha256'])
PY
)
[[ "${#release[@]}" == 2 ]] || { echo 'Invalid libmpv release lock' >&2; exit 1; }
archive=libmpv-linux-x64.tar.xz
temp_dir="$(mktemp -d)"
trap 'rm -rf "$temp_dir"' EXIT
curl --fail --location --retry 3 \
  "https://github.com/Clash-Projects/libmpv-linux-build/releases/download/${release[0]}/$archive" \
  -o "$temp_dir/$archive"
printf '%s  %s\n' "${release[1]}" "$temp_dir/$archive" | sha256sum --check
tar -xJf "$temp_dir/$archive" -C "$temp_dir"
[[ -f "$temp_dir/libmpv/libmpv.so" ]] || { echo 'Missing packaged libmpv.so' >&2; exit 1; }
output_dir="$repo_dir/src-tauri/resources/libmpv"
mkdir -p "$(dirname "$output_dir")"
rm -rf "$output_dir"
mv "$temp_dir/libmpv" "$output_dir"
echo "Installed libmpv release ${release[0]}"
du -sh "$output_dir"
