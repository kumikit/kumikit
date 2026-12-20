/**
 * Adjustable workspace layout (06-client, Layout and splits):
 * - Resizable left and right sidebars, persisted in client settings.
 * - Recursive horizontal and vertical split tree in the main area, where each leaf pane
 *   owns its own workspace tabs.
 * - Dynamic dimensions are written through a constructed stylesheet (`adoptedStyleSheets`)
 *   so the app never uses inline style attributes (CSP `style-src` without `'unsafe-inline'`).
 */
import type { TabSpec, ThreadTab, ViewTab } from '../settings/settings.svelte';

export type SplitDirection = 'horizontal' | 'vertical';
export type LeftSidebarView = 'workspaces' | 'threads';
export type DropZone = 'left' | 'right' | 'top' | 'bottom' | 'center';
export type SplitEdge = 'left' | 'right' | 'top' | 'bottom';

/** Split tree nested inside a `ThreadTab`, holding the thread itself plus any attached
 * non-project view tabs arranged around it. */
export type AttachedNode =
  | { kind: 'thread' }
  | { kind: 'view'; tab: ViewTab }
  | {
      kind: 'split';
      id: string;
      direction: SplitDirection;
      /** Fraction (0.15..0.85) allocated to `first`. */
      ratio: number;
      first: AttachedNode;
      second: AttachedNode;
    };

export interface LayoutLeaf {
  kind: 'leaf';
  id: string;
  tabs: TabSpec[];
  activeTab: number;
}

export interface LayoutSplit {
  kind: 'split';
  id: string;
  direction: SplitDirection;
  /** Fraction (0.15..0.85) allocated to `first`. */
  ratio: number;
  first: LayoutNode;
  second: LayoutNode;
}

export type LayoutNode = LayoutLeaf | LayoutSplit;

export const LEFT_MIN = 180;
export const LEFT_MAX = 480;
export const LEFT_DEFAULT = 256;

export const RIGHT_MIN = 220;
export const RIGHT_MAX = 600;
export const RIGHT_DEFAULT = 340;

export const RATIO_MIN = 0.15;
export const RATIO_MAX = 0.85;

export function clamp(n: number, min: number, max: number): number {
  if (!Number.isFinite(n)) return min;
  return Math.min(max, Math.max(min, n));
}

export function defaultLayout(tabs: TabSpec[] = [], activeTab = 0): LayoutLeaf {
  return { kind: 'leaf', id: 'pane-1', tabs: [...tabs], activeTab: clampTabIndex(tabs, activeTab) };
}

export function clampTabIndex(tabs: readonly TabSpec[], index: number): number {
  if (tabs.length === 0) return 0;
  return Math.max(0, Math.min(Math.trunc(index) || 0, tabs.length - 1));
}

export function firstLeaf(node: LayoutNode): LayoutLeaf {
  return node.kind === 'leaf' ? node : firstLeaf(node.first);
}

export function findLeaf(node: LayoutNode, id: string): LayoutLeaf | undefined {
  if (node.kind === 'leaf') return node.id === id ? node : undefined;
  return findLeaf(node.first, id) ?? findLeaf(node.second, id);
}

export function allLeaves(node: LayoutNode): LayoutLeaf[] {
  return node.kind === 'leaf' ? [node] : [...allLeaves(node.first), ...allLeaves(node.second)];
}

export function countLeaves(node: LayoutNode): number {
  return node.kind === 'leaf' ? 1 : countLeaves(node.first) + countLeaves(node.second);
}

export function updateLeaf(node: LayoutNode, id: string, fn: (leaf: LayoutLeaf) => LayoutLeaf): LayoutNode {
  if (node.kind === 'leaf') return node.id === id ? fn(node) : node;
  const first = updateLeaf(node.first, id, fn);
  const second = updateLeaf(node.second, id, fn);
  return first === node.first && second === node.second ? node : { ...node, first, second };
}

/** Generates a fresh id not currently present in `root`. */
export function nextNodeId(root: LayoutNode, prefix: 'pane' | 'split'): string {
  const used = new Set<string>();
  const walk = (n: LayoutNode) => {
    used.add(n.id);
    if (n.kind === 'split') {
      walk(n.first);
      walk(n.second);
    }
  };
  walk(root);
  for (let i = 1; ; i++) {
    const id = `${prefix}-${i}`;
    if (!used.has(id)) return id;
  }
}

