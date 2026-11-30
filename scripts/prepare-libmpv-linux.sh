#!/usr/bin/env bash
set -euo pipefail

# Build on the oldest supported distro so bundled libraries retain its glibc baseline.
# Ubuntu/Debian prerequisites: apt-get install libmpv-dev pkg-config patchelf
repo_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
output_dir="$repo_dir/src-tauri/resources/libmpv"
command -v patchelf >/dev/null || { echo 'Install patchelf to bundle libmpv.' >&2; exit 1; }
lib_dir="$(pkg-config --variable=libdir mpv)"
mpv_library="$lib_dir/libmpv.so"
[[ -f "$mpv_library" ]] || { echo 'Install libmpv-dev (or mpv-devel) to bundle libmpv.' >&2; exit 1; }

dependencies="$(ldd "$mpv_library")"
if [[ "$dependencies" == *'not found'* ]]; then
  echo "Unresolved libmpv dependencies: $dependencies" >&2
  exit 1
fi

mkdir -p "$output_dir"
cp -L "$mpv_library" "$output_dir/libmpv.so.tmp"
# ldd includes transitive dependencies. Keep glibc and the ELF interpreter from the host;
# copy the remaining libraries using their requested SONAMEs, dereferencing symlinks.
while read -r soname arrow source rest; do
  [[ "$arrow" == '=>' && "$source" == /* ]] || continue
  case "$soname" in
    libc.so.*|libm.so.*|libpthread.so.*|libdl.so.*|librt.so.*|libresolv.so.*|libutil.so.*|libanl.so.*|libnss_*.so.*|ld-linux*) continue ;;
  esac
  cp -L "$source" "$output_dir/$soname"
done <<< "$dependencies"

# dlopen does not search the resource directory for transitive dependencies by default.
# Each library needs its own relative RUNPATH (RUNPATH is not inherited).
for library in "$output_dir"/*.so*; do
  patchelf --set-rpath '$ORIGIN' "$library"
done
# Publish the entry point only after all dependency copies and patches succeed.
mv -f "$output_dir/libmpv.so.tmp" "$output_dir/libmpv.so"
echo "Bundled libmpv and its dependencies in $output_dir"
