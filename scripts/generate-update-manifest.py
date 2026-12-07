"""Generate explicit updater entries from the completed release's expected assets."""
import json
import sys

release = json.load(sys.stdin)
version = release['tag_name'].lstrip('vV')
assets = {a['name']: a for a in release['assets']}
platforms = {}
for arch, deb_arch, rpm_arch in [('x86_64', 'amd64', 'x86_64'), ('aarch64', 'arm64', 'aarch64')]:
    win_arch = 'x64' if arch == 'x86_64' else 'arm64'
    expected = {
        f'linux-{arch}': {
            'deb': f'LastWave_{version}_{deb_arch}.deb',
            'rpm': f'LastWave-{version}-1.{rpm_arch}.rpm',
            'appimage': f'LastWave_{version}_{rpm_arch if arch == "aarch64" else "amd64"}.AppImage',
        },
        f'windows-{arch}': {
            'setup': f'LastWave_{version}_{win_arch}-setup.exe',
            'portable': f'LastWave_{version}_{win_arch}-portable.zip',
        },
        f'macos-{arch}': {'archive': f'LastWave_{version}_universal.dmg'},
    }
    # CI currently builds Linux packages only for x86_64.
    if arch == 'aarch64':
        del expected[f'linux-{arch}']
    for platform, packages in expected.items():
        platforms[platform] = {}
        for package, name in packages.items():
            if name not in assets:
                raise SystemExit(f"Missing required updater asset: {name}")
            asset = assets[name]
            if not asset['browser_download_url'].startswith('https://') or asset['size'] <= 0:
                raise SystemExit(f"Invalid updater asset URL or size: {name}")
            platforms[platform][package] = {
                'name': name, 'downloadUrl': asset['browser_download_url'], 'size': asset['size']
            }
json.dump({'version': version, 'platforms': platforms}, sys.stdout, indent=2)

sys.stdout.write('\n')