/** Splits leaf `id` along `direction`, placing a new leaf in `second`. */
export function splitLeaf(
  root: LayoutNode,
  id: string,
  direction: SplitDirection,
): { root: LayoutNode; newPaneId: string } {
  const target = findLeaf(root, id);
  if (!target) return { root, newPaneId: id };
  const active = target.tabs[clampTabIndex(target.tabs, target.activeTab)];
  const tabs: TabSpec[] = active?.workspace !== undefined ? [{ connection: active.connection, workspace: active.workspace }] : [];
  return splitLeafWithTabs(root, id, direction === 'horizontal' ? 'right' : 'bottom', tabs);
}

/** Splits leaf `id` along `edge`, placing a new leaf with `tabs` on that side. */
function splitLeafWithTabs(
  root: LayoutNode,
  id: string,
  edge: SplitEdge,
  tabs: TabSpec[],
): { root: LayoutNode; newPaneId: string } {
  if (!findLeaf(root, id)) return { root, newPaneId: id };
  const newPaneId = nextNodeId(root, 'pane');
  const splitId = nextNodeId(root, 'split');
  const direction: SplitDirection = edge === 'left' || edge === 'right' ? 'horizontal' : 'vertical';
  const newFirst = edge === 'left' || edge === 'top';
  const newLeaf: LayoutLeaf = { kind: 'leaf', id: newPaneId, tabs, activeTab: 0 };
  const replace = (n: LayoutNode): LayoutNode => {
    if (n.kind === 'leaf') {
      return n.id !== id
        ? n
        : { kind: 'split', id: splitId, direction, ratio: 0.5, first: newFirst ? newLeaf : n, second: newFirst ? n : newLeaf };
    }
    const first = replace(n.first);
    const second = replace(n.second);
    return first === n.first && second === n.second ? n : { ...n, first, second };
  };
  return { root: replace(root), newPaneId };
}

/** Closes leaf `id`, collapsing its parent split. Cannot close the last leaf. */
export function closeLeaf(root: LayoutNode, id: string): { root: LayoutNode; nextActiveId: string } {
  if (root.kind === 'leaf') return { root, nextActiveId: root.id };
  const remove = (n: LayoutNode): LayoutNode | null => {
    if (n.kind === 'leaf') return n.id === id ? null : n;
    const first = remove(n.first);
    const second = remove(n.second);
    if (first === null) return second;
    if (second === null) return first;
    return first === n.first && second === n.second ? n : { ...n, first, second };
  };
  const next = remove(root) ?? root;
  return { root: next, nextActiveId: firstLeaf(next).id };
}

function mapRatio<T extends { kind: string }>(node: T, splitId: string, ratio: number): T {
  if (node.kind !== 'split') return node;
  const s = node as T & { id: string; ratio: number; first: T; second: T };
  if (s.id === splitId) return { ...s, ratio: clamp(ratio, RATIO_MIN, RATIO_MAX) };
  const first = mapRatio(s.first, splitId, ratio);
  const second = mapRatio(s.second, splitId, ratio);
  return first === s.first && second === s.second ? node : { ...s, first, second };
}

/** Updates a split node's ratio, clamped to `RATIO_MIN..RATIO_MAX`. */
export function setSplitRatio(root: LayoutNode, splitId: string, ratio: number): LayoutNode {
  return mapRatio(root, splitId, ratio);
}

/** Whether a tab shows a plugin view rather than a workspace's thread. */
export function isViewTab(tab: TabSpec | undefined): tab is ViewTab {
  return tab?.kind === 'view';
}

/** Whether a tab is a workspace (thread) tab. */
export function isThreadTab(tab: TabSpec | undefined): tab is ThreadTab {
  return tab !== undefined && tab.kind !== 'view';
}

/** A key unique among the tabs of one pane (and, for view tabs, the whole layout). */
export function tabKey(tab: TabSpec): string {
  return isViewTab(tab) ? tab.key : `${tab.connection}/${tab.workspace}`;
}

/** Every attached view tab inside an `AttachedNode`. */
export function attachedViews(node: AttachedNode | undefined): ViewTab[] {
  if (!node) return [];
  return node.kind === 'view' ? [node.tab] : node.kind === 'split' ? [...attachedViews(node.first), ...attachedViews(node.second)] : [];
}

