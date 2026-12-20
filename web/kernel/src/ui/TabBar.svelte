<!-- Thin Zed-style per-pane tab bar: workspace and view tabs with compact close
     buttons, IntelliJ-style overflow dropdown (reusing ContextMenu so no scrollbar covers
     titles), pointer drag-and-drop reordering/splitting, preview-tab pinning on
     double-click, and pane-level split/close controls when split. -->
<script module lang="ts">
  const CONN_TEXT: Record<string, string> = {
    mismatch: 'different version',
    unauthorized: 'needs pairing',
    certificate_changed: 'certificate changed',
  };
  const STATUS_TEXT: Record<string, string> = { attention: 'needs attention' };
</script>

<script lang="ts">
  import { untrack } from 'svelte';

  import type { Kernel } from '../app.svelte';
  import { clampTabIndex, isViewTab, tabKey, type LayoutLeaf } from '../layout/layout';
  import type { TabSpec } from '../settings/settings.svelte';
  import ContextMenu, { type ContextMenuItem } from './ContextMenu.svelte';
  import Icon from './Icon.svelte';
  import { moveItems } from './placements';

  let { kernel, pane }: { kernel: Kernel; pane?: LayoutLeaf } = $props();

  const target = $derived(pane ?? kernel.activePane);
  const isFocused = $derived(target.id === kernel.activePaneId);
  const isSplit = $derived(kernel.paneCount > 1);
  const tabs = $derived(target.tabs);
  const activeIdx = $derived(clampTabIndex(tabs, target.activeTab));

  const name = (tab: TabSpec) =>
    isViewTab(tab)
      ? kernel.viewTitle(tab)
      : (kernel.connectionFor(tab.connection)?.workspaces.find((w) => w.id === tab.workspace)?.name ?? tab.workspace);
  const viewState = (tab: TabSpec) => (isViewTab(tab) ? kernel.viewState[tab.key] : undefined);
  const coreState = (tab: TabSpec) => {
    const c = kernel.connectionFor(tab.connection);
    return !c ? 'removed' : c.status === 'ready' ? undefined : (CONN_TEXT[c.status] ?? c.status);
  };
  const core = (tab: TabSpec) =>
    kernel.connections.length > 1 ? (kernel.connectionFor(tab.connection)?.label ?? tab.connection) : undefined;

  let stripEl: HTMLElement | undefined = $state();
  let stripWidth = $state(0);
  let measureTick = $state(0);
  const widths = new Map<string, number>();
  let menu = $state<
    | { kind: 'tab'; x: number; y: number; key: string; index: number; contribution?: string }
    | { kind: 'overflow'; x: number; y: number }
    | undefined
  >();

  $effect(() => {
    const el = stripEl;
    void tabs;
    if (!el) return;
    const sync = () => {
      if (el.clientWidth > 0 && el.clientWidth !== stripWidth) stripWidth = el.clientWidth;
      let changed = false;
      for (const node of el.querySelectorAll<HTMLElement>('[data-dtk]')) {
        const k = node.dataset.dtk;
        const w = Math.ceil(node.getBoundingClientRect().width);
        if (k && w > 0 && Math.abs((widths.get(k) ?? 0) - w) > 1) {
          widths.set(k, w);
          changed = true;
        }
      }
      if (changed) measureTick++;
    };
    sync();
    if (typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(sync);
    ro.observe(el);
    return () => ro.disconnect();
  });

  const visibleCount = $derived.by(() => {
    void measureTick;
    if (tabs.length <= 1 || stripWidth <= 0) return tabs.length;
    const ws = tabs.map((t) => widths.get(tabKey(t)) ?? Math.max(76, Math.min(240, Math.round(name(t).length * 7.2 + 44))));
    if (ws.reduce((a, b) => a + b, 0) <= stripWidth) return tabs.length;
    const budget = Math.max(0, stripWidth - 44);
    let used = 0;
    let count = 0;
    for (const w of ws) {
      if (count > 0 && used + w > budget) break;
      used += w;
      count++;
    }
    return Math.max(1, count);
  });

  const visibleTabs = $derived(tabs.slice(0, visibleCount));
  const hiddenTabs = $derived(tabs.slice(visibleCount));

  $effect(() => {
    if (hiddenTabs.length > 0 && activeIdx >= visibleCount) {
      const t = tabs[activeIdx];
      if (t) untrack(() => kernel.reorderTabInPane(target.id, tabKey(t), Math.max(0, visibleCount - 1), true));
    }
  });

  const menuItems = $derived.by((): ContextMenuItem[] => {
    const m = menu;
    if (!m) return [];
    if (m.kind === 'overflow') {
      const slot = Math.max(0, visibleCount - 1);
      return hiddenTabs.map((t) => ({
        id: tabKey(t),
        label: name(t),
        onSelect: () => kernel.reorderTabInPane(target.id, tabKey(t), slot, true),
      }));
    }
    return [
      { id: 'close', label: 'Close tab', icon: 'x', onSelect: () => kernel.closeTab(m.index, target.id) },
      { id: 'close-others', label: 'Close other tabs', disabled: tabs.length < 2, onSelect: () => kernel.closeOtherTabs(m.key, target.id) },
      { id: 'split-right', label: 'Move to a new split on the right', icon: 'split-h', disabled: tabs.length < 2, onSelect: () => kernel.moveTabToSplit(m.key, target.id, 'horizontal') },
      { id: 'split-down', label: 'Move to a new split below', icon: 'split-v', disabled: tabs.length < 2, onSelect: () => kernel.moveTabToSplit(m.key, target.id, 'vertical') },
      ...(m.contribution ? moveItems(kernel, m.contribution) : []),
    ];
  });

  function onKey(e: KeyboardEvent, i: number) {
    const n = tabs.length;
    if (n === 0) return;
    if (e.key === 'ArrowRight') kernel.selectTab((i + 1) % n, target.id);
    else if (e.key === 'ArrowLeft') kernel.selectTab((i - 1 + n) % n, target.id);
    else return;
    e.preventDefault();
  }

  const drag = $derived(kernel.tabDrag.active);
  const dropInsertIndex = $derived(
    drag?.allowed && drag.target?.kind === 'tabbar' && drag.target.paneId === target.id ? drag.target.insertIndex : undefined,
  );
  const draggingKey = $derived(
    drag && drag.source.kind === 'tab' && drag.source.paneId === target.id ? drag.source.key : undefined,
  );
</script>

{#if tabs.length > 0 || isSplit}
  <div class="tabbar" data-dtb={target.id}>
    <nav class="tabs" bind:this={stripEl} aria-label={isFocused ? 'Open workspaces' : `Open workspaces (${target.id})`}>
      {#each visibleTabs as tab, i (tabKey(tab))}
        {@const key = tabKey(tab)}
        {@const active = i === activeIdx && kernel.main.kind === 'tab' && isFocused}
        {@const selected = i === activeIdx}
        {@const st = coreState(tab)}
        {@const label = core(tab)}
        {@const vs = viewState(tab)}
        {@const isPreview = isViewTab(tab) && tab.preview === true}
        <!-- svelte-ignore a11y_no_static_element_interactions -->
        <div
          class="tab"
          class:active
          class:selected
          class:preview={isPreview}
          class:dragging={draggingKey === key}
          class:drop-before={dropInsertIndex === i}
          class:drop-after={dropInsertIndex === i + 1 && i === visibleTabs.length - 1}
          data-core={tab.connection}
          data-view-tab={isViewTab(tab) ? tab.key : undefined}
          data-dtk={key}
          data-dti={i}
          onpointerdown={(e) => kernel.tabDrag.begin(e, { kind: 'tab', paneId: target.id, key }, name(tab))}
          ondblclick={() => {
            if (isPreview && isViewTab(tab)) kernel.pinViewTab(tab.key);
          }}
          oncontextmenu={(e) => {
            e.preventDefault();
            menu = { kind: 'tab', x: e.clientX, y: e.clientY, key, index: i, ...(isViewTab(tab) ? { contribution: `${tab.plugin}/${tab.view}` } : {}) };
          }}
          onauxclick={(e) => {
            if (e.button === 1) {
              e.preventDefault();
              kernel.closeTab(i, target.id);
            }
          }}
        >
          <button
            type="button"
            class="tab-btn"
            aria-current={active ? 'page' : undefined}
            title={name(tab)}
            onclick={() => kernel.selectTab(i, target.id)}
            onkeydown={(e) => onKey(e, i)}
          >
            {#if vs?.status && vs.status !== 'idle'}<span class="kk-status {vs.status}" aria-hidden="true"></span>{/if}
            {#if label}<span class="core">{label} ·</span>{/if}
            {name(tab)}
            {#if vs?.status && vs.status !== 'idle'}<span class="kk-sr-only">({STATUS_TEXT[vs.status] ?? vs.status})</span>{/if}
            {#if vs?.dirty}<span class="dirty" aria-hidden="true">●</span><span class="kk-sr-only">(unsaved changes)</span>{/if}
            {#if st}<span class="state" data-state={st}>({st})</span>{/if}
          </button>
          <button
            type="button"
            class="close"
            aria-label={`Close ${name(tab)}`}
            title={`Close ${name(tab)}`}
            onclick={() => kernel.closeTab(i, target.id)}
          >
            <Icon name="x" size={11} />
          </button>
        </div>
      {/each}
    </nav>

    {#if hiddenTabs.length > 0}
      <div class="overflow-wrap">
        <button
          type="button"
          class="overflow-btn"
          class:active={menu?.kind === 'overflow'}
          aria-label={`Show ${hiddenTabs.length} more open tabs`}
          aria-haspopup="menu"
          aria-expanded={menu?.kind === 'overflow'}
          title={`${hiddenTabs.length} more open tabs`}
          onclick={(e) => {
            if (menu?.kind === 'overflow') {
              menu = undefined;
              return;
            }
            const r = e.currentTarget.getBoundingClientRect();
            menu = { kind: 'overflow', x: r.left, y: r.bottom + 2 };
          }}
        >
          <Icon name="chevron-down" size={11} />
          <span>{hiddenTabs.length}</span>
        </button>
      </div>
    {/if}

    {#if isSplit}
      <div class="pane-actions">
        <button type="button" class="kk-icon-btn" aria-label="Split this pane right" title="Split this pane right" onclick={() => kernel.splitPane('horizontal', target.id)}><Icon name="split-h" size={12} /></button>
        <button type="button" class="kk-icon-btn" aria-label="Split this pane down" title="Split this pane down" onclick={() => kernel.splitPane('vertical', target.id)}><Icon name="split-v" size={12} /></button>
        <button type="button" class="kk-icon-btn" aria-label="Close split pane" title="Close split pane" onclick={() => kernel.closePane(target.id)}><Icon name="x" size={12} /></button>
      </div>
    {/if}
  </div>
{/if}

{#if menu}
  <ContextMenu
    x={menu.x}
    y={menu.y}
    label={menu.kind === 'overflow' ? 'Hidden open tabs' : 'Tab actions'}
    items={menuItems}
    onClose={() => (menu = undefined)}
  />
{/if}

<style>
  .tabbar { display: flex; align-items: stretch; height: 30px; background: var(--kk-surface-frame, Canvas); border-bottom: 1px solid var(--kk-border-subtle, CanvasText); flex: none; }
  .tabs { display: flex; align-items: stretch; flex: 1; min-width: 0; overflow: hidden; }
  .tab { position: relative; display: flex; align-items: center; flex: none; border-right: 1px solid var(--kk-border-subtle, CanvasText); background: var(--kk-surface-frame, Canvas); color: var(--kk-text-secondary, CanvasText); font-size: var(--kk-font-size-small, small); user-select: none; }
  .tab:hover { background: var(--kk-surface-hover, Canvas); color: var(--kk-text-primary, CanvasText); }
  .tab.selected { background: var(--kk-surface-panel, Canvas); color: var(--kk-text-primary, CanvasText); }
  .tab.active { font-weight: var(--kk-font-weight-strong, bold); }
  .tab.preview .tab-btn { font-style: italic; }
  .tab.dragging { opacity: 0.45; }
  .tab.drop-before::before, .tab.drop-after::after { content: ''; position: absolute; top: 2px; bottom: 2px; width: 2px; background: var(--kk-accent, Highlight); pointer-events: none; }
  .tab.drop-before::before { left: 0; }
  .tab.drop-after::after { right: 0; }
  .tab-btn { display: inline-flex; align-items: center; gap: 5px; height: 100%; padding: 0 8px 0 10px; border: 0; background: transparent; cursor: pointer; white-space: nowrap; }
  .close { display: inline-flex; align-items: center; justify-content: center; width: 20px; height: 20px; margin-right: 4px; padding: 0; border: 0; border-radius: var(--kk-radius-small, 0); background: transparent; color: var(--kk-text-muted, GrayText); cursor: pointer; flex: none; }
  .close:hover { background: var(--kk-surface-hover, ButtonFace); color: var(--kk-text-primary, CanvasText); }
  .dirty { color: var(--kk-text-secondary, CanvasText); font-size: var(--kk-font-size-small, small); }
  .core, .state { color: var(--kk-text-secondary, CanvasText); font-weight: var(--kk-font-weight-normal, normal); }
  .overflow-wrap, .pane-actions { display: flex; align-items: center; gap: 1px; padding: 0 4px; border-left: 1px solid var(--kk-border-subtle, CanvasText); flex: none; }
  .overflow-btn { display: inline-flex; align-items: center; gap: 3px; height: 22px; padding: 0 6px; border: 0; border-radius: var(--kk-radius-small, 0); background: transparent; color: var(--kk-text-secondary, CanvasText); font-size: var(--kk-font-size-small, small); font-variant-numeric: tabular-nums; cursor: pointer; }
  .overflow-btn:hover, .overflow-btn.active { background: var(--kk-surface-hover, ButtonFace); color: var(--kk-text-primary, CanvasText); }
</style>
