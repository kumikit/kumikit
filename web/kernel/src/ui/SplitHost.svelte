<!-- Recursive split-pane container: renders horizontal (side-by-side) and vertical
     (top-bottom) resizable splits with draggable dividers, keyboard resizing, directional
     tab drop-zone overlays, and nested attached view splits inside a `ThreadTab`. -->
<script lang="ts">
  import type { Kernel } from '../app.svelte';

  import {
    clampTabIndex,
    isThreadTab,
    isViewTab,
    tabKey,
    type AttachedNode,
    type LayoutLeaf,
    type LayoutNode,
    type SplitDirection,
  } from '../layout/layout';
  import type { ThreadTab } from '../settings/settings.svelte';
  import ContextMenu, { type ContextMenuItem } from './ContextMenu.svelte';
  import Icon from './Icon.svelte';
  import { moveItems } from './placements';
  import SplitHost from './SplitHost.svelte';
  import TabBar from './TabBar.svelte';
  import ThreadPane from './ThreadPane.svelte';
  import ViewPane from './ViewPane.svelte';

  let { kernel, node }: { kernel: Kernel; node: LayoutNode } = $props();

  let container: HTMLElement | undefined = $state();
  let dragging = $state(false);
  let menu = $state<
    | { kind: 'pane'; x: number; y: number; paneId: string }
    | { kind: 'attached'; x: number; y: number; paneId: string; ownerKey: string; key: string; contribution: string }
    | undefined
  >();

  // A view tab mounts the first time it is shown and stays mounted while another tab of
  // the pane is in front, so a terminal or a page does not reload on every tab switch.
  const shown = $state<Record<string, true>>({});
  const leafTabs = $derived(node.kind === 'leaf' ? node.tabs : []);
  const activeTab = $derived(node.kind === 'leaf' ? node.tabs[clampTabIndex(node.tabs, node.activeTab)] : undefined);
  const activeViewKey = $derived(isViewTab(activeTab) ? activeTab.key : undefined);
  const drag = $derived(kernel.tabDrag.active);
  const paneDrop = $derived.by(() => {
    if (node.kind !== 'leaf' || !drag?.target || drag.target.kind !== 'pane') return undefined;
    if (drag.target.paneId !== node.id || drag.target.subLeaf !== undefined) return undefined;
    return { zone: drag.target.zone, allowed: drag.allowed };
  });
  const subDrop = (paneId: string, subLeaf: string) => {
    const t = drag?.target;
    return drag && t?.kind === 'pane' && t.paneId === paneId && t.subLeaf === subLeaf ? { zone: t.zone, allowed: drag.allowed } : undefined;
  };
  $effect(() => {
    if (activeViewKey !== undefined && !shown[activeViewKey]) shown[activeViewKey] = true;
  });

  function onPaneContextMenu(e: MouseEvent, paneId: string) {
    if ((e.target as HTMLElement | null)?.closest('input,textarea,[contenteditable="true"],.view-slot,.attached-head')) return;
    e.preventDefault();
    kernel.focusPane(paneId);
    menu = { kind: 'pane', x: e.clientX, y: e.clientY, paneId };
  }

  const menuItems = $derived.by((): ContextMenuItem[] => {
    const m = menu;
    if (!m) return [];
    if (m.kind === 'attached') {
      return [
        {
          id: 'detach',
          label: 'Move to tab bar',
          icon: 'split-h',
          onSelect: () =>
            kernel.executeTabDrop(
              { kind: 'attached', paneId: m.paneId, ownerKey: m.ownerKey, key: m.key },
              { kind: 'tabbar', paneId: m.paneId, insertIndex: node.kind === 'leaf' ? node.tabs.length : 0 },
            ),
        },
        ...moveItems(kernel, m.contribution),
        { id: 'close', label: 'Close', icon: 'x', onSelect: () => kernel.closeView(m.key, true) },
      ];
    }
    const mod = kernel.mac ? '⌘' : 'Ctrl+';
    return [
      { id: 'split-h', label: 'Split horizontally', icon: 'split-h', shortcut: `${mod}\\`, onSelect: () => kernel.splitPane('horizontal', m.paneId) },
      { id: 'split-v', label: 'Split vertically', icon: 'split-v', shortcut: `${mod}⇧\\`, onSelect: () => kernel.splitPane('vertical', m.paneId) },
    ];
  });

  function startDrag(e: PointerEvent, direction: SplitDirection, onRatio: (ratio: number) => void, box?: HTMLElement) {
    const host = box ?? (e.currentTarget as HTMLElement).parentElement;
    if (!host) return;
    e.preventDefault();
    const target = e.currentTarget as HTMLElement;
    target.setPointerCapture(e.pointerId);
    dragging = true;
    const rect = host.getBoundingClientRect();
    const onMove = (ev: PointerEvent) => {
      const size = direction === 'horizontal' ? rect.width : rect.height;
      if (size > 0) onRatio((direction === 'horizontal' ? ev.clientX - rect.left : ev.clientY - rect.top) / size);
    };
    const bind = (m: 'addEventListener' | 'removeEventListener') => {
      target[m]('pointermove', onMove as EventListener);
      target[m]('pointerup', onEnd);
      target[m]('pointercancel', onEnd);
    };
    const onEnd = () => ((dragging = false), bind('removeEventListener'));
    bind('addEventListener');
  }

  function onSepKey(e: KeyboardEvent, direction: SplitDirection, ratio: number, onRatio: (ratio: number) => void) {
    const h = direction === 'horizontal';
    if (e.key === (h ? 'ArrowLeft' : 'ArrowUp')) onRatio(ratio - 0.05);
    else if (e.key === (h ? 'ArrowRight' : 'ArrowDown')) onRatio(ratio + 0.05);
    else return;
    e.preventDefault();
  }
