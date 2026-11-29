import { router } from '$src/app/router.svelte';
import { windowState } from '$src/app/window.svelte';
import { setUiScale, stepUiScale } from '$src/features/settings/uiScale.svelte';
import { playerStore } from '$src/state/player.svelte';

export function attachWaveHotkeys(): () => void {
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.defaultPrevented) return;
    const target = e.target instanceof HTMLElement ? e.target : null;
    const isInput =
      target &&
      (target.matches('input, textarea, select') || target.isContentEditable);

    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
      e.preventDefault();
      windowState.commandPaletteOpen = !windowState.commandPaletteOpen;
      return;
    }

    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'f') {
      e.preventDefault();
      const input = document.querySelector<HTMLInputElement>('[data-lw="title-search"]');
      if (input) {
        input.focus();
        input.select();
      } else {
        router.navigate('/search');
      }
      return;
    }

    if ((e.ctrlKey || e.metaKey) && !e.altKey) {
      if (e.key === '+' || e.key === '=' || e.code === 'Equal' || e.code === 'NumpadAdd') {
        e.preventDefault();
        stepUiScale(1);
        return;
      }
      if (e.key === '-' || e.key === '_' || e.code === 'Minus' || e.code === 'NumpadSubtract') {
        e.preventDefault();
        stepUiScale(-1);
        return;
      }
      if (e.key === '0' || e.code === 'Digit0' || e.code === 'Numpad0') {
        e.preventDefault();
        setUiScale(1.0);
        return;
      }
    }

    if (isInput) return;

    if (e.code === 'Space') {
      e.preventDefault();
      if (playerStore.currentTrack) playerStore.togglePlay();
    } else if (e.key === 'ArrowRight' && e.altKey) {
      router.forward();
    } else if (e.key === 'ArrowLeft' && e.altKey) {
      router.back();
    } else if (e.key === 'ArrowRight') {
      playerStore.seek(playerStore.positionSec + 5);
    } else if (e.key === 'ArrowLeft') {
      playerStore.seek(playerStore.positionSec - 5);
    } else if (e.key.toLowerCase() === 'm') {
      playerStore.toggleMute();
    } else if (e.key.toLowerCase() === 'q') {
      windowState.toggleRightPanel('queue');
    }
  };

  const onMouseDown = (e: MouseEvent) => {
    if (e.button === 3 || e.button === 4) {
      e.preventDefault();
    }
  };

  const onMouseUp = (e: MouseEvent) => {
    if (e.button === 3) {
      e.preventDefault();
      router.back();
    } else if (e.button === 4) {
      e.preventDefault();
      router.forward();
    }
  };

  window.addEventListener('keydown', onKeyDown);
  window.addEventListener('mousedown', onMouseDown);
  window.addEventListener('mouseup', onMouseUp);
  return () => {
    window.removeEventListener('keydown', onKeyDown);
    window.removeEventListener('mousedown', onMouseDown);
    window.removeEventListener('mouseup', onMouseUp);
  };
}