/** Updates one attached view tab inside `node`, returning the same reference if unchanged. */
export function updateAttachedView(node: AttachedNode, key: string, fn: (tab: ViewTab) => ViewTab): AttachedNode {
  if (node.kind === 'view') return node.tab.key === key ? { kind: 'view', tab: fn(node.tab) } : node;
  if (node.kind !== 'split') return node;
  const first = updateAttachedView(node.first, key, fn);
  const second = updateAttachedView(node.second, key, fn);
  return first === node.first && second === node.second ? node : { ...node, first, second };
}

/** Removes an attached view tab by key, collapsing its parent split. Returns `undefined`
 * when only the thread leaf remains. */
export function removeAttachedView(node: AttachedNode | undefined, key: string): AttachedNode | undefined {
  const prune = (n: AttachedNode): AttachedNode | null => {
    if (n.kind === 'view') return n.tab.key === key ? null : n;
    if (n.kind !== 'split') return n;
    const a = prune(n.first);
    const b = prune(n.second);
    return !a ? b : !b ? a : a === n.first && b === n.second ? n : { ...n, first: a, second: b };
  };
  const next = node ? prune(node) : null;
  return next?.kind === 'split' ? next : undefined;
}

/** Updates the split ratio of an attached split node inside a `ThreadTab`. */
export function setAttachedSplitRatio(node: AttachedNode, splitId: string, ratio: number): AttachedNode {
  return mapRatio(node, splitId, ratio);
}

function nextAttachedSplitId(root: LayoutNode): string {
  const used = new Set<string>();
  const walk = (n: AttachedNode | undefined) => {
    if (n?.kind !== 'split') return;
    used.add(n.id);
    walk(n.first);
    walk(n.second);
  };
  for (const leaf of allLeaves(root)) for (const t of leaf.tabs) if (isThreadTab(t)) walk(t.splits);
  for (let i = 1; ; i++) if (!used.has(`asplit-${i}`)) return `asplit-${i}`;
}

/** Splits `target` (`'thread'` or an attached view key) inside `ThreadTab.splits` along `edge`. */
export function attachViewToThread(
  current: AttachedNode | undefined,
  target: 'thread' | string,
  view: ViewTab,
  edge: SplitEdge,
  root: LayoutNode,
): AttachedNode {
  const base: AttachedNode = current ?? { kind: 'thread' };
  const direction: SplitDirection = edge === 'left' || edge === 'right' ? 'horizontal' : 'vertical';
  const viewFirst = edge === 'left' || edge === 'top';
  const id = nextAttachedSplitId(root);
  const wrap = (leaf: AttachedNode): AttachedNode => ({
    kind: 'split',
    id,
    direction,
    ratio: 0.5,
    first: viewFirst ? { kind: 'view', tab: view } : leaf,
    second: viewFirst ? leaf : { kind: 'view', tab: view },
  });
  let placed = false;
  const insert = (n: AttachedNode): AttachedNode => {
    if (n.kind !== 'split') {
      if ((n.kind === 'thread' && target === 'thread') || (n.kind === 'view' && n.tab.key === target)) {
        placed = true;
        return wrap(n);
      }
      return n;
    }
    const first = insert(n.first);
    const second = placed ? n.second : insert(n.second);
    return first === n.first && second === n.second ? n : { ...n, first, second };
  };
  const next = insert(base);
  return placed ? next : wrap(base);
}

/** Splits leaf `id` along `edge`, placing `tab` on the indicated side. */
export function splitLeafWithTab(
  root: LayoutNode,
  id: string,
  edge: SplitEdge,
  tab: TabSpec,
): { root: LayoutNode; newPaneId: string } {
  return splitLeafWithTabs(root, id, edge, [tab]);
}

/** Moves tab at `fromIndex` to `toIndex`, keeping the active tab selected. */
export function reorderTabs(
  tabs: readonly TabSpec[],
  activeTab: number,
  fromIndex: number,
  toIndex: number,
): { tabs: TabSpec[]; activeTab: number } {
  const clampedTo = Math.max(0, Math.min(toIndex, tabs.length - 1));
  if (fromIndex < 0 || fromIndex >= tabs.length || fromIndex === clampedTo) return { tabs: [...tabs], activeTab };
  const activeKey = tabs[clampTabIndex(tabs, activeTab)] ? tabKey(tabs[clampTabIndex(tabs, activeTab)]!) : undefined;
  const copy = [...tabs];
  copy.splice(clampedTo, 0, copy.splice(fromIndex, 1)[0]!);
  return { tabs: copy, activeTab: activeKey ? Math.max(0, copy.findIndex((t) => tabKey(t) === activeKey)) : 0 };
}