</script>

{#snippet splitGutter(direction: SplitDirection, ratio: number, onRatio: (r: number) => void, box?: HTMLElement)}
  <div
    class="gutter {direction}"
    role="slider"
    tabindex="0"
    aria-orientation={direction === 'horizontal' ? 'vertical' : 'horizontal'}
    aria-label={`Resize ${direction} split`}
    aria-valuemin={15}
    aria-valuemax={85}
    aria-valuenow={Math.round(ratio * 100)}
    title="Drag to resize · Double-click to reset"
    onpointerdown={(e) => startDrag(e, direction, onRatio, box)}
    ondblclick={() => onRatio(0.5)}
    onkeydown={(e) => onSepKey(e, direction, ratio, onRatio)}
  ></div>
{/snippet}

{#snippet dropBox(drop?: { zone: string; allowed: boolean })}
  {#if drop}<div class="kk-drop-overlay zone-{drop.zone}" class:denied={!drop.allowed} aria-hidden="true"></div>{/if}
{/snippet}

{#snippet attachedTree(aNode: AttachedNode, pane: LayoutLeaf, owner: ThreadTab)}
  {@const ownerKey = tabKey(owner)}
  {#if aNode.kind === 'split'}
    <div class="split {aNode.direction}" class:dragging data-attached-split={aNode.id}>
      <div class="kk-split-first slot">{@render attachedTree(aNode.first, pane, owner)}</div>
      {@render splitGutter(aNode.direction, aNode.ratio, (r) => kernel.resizeAttachedSplit(pane.id, ownerKey, aNode.id, r))}
      <div class="kk-split-second slot">{@render attachedTree(aNode.second, pane, owner)}</div>
    </div>
  {:else if aNode.kind === 'thread'}
    <div class="subleaf" data-dsl="thread">
      <ThreadPane {kernel} {pane} />
      {@render dropBox(subDrop(pane.id, 'thread'))}
    </div>
  {:else}
    {@const vtab = aNode.tab}
    {@const title = kernel.viewTitle(vtab)}
    {@const vs = kernel.viewState[vtab.key]}
    <div class="subleaf" data-dsl={vtab.key}>
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div
        class="attached-head"
        onpointerdown={(e) => kernel.tabDrag.begin(e, { kind: 'attached', paneId: pane.id, ownerKey, key: vtab.key }, title)}
        oncontextmenu={(e) => {
          e.preventDefault();
          menu = { kind: 'attached', x: e.clientX, y: e.clientY, paneId: pane.id, ownerKey, key: vtab.key, contribution: `${vtab.plugin}/${vtab.view}` };
        }}
      >
        <span class="attached-title" class:preview={vtab.preview} {title}>
          {#if vs?.status && vs.status !== 'idle'}<span class="kk-status {vs.status}" aria-hidden="true"></span>{/if}
          {title}
          {#if vs?.dirty}<span class="dirty" aria-hidden="true">●</span>{/if}
        </span>
        <button
          type="button"
          class="attached-close"
          aria-label={`Close ${title}`}
          title={`Close ${title}`}
          onclick={() => kernel.closeView(vtab.key, true)}
        >
          <Icon name="x" size={11} />
        </button>
      </div>
      <div class="attached-body"><ViewPane {kernel} tab={vtab} /></div>
      {@render dropBox(subDrop(pane.id, vtab.key))}
    </div>
  {/if}
{/snippet}

{#if node.kind === 'split'}
  <div class="split {node.direction}" class:dragging data-split={node.id} bind:this={container}>
    <div class="kk-split-first slot"><SplitHost {kernel} node={node.first} /></div>
    {@render splitGutter(node.direction, node.ratio, (r) => kernel.resizeSplit(node.id, r), container)}
    <div class="kk-split-second slot"><SplitHost {kernel} node={node.second} /></div>
  </div>
{:else}
  {@const active = kernel.activePaneId === node.id}
  {@const isSplit = kernel.paneCount > 1}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="leaf"
    class:active={isSplit && active}
    class:inactive={isSplit && !active}
    data-pane={node.id}
    onpointerdown={() => kernel.focusPane(node.id)}
    onfocusin={() => kernel.focusPane(node.id)}
  >
    <TabBar {kernel} pane={node} />
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="leaf-body" data-dp={node.id} oncontextmenu={(e) => onPaneContextMenu(e, node.id)}>
      {#if activeViewKey === undefined}
        {#if isThreadTab(activeTab) && activeTab.splits}
          {@render attachedTree(activeTab.splits, node, activeTab)}
        {:else}
          <ThreadPane {kernel} pane={node} />
        {/if}
      {/if}
      {#each leafTabs as tab (tabKey(tab))}
        {#if isViewTab(tab) && (shown[tab.key] || tab.key === activeViewKey)}
          <div class="view-slot" hidden={tab.key !== activeViewKey}>
            <ViewPane {kernel} {tab} />
          </div>
        {/if}
      {/each}
      {@render dropBox(paneDrop)}
    </div>
  </div>
{/if}

{#if menu}
  <ContextMenu
    x={menu.x}
    y={menu.y}
    label={menu.kind === 'attached' ? 'Attached view actions' : 'Pane actions'}
    items={menuItems}
    onClose={() => (menu = undefined)}
  />
{/if}

<style>
  .split { display: flex; width: 100%; height: 100%; min-width: 0; min-height: 0; }
  .split.horizontal { flex-direction: row; }
  .split.vertical { flex-direction: column; }
  .split.dragging { user-select: none; }
  .slot { display: flex; min-width: 0; min-height: 0; overflow: hidden; }
  .gutter { flex: none; position: relative; background: var(--kk-border-subtle, CanvasText); transition: background var(--kk-motion-duration-short, 0ms) var(--kk-motion-ease-out, ease-out); }
  .gutter.horizontal { width: 1px; cursor: col-resize; }
  .gutter.vertical { height: 1px; cursor: row-resize; }
  .gutter::after { content: ''; position: absolute; inset: 0; }
  .gutter.horizontal::after { left: -3px; right: -3px; }
  .gutter.vertical::after { top: -3px; bottom: -3px; }
  .gutter:hover, .gutter:focus-visible { background: var(--kk-accent, Highlight); }
  .leaf { display: flex; flex-direction: column; flex: 1; min-width: 0; min-height: 0; background: var(--kk-surface-panel, Canvas); }
  .leaf.active { border-top: 2px solid var(--kk-accent, Highlight); }
  .leaf.inactive { border-top: 2px solid transparent; }
  .leaf-body, .subleaf, .attached-body, .view-slot { position: relative; display: flex; flex-direction: column; flex: 1; min-width: 0; min-height: 0; }
  .subleaf { overflow: hidden; }
  .view-slot[hidden] { display: none; }
  .attached-head { display: flex; align-items: center; justify-content: space-between; gap: 6px; height: 24px; padding: 0 4px 0 8px; background: var(--kk-surface-frame, Canvas); border-bottom: 1px solid var(--kk-border-subtle, CanvasText); color: var(--kk-text-secondary, CanvasText); font-size: var(--kk-font-size-small, small); cursor: grab; user-select: none; flex: none; }
  .attached-head:active { cursor: grabbing; }
  .attached-title { display: inline-flex; align-items: center; gap: 5px; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .attached-title.preview { font-style: italic; }
  .attached-close { display: inline-flex; align-items: center; justify-content: center; width: 18px; height: 18px; padding: 0; border: 0; border-radius: var(--kk-radius-small, 0); background: transparent; color: var(--kk-text-muted, GrayText); cursor: pointer; flex: none; }
  .attached-close:hover { background: var(--kk-surface-hover, ButtonFace); color: var(--kk-text-primary, CanvasText); }
  .dirty { color: var(--kk-text-secondary, CanvasText); }
</style>
