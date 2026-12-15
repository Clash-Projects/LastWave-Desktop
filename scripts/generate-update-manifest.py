"""Generate explicit updater entries from the completed release's expected assets."""
import json
import re
import sys

release = json.load(sys.stdin)
version = release['tag_name'].lstrip('vV')
assets = {a['name']: a for a in release['assets']}
platforms = {}
# ARM assets are renamed by CI to sort after the x64 ones (old updaters take the first match).
for arch in ['x86_64', 'aarch64']:
    arm = arch == 'aarch64'
    expected = {
        f'linux-{arch}': {
            'deb': f'LastWave_{version}_{"arm64" if arm else "amd64"}.deb',
            'rpm': f'LastWave-arm64-{version}-1.aarch64.rpm' if arm else f'LastWave-{version}-1.x86_64.rpm',
            'appimage': f'LastWave_arm64_{version}.AppImage' if arm else f'LastWave_{version}_amd64.AppImage',
        },
        f'windows-{arch}': {
            'setup': f'LastWave_arm64_{version}-setup.exe' if arm else f'LastWave_{version}_x64-setup.exe',
            'portable': f'LastWave_arm64_{version}-portable.zip' if arm else f'LastWave_{version}_x64-portable.zip',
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
            # A draft's URLs use a temporary "untagged-…" segment that 404s once it is published.
            url = re.sub(r'/releases/download/[^/]+/', f"/releases/download/{release['tag_name']}/", asset['browser_download_url'])
            platforms[platform][package] = {'name': name, 'downloadUrl': url, 'size': asset['size']}
json.dump({'version': version, 'platforms': platforms}, sys.stdout, indent=2)

sys.stdout.write('\n')
