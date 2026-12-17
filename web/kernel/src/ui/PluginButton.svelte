<!-- A sandboxed plugin's declarative composer or status bar button (07-ui-plugins; ADR
     0039): its icon in the text color, optional text, and what it opens. -->
<script lang="ts">
  import type { PanelButton } from '@kumikit/ui-sdk';

  import type { Kernel } from '../app.svelte';
  import { pressPanelButton, type ButtonScope } from './panel-button';
  import { iconId } from './plugin-icons';

  let {
    kernel,
    plugin,
    button,
    scope,
    variant,
  }: { kernel: Kernel; plugin: string; button: PanelButton; scope?: ButtonScope; variant: 'composer' | 'statusbar' } = $props();

  let el: HTMLButtonElement | undefined = $state();
  let expanded = $state(false);
  let liveText = $state<string | undefined>(undefined);
  let liveTooltip = $state<string | undefined>(undefined);
  const icon = $derived(button.icon ? iconId(kernel.platform.pluginUrl(plugin, button.icon)) : undefined);
  const opensOverlay = $derived(button.opens.in !== 'tab');
  const displayText = $derived(liveText ?? button.text);
  const displayTooltip = $derived(liveTooltip ?? button.tooltip ?? button.title);

  $effect(() => {
    liveText = undefined;
    liveTooltip = undefined;
    const spec = button.topic;
    if (!spec) return;
    const conn = scope?.connection ? kernel.connectionFor(scope.connection) : kernel.connection;
    if (!conn) return;
    const ws = scope?.workspace ?? kernel.activeTab?.workspace;
    if (spec.scope === 'workspace' && !ws) return;
    const base = 'contract' in spec ? `contract:${spec.contract}/${spec.name}` : `plugin:${spec.plugin}/${spec.name}`;
    const topic = spec.scope === 'workspace' ? `${base}/${ws}` : base;
    return conn.subscribe(topic, 0, (e) => {
      if (e.kind !== 'bus.message' && e.kind !== 'plugin.topic') return;
      const d = e.data.data as { text?: unknown; tooltip?: unknown } | null | undefined;
      if (typeof d?.text === 'string') liveText = d.text.slice(0, 40);
      if (typeof d?.tooltip === 'string') liveTooltip = d.tooltip.slice(0, 200);
    });
  });

  function press() {
    if (!el) return;
    const h = pressPanelButton(kernel, plugin, button, el, scope);
    if (!h) return;
    expanded = true;
    void h.closed.then(() => (expanded = false));
  }
</script>

<button
  bind:this={el}
  type="button"
  class="kk-plugin-btn {variant}"
  class:active={expanded}
  aria-label={displayText || !icon ? undefined : button.title}
  aria-haspopup={opensOverlay ? 'dialog' : undefined}
  aria-expanded={opensOverlay ? expanded : undefined}
  title={displayTooltip}
  data-plugin-button={`${plugin}/${button.id}`}
  onclick={press}
>
  {#if icon}<span class="icon" data-kk-icon={icon} aria-hidden="true"></span>{/if}
  {#if displayText}
    <span>{displayText}</span><span class="kk-sr-only">{` (${button.title})`}</span>
  {:else if !icon}
    <span>{button.title}</span>
  {/if}
</button>

<style>
  .kk-plugin-btn {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    border: 0;
    border-radius: var(--kk-radius-small, 0);
    background: transparent;
    color: var(--kk-text-secondary, CanvasText);
    font: inherit;
    cursor: pointer;
  }
  .kk-plugin-btn:hover,
  .kk-plugin-btn.active {
    background: var(--kk-surface-hover, ButtonFace);
    color: var(--kk-text-primary, CanvasText);
  }
  .kk-plugin-btn:focus-visible {
    outline: 2px solid var(--kk-focus, Highlight);
    outline-offset: 1px;
  }
  .statusbar {
    height: 20px;
    padding: 0 6px;
    font-size: var(--kk-font-size-small, small);
  }
  .composer {
    min-width: 30px;
    height: 30px;
    justify-content: center;
    padding: 0 6px;
  }
  .icon {
    display: inline-block;
    width: 14px;
    height: 14px;
    background: currentColor;
    flex: none;
  }
</style>