/** Computes which drop zone of `rect` the pointer `(x, y)` is in. */
export function dropZoneFromPoint(
  rect: { left: number; top: number; width: number; height: number },
  x: number,
  y: number,
): DropZone {
  if (rect.width <= 0 || rect.height <= 0) return 'center';
  const rx = clamp((x - rect.left) / rect.width, 0, 1);
  const ry = clamp((y - rect.top) / rect.height, 0, 1);
  if (rx >= 0.3 && rx <= 0.7 && ry >= 0.3 && ry <= 0.7) return 'center';
  const dx = Math.min(rx, 1 - rx);
  const dy = Math.min(ry, 1 - ry);
  return dx <= dy ? (rx < 0.5 ? 'left' : 'right') : ry < 0.5 ? 'top' : 'bottom';
}

/** Every view tab in the layout (top-level and attached inside `ThreadTab.splits`),
 * with the pane and tab index it lives in. */
export function viewTabs(
  root: LayoutNode,
): { pane: string; index: number; tab: ViewTab; attachedTo?: string }[] {
  const out: { pane: string; index: number; tab: ViewTab; attachedTo?: string }[] = [];
  for (const leaf of allLeaves(root)) {
    leaf.tabs.forEach((tab, index) => {
      if (isViewTab(tab)) {
        out.push({ pane: leaf.id, index, tab });
      } else if (tab.splits) {
        const owner = tabKey(tab);
        for (const v of attachedViews(tab.splits)) {
          out.push({ pane: leaf.id, index, tab: v, attachedTo: owner });
        }
      }
    });
  }
  return out;
}

/** A fresh view tab key not used in `root`. */
export function nextViewKey(root: LayoutNode): string {
  const used = new Set(viewTabs(root).map((v) => v.tab.key));
  for (let i = 1; ; i++) {
    const key = `view-${i}`;
    if (!used.has(key)) return key;
  }
}

/** Replaces the view tab `key` wherever it is (top-level or attached to a `ThreadTab`). */
export function updateViewTab(root: LayoutNode, key: string, fn: (tab: ViewTab) => ViewTab): LayoutNode {
  const found = viewTabs(root).find((v) => v.tab.key === key);
  if (!found) return root;
  return updateLeaf(root, found.pane, (leaf) => ({
    ...leaf,
    tabs: leaf.tabs.map((t, i) => {
      if (i !== found.index) return t;
      if (isViewTab(t)) return fn(t);
      if (t.splits) {
        const splits = updateAttachedView(t.splits, key, fn);
        return splits === t.splits ? t : { ...t, splits };
      }
      return t;
    }),
  }));
}

function parseViewTabObject(t: Record<string, unknown>, seen: Set<string>): ViewTab | undefined {
  if (typeof t.connection !== 'string' || typeof t.plugin !== 'string' || typeof t.view !== 'string') return undefined;
  if (typeof t.key !== 'string' || !/^view-[0-9]+$/.test(t.key) || seen.has(t.key)) return undefined;
  seen.add(t.key);
  const tab: ViewTab = { kind: 'view', key: t.key, plugin: t.plugin, view: t.view, connection: t.connection };
  if (typeof t.workspace === 'string') tab.workspace = t.workspace;
  if (typeof t.thread === 'string') tab.thread = t.thread;
  if (t.args !== undefined) tab.args = t.args;
  if (typeof t.title === 'string') tab.title = t.title;
  if (t.preview === true) tab.preview = true;
  return tab;
}

function parseAttachedNode(raw: unknown, seen: Set<string>, depth = 0): AttachedNode | undefined {
  if (depth > 16 || typeof raw !== 'object' || raw === null) return undefined;
  const o = raw as Record<string, unknown>;
  if (o.kind === 'thread') return { kind: 'thread' };
  if (o.kind === 'view' && typeof o.tab === 'object' && o.tab !== null) {
    const tab = parseViewTabObject(o.tab as Record<string, unknown>, seen);
    return tab ? { kind: 'view', tab } : undefined;
  }
  if (o.kind === 'split' && typeof o.id === 'string' && /^[a-z0-9-]+$/i.test(o.id) && (o.direction === 'horizontal' || o.direction === 'vertical')) {
    const first = parseAttachedNode(o.first, seen, depth + 1);
    const second = parseAttachedNode(o.second, seen, depth + 1);
    if (first && second) {
      return { kind: 'split', id: o.id, direction: o.direction, ratio: typeof o.ratio === 'number' ? clamp(o.ratio, RATIO_MIN, RATIO_MAX) : 0.5, first, second };
    }
  }
  return undefined;
}

