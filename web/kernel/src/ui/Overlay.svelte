<!-- A plugin's popover or dialog, hosted by the UI kernel (07-ui-plugins; ADR 0039). The
     UI kernel owns the surface, focus, Escape, outside clicks and motion; the plugin's
     content mounts inside. Opened through `overlay.ts`. -->
<script lang="ts">
  import { isComposing, type Mountable, type OverlayProps } from '@kumikit/ui-sdk';
  import { onMount, untrack } from 'svelte';

  import type { SlotRegistry } from '../slots/registry.svelte';
  import { trapFocus } from './dialog';
  import Icon from './Icon.svelte';
  import SlotHost from './SlotHost.svelte';

  let {
    kind,
    plugin,
    content,
    slots,
    label,
    anchor,
    placement = 'above',
    size = 'medium',
    onclose,
  }: {
    kind: 'popover' | 'dialog';
    plugin: string;
    content: Mountable<OverlayProps>;
    slots: SlotRegistry;
    label: string;
    anchor?: HTMLElement;
    placement?: 'above' | 'below';
    size?: 'small' | 'medium' | 'large';
    onclose: () => void;
  } = $props();

  let root: HTMLElement | undefined = $state();
  const id = `kk-ov-${Math.random().toString(36).slice(2, 8)}`;
  // Built once: a new object would remount the content.
  const contentProps: OverlayProps = { close: () => untrack(() => onclose)() };

  function onKey(e: KeyboardEvent) {
    if (isComposing(e) || e.key !== 'Escape') return;
    e.preventDefault();
    e.stopPropagation();
    onclose();
  }

  function onWindowPointerDown(e: PointerEvent) {
    if (kind !== 'popover' || !root) return;
    const t = e.target as Node | null;
    if (t && (root.contains(t) || anchor?.contains(t))) return;
    onclose();
  }

  // Popovers sit above the anchor (or below when there is no room), aligned to its start
  // edge and kept on screen, through a constructed stylesheet (CSP `style-src 'self'`).
  let sheet: CSSStyleSheet | undefined;
  function place() {
    if (kind !== 'popover' || !anchor || !root || typeof CSSStyleSheet !== 'function') return;
    const doc = root.ownerDocument;
    if (!('adoptedStyleSheets' in doc)) return;
    const r = anchor.getBoundingClientRect();
    const vw = doc.defaultView?.innerWidth ?? 1024;
    const vh = doc.defaultView?.innerHeight ?? 768;
    const w = root.offsetWidth || 320;
    const h = root.offsetHeight || 240;
    const left = Math.round(Math.max(8, Math.min(r.left, vw - w - 8)));
    const roomAbove = r.top - 8;
    const roomBelow = vh - r.bottom - 8;
    const above = placement === 'above' ? roomAbove >= h || roomAbove >= roomBelow : !(roomBelow >= h || roomBelow >= roomAbove);
    const rule = above
      ? `bottom: ${Math.round(vh - r.top + 6)}px; max-height: ${Math.max(80, Math.round(roomAbove - 6))}px;`
      : `top: ${Math.round(r.bottom + 6)}px; max-height: ${Math.max(80, Math.round(roomBelow - 6))}px;`;
    if (!sheet) {
      sheet = new CSSStyleSheet();
      doc.adoptedStyleSheets = [...doc.adoptedStyleSheets, sheet];
    }
    sheet.replaceSync(`[data-overlay="${id}"] { left: ${left}px; ${rule} }`);
  }

  onMount(() => {
    place();
    return () => {
      const doc = root?.ownerDocument;
      if (sheet && doc) doc.adoptedStyleSheets = doc.adoptedStyleSheets.filter((s) => s !== sheet);
    };
  });
</script>

<svelte:window onpointerdown={onWindowPointerDown} onresize={place} />

{#if kind === 'dialog'}
  <div class="scrim" role="presentation" onclick={onclose}></div>
{/if}
<div
  bind:this={root}
  class="kk-overlay {kind} {size}"
  data-overlay={id}
  data-plugin={plugin}
  role="dialog"
  aria-modal={kind === 'dialog' ? 'true' : undefined}
  aria-label={kind === 'popover' ? label : undefined}
  aria-labelledby={kind === 'dialog' ? `${id}-title` : undefined}
  tabindex="-1"
  onkeydown={onKey}
  use:trapFocus={{ restore: false }}
>
  {#if kind === 'dialog'}
    <header>
      <h2 id={`${id}-title`}>{label}</h2>
      <button type="button" class="kk-icon-btn" aria-label="Close" title="Close (Escape)" onclick={onclose}>
        <Icon name="x" size={12} />
      </button>
    </header>
  {/if}
  <div class="body">
    <SlotHost {plugin} contribution={content} props={contentProps} {slots} />
  </div>
</div>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 45;
    background: var(--kk-surface-overlay, Canvas);
    opacity: var(--kk-overlay-opacity, 0.6);
  }
  .kk-overlay {
    position: fixed;
    display: flex;
    flex-direction: column;
    border: 1px solid var(--kk-border-subtle, CanvasText);
    border-radius: var(--kk-radius-large, 0);
    background: var(--kk-surface-raised, Canvas);
    color: var(--kk-text-primary, CanvasText);
    box-shadow: var(--kk-shadow-popover, none);
    font-size: var(--kk-font-size-base, medium);
    overflow: hidden;
    animation: kk-overlay-in var(--kk-motion-duration-short, 0ms) var(--kk-motion-ease-out, ease-out);
  }
  .kk-overlay:focus {
    outline: none;
  }
  .popover {
    z-index: 48;
    max-width: calc(100vw - 16px);
  }
  .dialog {
    z-index: 46;
    top: 12vh;
    left: 50%;
    max-height: 76vh;
    transform: translateX(-50%);
    border-color: var(--kk-border-strong, CanvasText);
    box-shadow: var(--kk-shadow-overlay, none);
  }
  .dialog.small {
    width: min(400px, 92vw);
  }
  .dialog.medium {
    width: min(600px, 92vw);
  }
  .dialog.large {
    width: min(900px, 94vw);
  }
  header {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 12px 12px 8px 16px;
    flex: none;
  }
  h2 {
    flex: 1;
    margin: 0;
    font-size: var(--kk-font-size-large, large);
  }
  .body {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-height: 0;
    overflow: auto;
  }
  @keyframes kk-overlay-in {
    from {
      opacity: 0;
    }
    to {
      opacity: 1;
    }
  }
</style>
