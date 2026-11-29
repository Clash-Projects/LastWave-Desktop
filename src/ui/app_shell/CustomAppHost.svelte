<script lang="ts">
  import type { CustomAppRouteSlot, OverrideViewSlot } from '$src/lib/plugins/types';
  import { uiSlots } from '$src/lib/plugins/uiSlots.svelte';
  import { featuresStore } from '$src/state/features.svelte';

  interface Props {
    app: CustomAppRouteSlot | OverrideViewSlot;
  }

  let { app }: Props = $props();
  let hostEl = $state<HTMLDivElement | null>(null);

  $effect(() => {
    if (!hostEl) return;
    const el = hostEl;
    el.innerHTML = '';
    let cleanup: void | (() => void);
    try {
      cleanup = app.mount(el);
    } catch (err) {
      console.error('[LastWave] Plugin view mount error:', app.pluginId, err);
      el.innerHTML = '';
      // A broken override (player bar, now playing, title bar, rail) would leave the app unusable:
      // drop that plugin's slots so the native views render again.
      queueMicrotask(() => uiSlots.clearForPlugin(app.pluginId));
      featuresStore.showToast(
        {
          title: 'Plugin view failed',
          subtitle: 'Restored the built-in view. Reload to retry the theme.',
          severity: 'warning',
          // Reloads only the webview; playback lives in the Rust backend and keeps going.
          actionLabel: 'Reload interface',
          onAction: () => window.location.reload(),
        },
        10000
      );
    }
    return () => {
      try {
        if (typeof cleanup === 'function') cleanup();
      } catch {
        // Ignore plugin view teardown errors.
      }
      el.innerHTML = '';
    };
  });
</script>

<div data-lw="custom-app-view" bind:this={hostEl} class="h-full w-full"></div>
