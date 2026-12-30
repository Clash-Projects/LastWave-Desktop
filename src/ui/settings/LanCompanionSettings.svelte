<script lang="ts">
  import { onMount } from 'svelte';
  import { ipcInvokeOrThrow } from '$src/lib/ipc';
  import Switch from '$src/ui/components/Switch.svelte';

  type HostStatus = {
    addresses: { ip: string; name: string; recommended: boolean }[];
    canAllowFirewall: boolean;
    listening: string | null;
    preferredAddress: string | null;
    paired: boolean;
    librarySyncEnabled: boolean;
  };

  let status = $state<HostStatus | null>(null);
  let address = $state('');
  type PairingCode = {
    code: string;
    expiresInSeconds: number;
    qrWidth: number;
    qrModules: boolean[];
  };
  let pairing = $state<PairingCode | null>(null);
  let canvas = $state<HTMLCanvasElement>();

  $effect(() => {
    const ctx = canvas?.getContext('2d');
    if (!ctx || !pairing) return;
    const { qrWidth, qrModules } = pairing;
    const quietZone = 4;
    const scale = 6;
    const size = (qrWidth + quietZone * 2) * scale;
    ctx.canvas.width = size;
    ctx.canvas.height = size;
    ctx.fillStyle = '#fff';
    ctx.fillRect(0, 0, size, size);
    ctx.fillStyle = '#000';
    qrModules.forEach((dark, index) => {
      if (!dark) return;
      const x = index % qrWidth + quietZone;
      const y = Math.floor(index / qrWidth) + quietZone;
      ctx.fillRect(x * scale, y * scale, scale, scale);
    });
  });
  let volumeOutput = $state('');
  let volumeOutputs = $state<[id: string, name: string][]>([]);

  async function loadVolumeOutputs() {
    try {
      const next = await ipcInvokeOrThrow<{ selected: string; outputs: [string, string][] }>('companion_volume_outputs');
      if (!next) return;
      volumeOutput = next.selected;
      // Keep an unplugged choice visible instead of showing an empty picker.
      volumeOutputs = !next.selected || next.outputs.some(([id]) => id === next.selected)
        ? next.outputs
        : [...next.outputs, [next.selected, `${next.selected} (not connected)`]];
    } catch (reason) {
      error = String(reason);
    }
  }

  async function chooseVolumeOutput() {
    error = '';
    try {
      await ipcInvokeOrThrow('companion_set_volume_output', { output: volumeOutput });
    } catch (reason) {
      error = String(reason);
      await loadVolumeOutputs();
    }
  }

  let busy = $state(false);
  let copied = $state(false);
  let firewallAllowed = $state(false);
  let error = $state('');
  let expiry: ReturnType<typeof setTimeout> | undefined;
  let pendingRefresh: Promise<HostStatus | null> | undefined;

  function beginAction() {
    // A poll started before this action can finish after busy is false again.
    pendingRefresh = undefined;
    busy = true;
    error = '';
  }

  function applyStatus(next: HostStatus | null, resetPairing = false) {
    // A replacement code is issued while paired is already true.
    if (resetPairing || next?.listening !== status?.listening || next?.paired !== status?.paired) {
      clearTimeout(expiry);
      pairing = null;
    }
    status = next;
  }

  async function refresh() {
    if (busy || pendingRefresh) return;
    const request = ipcInvokeOrThrow<HostStatus>('companion_status');
    pendingRefresh = request;
    try {
      const next = await request;
      if (!next || pendingRefresh !== request) return;
      applyStatus(next);
      const available = next.addresses.map((option) => option.ip);
      if (!available.includes(address)) {
        address = next.listening?.split(':')[0]
          ?? next.preferredAddress ?? available[0] ?? '';
        if (!available.includes(address)) address = available[0] ?? '';
      }
    } catch (reason) {
      if (pendingRefresh === request) error = String(reason);
    } finally {
      if (pendingRefresh === request) pendingRefresh = undefined;
    }
  }

  onMount(() => {
    void refresh();
    void loadVolumeOutputs();
    const interval = setInterval(() => void refresh(), 3000);
    return () => {
      pendingRefresh = undefined;
      clearInterval(interval);
      clearTimeout(expiry);
    };
  });

  async function configure(enabled: boolean) {
    beginAction();
    try {
      const next = await ipcInvokeOrThrow<HostStatus>('companion_configure', {
        address: enabled ? address : null,
      });
      applyStatus(next, true);
    } catch (reason) {
      error = String(reason);
    } finally {
      busy = false;
    }
  }

  async function pair() {
    beginAction();
    copied = false;
    try {
      const result = await ipcInvokeOrThrow<PairingCode>(
        'companion_pair_code',
      );
      if (!result) return;
      pairing = result;
      clearTimeout(expiry);
      expiry = setTimeout(() => { pairing = null; }, result.expiresInSeconds * 1000);
    } catch (reason) {
      error = String(reason);
    } finally {
      busy = false;
    }
  }

  async function allowLibrarySync(allowed: boolean) {
    beginAction();
    try {
      applyStatus(await ipcInvokeOrThrow<HostStatus>('companion_allow_library_sync', { allowed }));
    } catch (reason) {
      error = String(reason);
    } finally {
      busy = false;
    }
  }

  async function allowFirewall() {
    beginAction();
    try {
      await ipcInvokeOrThrow('companion_allow_firewall');
      firewallAllowed = true;
    } catch (reason) {
      error = String(reason);
    } finally {
      busy = false;
    }
  }

  async function copy() {
    try {
      if (!pairing) return;
      await navigator.clipboard.writeText(pairing.code);
      copied = true;
    } catch {
      error = 'Select the code and copy it manually.';
    }
  }

  async function revoke() {
    beginAction();
    try {
      applyStatus(await ipcInvokeOrThrow<HostStatus>('companion_revoke'), true);
    } catch (reason) {
      error = String(reason);
    } finally {
      busy = false;
    }
  }
