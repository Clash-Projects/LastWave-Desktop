<script lang="ts">
  import { ipcInvoke } from '$src/lib/ipc';
  import { featuresStore } from '$src/state/features.svelte';
  import { settingsStore } from '$src/state/settings.svelte';
  import type { Track } from '$src/state/types';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import {
    formatCsvFallback,
    formatM3uFallback,
    playlistTransferError,
    savePlaylistFile,
    toPlaylistFileRows,
    type PlaylistExportFormat,
  } from './playlistTransfer';

  const formats = ['m3u', 'csv'] as const;
  let { title, tracks }: { title: string; tracks: readonly Track[] } = $props();
  let exporting = $state<PlaylistExportFormat | null>(null);

  async function exportPlaylist(format: PlaylistExportFormat) {
    if (!tracks.length || exporting) return;
    exporting = format;
    try {
      const name = title;
      const rows = toPlaylistFileRows(tracks);
      const result = await savePlaylistFile(name, format, async () => {
        if (format === 'm3u') {
          const content = await ipcInvoke<string>('playlist_export_m3u', { title: name, rows });
          return content || formatM3uFallback(name, rows);
        }
        const content = await ipcInvoke<string>('playlist_export_csv', { rows });
        return content || formatCsvFallback(rows);
      });
      if (!result) return;
      featuresStore.showToast({
        title: result.saved ? `Exported ${format.toUpperCase()}` : 'Check your default downloads folder',
        subtitle: result.name,
        severity: result.saved ? 'success' : 'info',
      });
    } catch (err) {
      featuresStore.showToast({
        title: `Could not export ${format.toUpperCase()}`,
        subtitle: playlistTransferError(err, 'Try again.'),
        severity: 'error',
      });
    } finally {
      exporting = null;
    }
  }
</script>

{#each formats as format}
  {@const label = format === 'm3u' ? 'M3U playlist' : 'CSV spreadsheet'}
  <Buttons
    variant="secondary"
    disabled={!tracks.length || exporting !== null}
    tooltip={settingsStore.downloadDir
      ? `Export as ${label}. Music downloads are in ${settingsStore.downloadDir}`
      : `Export as ${label}`}
    onclick={() => exportPlaylist(format)}
  >
    <WaveIcon name="download" size={14} /> {exporting === format ? 'Exporting…' : format.toUpperCase()}
  </Buttons>
{/each}
