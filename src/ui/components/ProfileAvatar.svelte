<script lang="ts">
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';

  let { src, initial = '' }: { src: string; initial?: string } = $props();
  let loadedSrc = $state('');

  $effect(() => {
    const url = src.trim();
    loadedSrc = '';
    if (!url) return;

    let disposed = false;
    let attempts = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let pending: HTMLImageElement | undefined;

    function load() {
      clearTimeout(timer);
      attempts += 1;
      const image = new Image();
      pending = image;
      image.referrerPolicy = 'no-referrer';
      image.onload = () => {
        if (!disposed && pending === image) loadedSrc = url;
      };
      image.onerror = () => {
        if (!disposed && pending === image && attempts < 4) {
          timer = setTimeout(load, 1000 * 2 ** (attempts - 1));
        }
      };
      image.src = url;
    }

    // Recover after connectivity returns or the user returns to the app.
    function recover() {
      if (disposed || pending?.naturalWidth) return;
      attempts = 0;
      load();
    }

    load();
    window.addEventListener('online', recover);
    window.addEventListener('focus', recover);
    return () => {
      disposed = true;
      clearTimeout(timer);
      if (pending) {
        pending.onload = null;
        pending.onerror = null;
      }
      window.removeEventListener('online', recover);
      window.removeEventListener('focus', recover);
    };
  });
</script>

{#if loadedSrc}
  <img src={loadedSrc} referrerpolicy="no-referrer" alt="" class="h-full w-full object-cover" onerror={() => (loadedSrc = '')} />
{:else if initial}
  {initial}
{:else}
  <WaveIcon name="contact" size={13} class="text-[var(--lw-text-secondary)]" />
{/if}