</script>

<div class="space-y-3">
  <div class="flex items-center justify-between gap-3">
    <div>
      <div class="text-[13.5px] font-semibold">Allow LAN remote control</div>
      <div class="text-[12px] text-[var(--lw-text-secondary)]">
        Play music on this computer and control it from LastWave on your phone.
      </div>
    </div>
    <Switch
      label="Allow LAN remote control"
      checked={!!(status?.listening || status?.preferredAddress)}
      disabled={busy || !status || (!address && !status.listening && !status.preferredAddress)}
      onchange={configure}
    />
  </div>
  {#if status?.preferredAddress && !status.listening}
    <p class="text-[12px] text-[var(--lw-text-secondary)]">
      Waiting for the network of {status.preferredAddress}. The remote reconnects by itself. To use another network, turn it off and choose another address.
    </p>
  {/if}
  {#if status?.listening}
    <div class="text-[12px] text-[var(--lw-text-secondary)]">
      Listening on {status.listening} · {status.paired ? 'Phone paired' : 'No phone paired'}
    </div>
    <div class="flex items-center justify-between gap-3">
      <div>
        <div class="text-[13.5px] font-semibold">Allow library sync</div>
        <div class="text-[12px] text-[var(--lw-text-secondary)]">
          Let the paired phone merge playlists, liked songs, and listening history.
        </div>
      </div>
      <Switch label="Allow library sync" checked={status.librarySyncEnabled} disabled={busy} onchange={allowLibrarySync} />
    </div>
    {#if volumeOutputs.length}
      <div class="flex items-center justify-between gap-3">
        <div>
          <label class="text-[13.5px] font-semibold" for="companion-volume-output">Phone volume controls</label>
          <div class="text-[12px] text-[var(--lw-text-secondary)]">
            Choose an audio output, such as a Sonar or PipeWire channel, to change its system volume instead of LastWave's.
          </div>
        </div>
        <select class="companion-input min-w-0 max-w-[45%]" id="companion-volume-output"
          bind:value={volumeOutput} onchange={chooseVolumeOutput}>
          <option value="">LastWave volume</option>
          {#each volumeOutputs as [id, name] (id)}
            <option value={id}>{name}</option>
          {/each}
        </select>
      </div>
    {/if}
    <div class="flex flex-wrap gap-2">
      <button class="companion-button" disabled={busy} onclick={pair}>
        {status.paired ? 'Show replacement QR code' : 'Show pairing QR code'}
      </button>
      {#if status.paired || pairing}
        <button class="companion-button" disabled={busy} onclick={revoke}>Revoke pairing</button>
      {/if}
    </div>
    <p class="text-[12px] text-[var(--lw-text-secondary)]">
      Phone can't connect? Use the same Wi-Fi without a VPN{#if status.canAllowFirewall}, and let LastWave through Windows Firewall{/if}. If this computer's address changed, pair the phone again.
    </p>
    {#if status.canAllowFirewall}
      <button class="companion-button" disabled={busy || firewallAllowed} onclick={allowFirewall}>
        {firewallAllowed ? 'Allowed in Windows Firewall' : 'Allow in Windows Firewall'}
      </button>
    {/if}
    {#if pairing}
      <p class="text-[12px]">
        On Android, open Settings → Desktop remote → Scan QR code. The code expires in two minutes.
      </p>
      <div role="img" aria-label="One-time LastWave pairing QR code">
        <canvas bind:this={canvas} aria-hidden="true"></canvas>
      </div>
      <details class="text-[12px]">
        <summary class="cursor-pointer">Enter the code manually</summary>
        <div class="mt-2 flex gap-2">
          <input class="companion-input min-w-0 flex-1" aria-label="Manual pairing code" value={pairing.code} readonly
            onfocus={(event) => event.currentTarget.select()} />
          <button class="companion-button" onclick={copy}>{copied ? 'Copied' : 'Copy'}</button>
        </div>
      </details>
    {/if}
  {:else if status?.addresses.length && !status.preferredAddress}
    <label class="block text-[12px]" for="companion-bind-address">Network address</label>
    <select class="companion-input" id="companion-bind-address" bind:value={address} disabled={busy}>
      {#each status.addresses as option (option.ip)}
        <option value={option.ip}>{option.ip} · {option.name}{option.recommended ? ' (recommended)' : ''}</option>
      {/each}
    </select>
  {:else if status && !status.preferredAddress}
    <p class="text-[12px] text-[var(--lw-text-secondary)]">Connect this computer to a private IPv4 network to enable the remote.</p>
  {/if}
  {#if status?.paired && !status.listening}
    <button class="companion-button" disabled={busy} onclick={revoke}>Revoke pairing</button>
  {/if}
  {#if error}<p class="text-[12px]" role="alert">{error}</p>{/if}
</div>

<style>
  .companion-button, .companion-input {
    border: 1px solid var(--lw-outline-soft);
    border-radius: 8px;
    padding: 6px 10px;
    background: var(--lw-surface-raised);
    color: inherit;
    font-size: 12px;
  }

  canvas {
    display: block;
    width: 240px;
    max-width: 100%;
    aspect-ratio: 1;
    image-rendering: pixelated;
  }

  .companion-button:enabled { cursor: pointer; }
  .companion-button:disabled { opacity: 0.5; }
</style>
