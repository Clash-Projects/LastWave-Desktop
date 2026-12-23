import { router } from '$src/app/router.svelte';
import { windowState } from '$src/app/window.svelte';
import { setUiScale, stepUiScale } from '$src/features/settings/uiScale.svelte';
import { featuresStore } from '$src/state/features.svelte';
import { playerStore } from '$src/state/player.svelte';
import { selectionScope, trackClipboard } from '$src/state/trackClipboard.svelte';
import { immersiveState } from '$src/ui/now_playing/immersive.svelte';
import { resolveHotkeyCommand } from './hotkeyActions';
import {
  canConsumeHorizontalScroll,
  createSwipeNavigator,
  type HorizontalScrollBox,
} from './swipeNavigation';

export function attachWaveHotkeys(): () => void {
  const swipeNavigator = createSwipeNavigator();
  const handleEscape = (): boolean => {
    if (windowState.activeRightPanel !== 'none') {
      windowState.closeRightPanel();
      return true;
    }
    if (immersiveState.isImmersive) {
      void immersiveState.setImmersive(false);
      return true;
    }
    if (windowState.isFullscreen) {
      void windowState.toggleFullscreen();
      return true;
    }
    if (router.path === '/now-playing') {
      router.back();
      return true;
    }
    return false;
  };

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.isComposing || e.keyCode === 229) return;
    const target = e.target instanceof HTMLElement ? e.target : null;
    const isTyping = Boolean(
      target && (target.matches('input, textarea, select') || target.isContentEditable),
    );
    const hasModalOpen = Boolean(
      typeof document !== 'undefined'
      && document.querySelector('dialog[open], [popover]:popover-open'),
    );

    const hasTextSelection = Boolean(
      typeof window !== 'undefined' && window.getSelection()?.toString().trim(),
    );

    const cmd = resolveHotkeyCommand(e, {
      isTyping,
      hasTrack: Boolean(playerStore.currentTrack),
      hasModalOpen,
      hasTextSelection,
    });
    if (!cmd) return;

    switch (cmd.type) {
      case 'toggleCommandPalette':
        e.preventDefault();
        windowState.commandPaletteOpen = !windowState.commandPaletteOpen;
        break;
      case 'focusSearch': {
        e.preventDefault();
        const input = document.querySelector<HTMLInputElement>('[data-lw="title-search"]');
        if (input) {
          input.focus();
          input.select();
        } else {
          router.navigate('/search');
        }
        break;
      }
      case 'zoomIn':
        e.preventDefault();
        stepUiScale(1);
        break;
      case 'zoomOut':
        e.preventDefault();
        stepUiScale(-1);
        break;
      case 'resetZoom':
        e.preventDefault();
        setUiScale(1.0);
        break;
      case 'togglePlay':
        e.preventDefault();
        if (!document.documentElement.hasAttribute('data-keyboard-focus')) {
          const active = document.activeElement;
          if (active instanceof HTMLElement && active.matches('button, [role="button"], a, summary')) {
            active.blur();
          }
        }
        playerStore.togglePlay();
        break;
      case 'next':
        e.preventDefault();
        playerStore.next();
        break;
      case 'previous':
        e.preventDefault();
        playerStore.previous();
        break;
      case 'toggleFullscreen':
        e.preventDefault();
        if (router.path !== '/now-playing') {
          router.navigate('/now-playing');
          void immersiveState.setImmersive(true);
        } else {
          immersiveState.toggleImmersive();
        }
        break;
      case 'escape':
        if (handleEscape()) e.preventDefault();
        break;
      case 'historyForward':
        router.forward();
        break;
      case 'historyBack':
        router.back();
        break;
      case 'seekBy':
        playerStore.seek(playerStore.positionSec + cmd.seconds);
        break;
      case 'toggleMute':
        playerStore.toggleMute();
        break;
      case 'toggleQueue':
        windowState.toggleRightPanel('queue');
        break;
      case 'selectAll': {
        const scope = selectionScope.resolveActiveScope('selectAll');
        if (scope?.selectAll?.()) {
          e.preventDefault();
        }
        break;
      }
      case 'copySelection': {
        const scope = selectionScope.resolveActiveScope('copy');
        const tracks = scope?.getSelectedTracks?.() ?? [];
        if (tracks.length > 0) {
          e.preventDefault();
          trackClipboard.copy(tracks);
        }
        break;
      }
      case 'pasteSelection': {
        if (!trackClipboard.hasTracks) break;
        const scope = selectionScope.resolveActiveScope('paste');
        if (scope?.onPaste) {
          e.preventDefault();
          void scope.onPaste(trackClipboard.tracks);
        } else if (selectionScope.resolveActiveScope()) {
          e.preventDefault();
          featuresStore.showToast({
            title: "Can't paste here",
            subtitle: 'Open a playlist, Liked Songs, or the Queue to paste copied tracks.',
            severity: 'info',
          });
        }
        break;
      }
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

  const onPointerDownCapture = () => {
    document.documentElement.removeAttribute('data-keyboard-focus');
  };

  const onKeyDownCapture = (e: KeyboardEvent) => {
    if (e.key === 'Tab') {
      document.documentElement.setAttribute('data-keyboard-focus', 'true');
    }
  };

  const onClickBlur = (e: MouseEvent) => {
    if (e.detail <= 0) return;
    const active = document.activeElement;
    if (active instanceof HTMLElement && active.matches('button, [role="button"], a, summary')) {
      active.blur();
    }
  };

  const onWheel = (e: WheelEvent) => {
    const target = e.target instanceof HTMLElement ? e.target : null;
    if (target && (target.matches('input, textarea, select') || target.isContentEditable)) {
      swipeNavigator.reset();
      return;
    }
    if (
      typeof document !== 'undefined'
      && document.querySelector('dialog[open], [popover]:popover-open')
    ) {
      swipeNavigator.reset();
      return;
    }
    if (
      e.deltaX !== 0
      && typeof e.composedPath === 'function'
      && typeof getComputedStyle === 'function'
      && typeof Element !== 'undefined'
    ) {
      const boxes: HorizontalScrollBox[] = [];
      for (const el of e.composedPath()) {
        if (!(el instanceof Element)) continue;
        const style = getComputedStyle(el);
        boxes.push({
          scrollWidth: el.scrollWidth,
          clientWidth: el.clientWidth,
          scrollLeft: el.scrollLeft,
          overflowX: style.overflowX,
          overscrollBehaviorX: style.overscrollBehaviorX,
        });
      }
      if (canConsumeHorizontalScroll(boxes, e.deltaX)) {
        swipeNavigator.reset();
        return;
      }
    }
    const direction = swipeNavigator.feed(e, performance.now());
    if (direction === 'back') {
      router.back();
    } else if (direction === 'forward') {
      router.forward();
    }
  };

  window.addEventListener('pointerdown', onPointerDownCapture, true);
  window.addEventListener('keydown', onKeyDownCapture, true);
  window.addEventListener('click', onClickBlur);
  window.addEventListener('keydown', onKeyDown);
  window.addEventListener('mousedown', onMouseDown);
  window.addEventListener('mouseup', onMouseUp);
  window.addEventListener('wheel', onWheel, { passive: true });
  return () => {
    window.removeEventListener('pointerdown', onPointerDownCapture, true);
    window.removeEventListener('keydown', onKeyDownCapture, true);
    window.removeEventListener('click', onClickBlur);
    window.removeEventListener('keydown', onKeyDown);
    window.removeEventListener('mousedown', onMouseDown);
    window.removeEventListener('mouseup', onMouseUp);
    window.removeEventListener('wheel', onWheel);
  };
}