const containsThread = (n: AttachedNode): boolean =>
  n.kind === 'thread' || (n.kind === 'split' && (containsThread(n.first) || containsThread(n.second)));

/** Keeps the valid tabs of a persisted list: workspace tabs and view tabs. View tabs whose
 * key repeats one already seen are dropped. */
export function parseTabs(raw: unknown, seen: Set<string> = new Set()): TabSpec[] {
  if (!Array.isArray(raw)) return [];
  const out: TabSpec[] = [];
  for (const v of raw as unknown[]) {
    if (typeof v !== 'object' || v === null) continue;
    const t = v as Record<string, unknown>;
    if (typeof t.connection !== 'string') continue;
    if (t.kind === 'view') {
      const tab = parseViewTabObject(t, seen);
      if (tab) out.push(tab);
    } else if (t.kind === undefined && typeof t.workspace === 'string') {
      const tab: ThreadTab = { connection: t.connection, workspace: t.workspace };
      if (typeof t.thread === 'string') tab.thread = t.thread;
      if (typeof t.worktreePath === 'string') tab.worktreePath = t.worktreePath;
      if (t.splits !== undefined) {
        const parsed = parseAttachedNode(t.splits, seen);
        if (parsed && parsed.kind === 'split' && containsThread(parsed)) {
          tab.splits = parsed;
        }
      }
      out.push(tab);
    }
  }
  return out;
}

/** Parses and validates a persisted layout node, falling back to `fallbackTabs`. */
export function parseLayout(raw: unknown, fallbackTabs: TabSpec[], fallbackActiveTab: number): LayoutNode {
  const seen = new Set<string>();
  const parseNode = (v: unknown, depth: number): LayoutNode | undefined => {
    if (depth > 16 || typeof v !== 'object' || v === null) return undefined;
    const o = v as Record<string, unknown>;
    if (typeof o.id !== 'string' || !/^[a-z0-9-]+$/i.test(o.id)) return undefined;
    if (o.kind === 'leaf') {
      const tabs = parseTabs(o.tabs, seen);
      const activeTab = typeof o.activeTab === 'number' ? clampTabIndex(tabs, o.activeTab) : 0;
      return { kind: 'leaf', id: o.id, tabs, activeTab };
    }
    if (o.kind === 'split' && (o.direction === 'horizontal' || o.direction === 'vertical')) {
      const first = parseNode(o.first, depth + 1);
      const second = parseNode(o.second, depth + 1);
      if (!first || !second) return undefined;
      const ratio = typeof o.ratio === 'number' ? clamp(o.ratio, RATIO_MIN, RATIO_MAX) : 0.5;
      return { kind: 'split', id: o.id, direction: o.direction, ratio, first, second };
    }
    return undefined;
  };
  return parseNode(raw, 0) ?? defaultLayout(fallbackTabs, fallbackActiveTab);
}

/** Builds CSS rules for sidebar widths and split ratios (applied via `adoptedStyleSheets`). */
export function layoutCss(leftWidth: number, rightWidth: number, root: LayoutNode): string {
  const rules = [
    `:root { --kk-left-w: ${Math.round(clamp(leftWidth, LEFT_MIN, LEFT_MAX))}px; --kk-right-w: ${Math.round(clamp(rightWidth, RIGHT_MIN, RIGHT_MAX))}px; }`,
  ];
  const emit = (attr: string, id: string, ratio: number) => {
    const r = clamp(ratio, RATIO_MIN, RATIO_MAX);
    rules.push(`[${attr}="${id}"] > .kk-split-first { flex: ${(r * 100).toFixed(3)} 1 0%; }`);
    rules.push(`[${attr}="${id}"] > .kk-split-second { flex: ${((1 - r) * 100).toFixed(3)} 1 0%; }`);
  };
  const walkAttached = (n: AttachedNode | undefined) => {
    if (n?.kind !== 'split') return;
    emit('data-attached-split', n.id, n.ratio);
    walkAttached(n.first);
    walkAttached(n.second);
  };
  const walk = (n: LayoutNode) => {
    if (n.kind === 'split') {
      emit('data-split', n.id, n.ratio);
      walk(n.first);
      walk(n.second);
    } else {
      for (const tab of n.tabs) if (isThreadTab(tab)) walkAttached(tab.splits);
    }
  };
  walk(root);
  return rules.join('\n');
}
