/**
 * The UI kernel's state: the connections (one per core), split layout and tabs, threads,
 * commands, slots, theme and settings, and the kernel's own commands. Components read it;
 * nothing here names a plugin.
 */
import type { Attachment, PermissionMode, Thread } from '@kumikit/protocol';
import { PLACEMENTS } from '@kumikit/ui-sdk';
import { untrack } from 'svelte';
import type {
  ComposerHandler,
  Connection,
  Dispose,
  FormSchema,
  FormValues,
  InspectorProps,
  Placement,
  Slot,
  ThreadAddress,
  ViewHandle,
  ViewProps,
  ViewStatus,
  WorkspaceProps,
} from '@kumikit/ui-sdk';

import { CommandRegistry, type WhenContext } from './commands/registry.svelte';

declare const __KK_PLATFORM__: 'tauri' | 'relay' | 'browser' | undefined;
import { CoreCommands, type CoreView } from './commands/core.svelte';
import { ClientPlugins } from './plugins/client.svelte';
import { CorePlugins } from './plugins/core.svelte';
import { Registries } from './plugins/registry.svelte';
import { CoreConnection, realTimers, type Timers } from './connections/connection.svelte';
import {
  LEFT_MAX,
  LEFT_MIN,
  RIGHT_MAX,
  RIGHT_MIN,
  allLeaves,
  attachViewToThread,
  attachedViews,
  clamp,
  clampTabIndex,
  closeLeaf,
  countLeaves,
  findLeaf,
  firstLeaf,
  isThreadTab,
  isViewTab,
  layoutCss,
  nextViewKey,
  removeAttachedView,
  reorderTabs,
  setAttachedSplitRatio,
  setSplitRatio,
  splitLeaf,
  splitLeafWithTab,
  tabKey,
  updateLeaf,
  updateViewTab,
  viewTabs,
  type LayoutLeaf,
  type LayoutNode,
  type LeftSidebarView,
  type SplitDirection,
  type SplitEdge,
} from './layout/layout';
import type { PickedAttachment, Platform, ProfileInfo, WindowChrome } from './platform/index';
import { notifyPanelArgs } from './plugins/panel';
import { PluginWebviews } from './plugins/webviews';
import { createTabDrag, type DragSource, type DropTarget, type TabDragController } from './ui/drag-tab.svelte';
import type { PortListener, PortProxy, WebviewHandle, WebviewOptions } from '@kumikit/ui-sdk';
import { ClientTools } from './plugins/tools';
import { meetsRequirements } from './plugins/requires';
import type { Command } from './commands/registry.svelte';
import { entryKey, placementsOf, type Entry } from './slots/registry.svelte';
import { RpcError } from './rpc/client';
import { SettingsStore, type Storage as SettingsStorage, type TabSpec, type ThreadTab, type ViewTab } from './settings/settings.svelte';
import { SlotRegistry } from './slots/registry.svelte';
import { ThemeEngine, variantKey, type ThemeVariant } from './theme/engine.svelte';
import { parseThemeFile, parseThemeObject } from './theme/file';
import { ThreadStore } from './threads/store.svelte';
import { CoreUpdates } from './updates/core-updates.svelte';
import { UpdateManager } from './updates/updates.svelte';
import { pushRecent } from './ui/model-picker';

export type Tone = 'info' | 'success' | 'warning' | 'danger';

export interface Toast {
  id: number;
  message: string;
  tone: Tone;
}

/** What the main area shows. */
export type MainView =
  | { kind: 'tab' }
  | { kind: 'settings'; page?: string }
  | { kind: 'plugins'; starter?: boolean }
  | { kind: 'cores' }
  | { kind: 'core-view'; view: CoreView };

/** A dialog the kernel shows over everything. */
export type Dialog =
  | { kind: 'palette' }
  | { kind: 'open-folder'; connection: string }
  | { kind: 'rename-thread'; address: ThreadAddress; title: string }
  | {
      kind: 'confirm';
      title: string;
      message: string;
      /** Shown in full under the message, for example a link's whole URL. */
      detail?: string;
      /** Optional JSON Schema form (ADR 0052 §7). */
      form?: FormSchema;
      confirmLabel: string;
      tone?: 'danger' | 'primary';
      onConfirm: (values?: FormValues) => Promise<void> | void;
      onCancel?: () => void;
    }
  | undefined;

/** Where `openView` puts a view: the active pane, a new split of it, or a pane by id. */
export type ViewPane = 'active' | 'split' | { pane: string };

/** What a view tab's instance shows while mounted; not saved. */
export interface ViewState {
  status?: ViewStatus;
  dirty?: boolean;
  captureKeys?: boolean;
}

/** The home profile before the shell lists profiles. */
function homeProfile(platform: Platform): Omit<ProfileInfo, 'name'> {
  return platform.home === 'local' ? { label: 'This computer', kind: 'local' } : { label: 'This core', kind: 'core' };
}

export interface KernelOptions {
  platform: Platform;
  storage?: SettingsStorage;
  document?: Document;
  systemDark?: () => boolean;
  mac?: boolean;
  /** Every connection's timers (tests control backoff with them). */
  timers?: Timers;
}

/** A link a plugin may open outside the app, or `undefined`: `https`, or `http` on a
 * loopback host, with no credentials. */
export function externalUrl(raw: unknown): URL | undefined {
  if (typeof raw !== 'string' || raw.length > 8192) return undefined;
  let u: URL;
  try {
    u = new URL(raw);
  } catch {
    return undefined;
  }
  if (u.username || u.password) return undefined;
  if (u.protocol === 'https:') return u.hostname ? u : undefined;
  if (u.protocol === 'http:') return ['localhost', '127.0.0.1', '[::1]'].includes(u.hostname) ? u : undefined;
  return undefined;
}

/** A JSON copy of view args, so a view cannot keep a live reference into saved state;
 * `undefined` when they are not JSON. */
function jsonClone(v: unknown): unknown {
  if (v === undefined) return undefined;
  try {
    const text = JSON.stringify(v);
    return text === undefined ? undefined : (JSON.parse(text) as unknown);
  } catch {
    return undefined;
  }
}

export class Kernel {
  readonly platform: Platform;
  /** One per core, the platform's home profile first. */
  connections = $state.raw<CoreConnection[]>([]);
  readonly threads: ThreadStore;
  readonly commands = new CommandRegistry();
  readonly slots: SlotRegistry;
  readonly theme: ThemeEngine;
  readonly settings: SettingsStore;
  readonly mac: boolean;
  readonly clientPlugins: ClientPlugins;
  /** Agent tools served by UI plugins (ADR 0051). */
  readonly clientTools = new ClientTools();
  readonly corePlugins: CorePlugins;
  readonly registries: Registries;
  readonly updates: UpdateManager;
  /** Each core's own updates (`core.update.*`). */
  readonly coreUpdates = new CoreUpdates();
  main = $state.raw<MainView>({ kind: 'tab' });
  /** Core plugins' commands for the active tab's core. */
  readonly coreCommands: CoreCommands;
  readonly tabDrag: TabDragController;
  dialog = $state.raw<Dialog>(undefined);
  /** Live status and dirty flag of each open view tab, by key. */
  viewState = $state.raw<Record<string, ViewState>>({});
  /** Desktop window chrome configuration (undefined in browser/relay). */
  windowChrome = $state.raw<WindowChrome | undefined>(undefined);
  windowMaximized = $state(false);
  windowFullscreen = $state(false);
  /** Bumped whenever the user explicitly starts a draft thread so the inline composer focuses. */
  draftFocusNonce = $state(0);
  toasts = $state.raw<Toast[]>([]);
  #toastId = 0;
  #toastTimers = new Map<number, unknown>();
  #composers = new Map<string, ComposerHandler>();
  #systemDark: () => boolean;
  #unwatch = new Map<string, () => void>();
  #unlistenWindow: (() => void) | undefined;
  #timers: Timers | undefined;
  #doc: Document | undefined;
  #layoutSheet: CSSStyleSheet | undefined;

  constructor(options: KernelOptions) {
    this.platform = options.platform;
    this.mac = options.mac ?? false;
    this.#timers = options.timers;
    this.#doc = options.document;
    this.connections = [new CoreConnection(options.platform.home, options.platform, this.#options(homeProfile(options.platform)))];
    this.threads = new ThreadStore((id) => this.connectionFor(id));
    this.slots = new SlotRegistry(
      (plugin, reason) => this.onPluginFailed(plugin, reason),
      (key) => this.settings.value.placements[key],
    );
    this.theme = new ThemeEngine(options.document);
    this.settings = new SettingsStore(options.storage);
    this.#systemDark = options.systemDark ?? (() => false);
    this.clientPlugins = new ClientPlugins(this);
    this.corePlugins = new CorePlugins(this);
    this.registries = new Registries(this);
    this.updates = new UpdateManager(this.platform, this.settings, () => this.connections[0], {
      ...(this.#timers ? { timers: this.#timers } : {}),
      notify: (m, t) => this.notify(m, t),
    });
    this.coreCommands = new CoreCommands(this);
    this.tabDrag = createTabDrag(this);
    this.#registerCommands();
    this.#watchViewCommands();
    this.coreCommands.watch();
  }

  /** Called when the slot registry disables a plugin; the plugin manager replaces it. */
  onPluginFailed = (plugin: string, reason: string): void => {
    this.notify(`The plugin ${plugin} was disabled after repeated failures: ${reason}`, 'danger');
    void this.clientPlugins.failed(plugin);
  };

  async start(): Promise<void> {
    this.applyTheme();
    this.applyLayoutStyles();
    // Plugins and every core start side by side; none waits for another.
    const plugins = this.clientPlugins.load();
    const profiles = this.platform.profiles.list().catch((e: unknown) => {
      this.notify(`Cannot list the cores: ${e instanceof Error ? e.message : String(e)}`, 'danger');
      return [] as ProfileInfo[];
    });
    this.#watchFocus();
    const home = this.connections[0]!.start();
    for (const p of await profiles) if (!this.connectionFor(p.name)) this.#add(p);
    for (const leaf of allLeaves(this.layoutRoot)) {
      for (const tab of leaf.tabs) if (isThreadTab(tab)) this.#watch(tab.connection, tab.workspace);
    }
    const updates = this.updates.start();
    const chrome = this.#initWindowChrome();
    await Promise.all([home, plugins, updates, chrome]);
  }

  /** Whether custom minimize/maximize/close buttons should show in the top bar. */
  get showWindowButtons(): boolean {
    if (!this.platform.window || !this.windowChrome) return false;
    if (this.windowChrome.nativeOverlay || !this.windowChrome.borderless) return false;
    const mode = this.settings.value.windowButtons;
    if (mode === 'show') return true;
    if (mode === 'hide') return false;
    return !this.windowChrome.tiling;
  }

  /** Whether to reserve left padding in the top bar for macOS native overlay traffic lights. */
  get nativeOverlayInset(): boolean {
    return Boolean(this.windowChrome?.nativeOverlay && !this.windowFullscreen);
  }

  /** Whether thin invisible edge strips should handle resizing (undecorated Linux stacking DE). */
  get showCustomResizeHandles(): boolean {
    return Boolean(this.platform.window && this.windowChrome?.customResize && !this.windowMaximized && !this.windowFullscreen);
  }

  /** Whether dragging empty space in the top bar moves the window. */
  get canDragTopBar(): boolean {
    return Boolean(this.platform.window && (this.windowChrome?.borderless || this.windowChrome?.nativeOverlay));
  }

  async #initWindowChrome(): Promise<void> {
    const win = this.platform.window;
    if (!win) return;
    try {
      this.windowChrome = await win.chrome();
    } catch {
      return;
    }
    const syncState = async () => {
      try {
        const [max, full] = await Promise.all([win.isMaximized(), win.isFullscreen()]);
        this.windowMaximized = max;
        this.windowFullscreen = full;
      } catch {
        // Window state read is best-effort.
      }
    };
    await syncState();
    try {
      this.#unlistenWindow?.();
      this.#unlistenWindow = await win.onStateChange(() => {
        void syncState();
      });
    } catch {
      // Resize listener is best-effort.
    }
  }

  /** Updates the constructed stylesheet carrying sidebar widths and split ratios (CSP-safe). */
  applyLayoutStyles(): void {
    const doc = this.#doc;
    if (!doc || !('adoptedStyleSheets' in doc) || typeof CSSStyleSheet !== 'function') return;
    const s = this.settings.value;
    const css = layoutCss(s.leftSidebarWidth, s.rightSidebarWidth, s.layout);
    if (!this.#layoutSheet) {
      this.#layoutSheet = new CSSStyleSheet();
      doc.adoptedStyleSheets = [...doc.adoptedStyleSheets, this.#layoutSheet];
    }
    this.#layoutSheet.replaceSync(css);
  }

  // ---- connections ----

  /** The connection with this id, if the core is known. */
  connectionFor(id: string | undefined): CoreConnection | undefined {
    return id === undefined ? undefined : this.connections.find((c) => c.id === id);
  }

  /** The active tab's connection, or the home one. Commands without a tab act here. */
  get connection(): CoreConnection {
    return this.connectionFor(this.activeTab?.connection) ?? this.connections[0]!;
  }

  #add(profile: ProfileInfo): CoreConnection {
    const prof: Omit<ProfileInfo, 'name'> = {
      label: profile.label,
      kind: profile.kind,
      ...(profile.autoSync !== undefined ? { autoSync: profile.autoSync } : {}),
    };
    const c = new CoreConnection(profile.name, this.platform, this.#options(prof));
    this.connections = [...this.connections, c];
    void c.start().then(() => this.#maybeAutoSyncSsh(c));
    return c;
  }

  /** Tracks which SSH/WSL connections already triggered an automatic sync attempt in this session. */
  #sshAutoSynced = new Set<string>();

  async #maybeAutoSyncSsh(c: CoreConnection): Promise<void> {
    if ((c.kind !== 'ssh' && c.kind !== 'wsl') || c.status !== 'mismatch') return;
    if (!this.settings.value.autoSyncSsh && !c.autoSync) return;
    const sync = c.kind === 'wsl' ? this.platform.profiles.syncWsl : this.platform.profiles.syncSsh;
    if (!sync || this.#sshAutoSynced.has(c.id)) return;
    this.#sshAutoSynced.add(c.id);
    this.notify(`Installing matching Kumikit on ${c.label}…`, 'info');
    try {
      const res = await sync({ profile: c.id, ifIdle: true });
      this.notify(`Installed Kumikit ${res.installedVersion} on ${c.label}. Reconnecting…`, 'success');
      c.reconnectNow();
    } catch (e) {
      this.notify(`Cannot auto-sync ${c.label}: ${e instanceof Error ? e.message : String(e)}`, 'warning');
    }
  }

  /** Updates an SSH or WSL profile's per-core auto-sync setting. */
  async setCoreAutoSync(name: string, autoSync: boolean): Promise<boolean> {
    const c = this.connectionFor(name);
    const update = c?.kind === 'wsl' ? this.platform.profiles.updateWsl : c?.kind === 'ssh' ? this.platform.profiles.updateSsh : undefined;
    if (!c || !update) return false;
    const updated = await this.attempt('Cannot update core setting', () => update({ name, autoSync }));
    if (!updated) return false;
    c.autoSync = updated.autoSync === true;
    return true;
  }

  #options(profile: Omit<ProfileInfo, 'name'>): ConstructorParameters<typeof CoreConnection>[2] {
    const onConfirm = (conn: CoreConnection, req: import('@kumikit/protocol').ConfirmRequest) =>
      this.#enqueueConfirm(conn, req);
    // Client tools (ADR 0051): registered on every connection, served by UI plugins.
    const tools = {
      ready: (conn: CoreConnection) => this.clientTools.connected(conn),
      lost: (conn: CoreConnection) => this.clientTools.disconnected(conn),
      call: (conn: CoreConnection, params: import('@kumikit/protocol').ToolClientCallParams) => void this.clientTools.call(conn, params),
      cancel: (conn: CoreConnection, id: string) => this.clientTools.cancel(conn, id),
    };
    return this.#timers ? { profile, timers: this.#timers, onConfirm, tools } : { profile, onConfirm, tools };
  }

  #confirmQueue: { conn: CoreConnection; req: import('@kumikit/protocol').ConfirmRequest }[] = [];
  #confirmActive = false;

  #enqueueConfirm(conn: CoreConnection, req: import('@kumikit/protocol').ConfirmRequest): void {
    this.#confirmQueue.push({ conn, req });
    if (!this.#confirmActive && !this.dialog) this.#drainConfirm();
  }

  #drainConfirm(): void {
    const next = this.#confirmQueue.shift();
    if (!next) {
      this.#confirmActive = false;
      return;
    }
    this.#confirmActive = true;
    const { conn, req } = next;
    const pluginName = this.corePlugins.plugins.find((p) => p.id === req.plugin)?.name ?? req.plugin;
    const finish = async (confirmed: boolean, values?: FormValues) => {
      const params: { id: string; confirmed: boolean; values?: FormValues } = {
        id: req.id,
        confirmed,
      };
      if (confirmed && values !== undefined) params.values = values;
      try {
        await conn.call('confirm.respond', params);
      } catch (e) {
        if (confirmed && req.form !== undefined) {
          // Server rejected the values; keep dialog open so the user can correct them.
          throw e;
        }
      }
      this.#confirmActive = false;
      queueMicrotask(() => {
        if (!this.dialog && this.#confirmQueue.length > 0) this.#drainConfirm();
      });
    };
    this.dialog = {
      kind: 'confirm',
      title: req.summary,
      message: `${pluginName} asks to confirm this action.`,
      ...(req.detail !== undefined ? { detail: req.detail } : {}),
      ...(req.form !== undefined && req.form !== null ? { form: req.form as unknown as FormSchema } : {}),
      confirmLabel: 'Confirm',
      tone: 'primary',
      onConfirm: async (values?: FormValues) => {
        await finish(true, values);
      },
      onCancel: () => {
        void finish(false);
      },
    };
  }

  /** Records a core the shell just added, and connects to it. */
  addedCore(profile: ProfileInfo): CoreConnection {
    return this.connectionFor(profile.name) ?? this.#add(profile);
  }

  /** Forgets a core: the shell revokes this device there if it can. Its tabs stay, saying
   * the core was removed, until the user closes them. */
  async removeCore(name: string): Promise<boolean> {
    const c = this.connectionFor(name);
    if (!c || name === this.platform.home) return false;
    const r = await this.attempt('Cannot remove the core', () => this.platform.profiles.remove(name));
    if (!r) return false;
    c.stop();
    this.connections = this.connections.filter((x) => x !== c);
    for (const [key, stop] of this.#unwatch) {
      if (key.startsWith(`${name}/`)) {
        stop();
        this.#unwatch.delete(key);
      }
    }
    if (r.revoked) this.notify(`Removed ${c.label}`, 'success');
    else
      this.notify(
        `Removed ${c.label}, but the core could not be reached. On that machine, run \`kumikit devices revoke ${r.deviceId ?? ''}\`.`,
        'warning',
      );
    return true;
  }

  // ---- what plugins may contribute where (07-ui-plugins, requires.core) ----

  /** Whether a plugin's `requires.core` is met on a connection. */
  pluginAllowed(plugin: string, connection: string | undefined): boolean {
    const requires = this.clientPlugins.requiresOf(plugin);
    if (!requires || requires.length === 0) return true;
    const c = this.connectionFor(connection);
    return c !== undefined && meetsRequirements(requires, c.plugins);
  }

  /** The contributions to a slot that apply on a connection (the active tab's by default). */
  slotsIn<S extends Slot>(slot: S, connection: string | undefined = this.activeTab?.connection ?? this.connection.id): Entry<S>[] {
    return this.slots.in(slot).filter((e) => this.pluginAllowed(e.plugin, connection));
  }

  /** The renderer for an item kind on a connection. */
  rendererFor(kind: string, connection: string | undefined): Entry<'transcript.renderer'> | undefined {
    return this.slots.renderer(kind, (plugin) => this.pluginAllowed(plugin, connection));
  }

  /** Whether a command is offered now: kernel commands always, plugin ones only where
   * their `requires.core` is met. */
  commandAllowed = (c: Command): boolean => c.source === 'kernel' || this.pluginAllowed(c.source, this.connection.id);

  /** Links never navigate the app (06-client, UI rules): a link the markdown renderer
   * marked is copied, and any other link click is ignored. */
  guardLinks(doc: Document, clipboard: { writeText(t: string): Promise<void> } | undefined): () => void {
    const onClick = (e: MouseEvent) => {
      const a = (e.target as Element | null)?.closest?.('a[href]');
      if (!a) return;
      e.preventDefault();
      if (!a.hasAttribute('data-kk-link')) return;
      const href = a.getAttribute('href') ?? '';
      void (clipboard?.writeText(href) ?? Promise.reject(new Error('no clipboard'))).then(
        () => this.notify(`Link copied: ${href}`, 'success'),
        () => this.notify(`Link: ${href}`, 'info'),
      );
    };
    doc.addEventListener('click', onClick, true);
    doc.addEventListener('auxclick', onClick, true);
    return () => {
      doc.removeEventListener('click', onClick, true);
      doc.removeEventListener('auxclick', onClick, true);
    };
  }

  // ---- layout, sidebars & split panes ----

  get layoutRoot(): LayoutNode {
    return this.settings.value.layout;
  }

  get activePaneId(): string {
    return this.activePane.id;
  }

  get activePane(): LayoutLeaf {
    const s = this.settings.value;
    return findLeaf(s.layout, s.activePaneId) ?? firstLeaf(s.layout);
  }

  get paneCount(): number {
    return countLeaves(this.layoutRoot);
  }

  /** All tabs open across every pane. */
  get allTabs(): TabSpec[] {
    return allLeaves(this.layoutRoot).flatMap((l) => l.tabs);
  }

  get leftSidebarOpen(): boolean {
    return this.settings.value.leftSidebarOpen;
  }

  get leftSidebarWidth(): number {
    return this.settings.value.leftSidebarWidth;
  }

  get leftSidebarView(): LeftSidebarView {
    return this.settings.value.leftSidebarView;
  }

  get rightSidebarOpen(): boolean {
    return this.settings.value.rightSidebarOpen;
  }

  get rightSidebarWidth(): number {
    return this.settings.value.rightSidebarWidth;
  }

  get activeInspectorTab(): string | undefined {
    return this.settings.value.activeInspectorTab;
  }

  get openInspectorTabs(): string[] | undefined {
    return this.settings.value.openInspectorTabs;
  }

  toggleLeftSidebar(open?: boolean): void {
    this.settings.update({ leftSidebarOpen: open ?? !this.leftSidebarOpen });
  }

  setLeftSidebarWidth(width: number): void {
    this.settings.update({ leftSidebarWidth: Math.round(clamp(width, LEFT_MIN, LEFT_MAX)) });
    this.applyLayoutStyles();
  }

  setLeftSidebarView(view: LeftSidebarView): void {
    this.settings.update({ leftSidebarView: view });
  }

  toggleRightSidebar(open?: boolean): void {
    this.settings.update({ rightSidebarOpen: open ?? !this.rightSidebarOpen });
  }

  setRightSidebarWidth(width: number): void {
    this.settings.update({ rightSidebarWidth: Math.round(clamp(width, RIGHT_MIN, RIGHT_MAX)) });
    this.applyLayoutStyles();
  }

  /** Opens an inspector plugin tab (adding it to the open tabs if absent, or focusing it
   * if already open) and ensures the right sidebar is visible. */
  openInspectorPlugin(key: string): void {
    const current = this.openInspectorTabs ?? [];
    const next = current.includes(key) ? current : [...current, key];
    this.settings.update({ rightSidebarOpen: true, openInspectorTabs: next, activeInspectorTab: key });
  }

  selectInspectorTab(key: string): void {
    this.openInspectorPlugin(key);
  }

  /** Removes a tab from the right sidebar's open tabs. */
  closeInspectorTab(key: string, currentKeys?: string[]): void {
    const base = this.openInspectorTabs ?? currentKeys ?? [];
    const next = base.filter((k) => k !== key);
    const activeInspectorTab = this.activeInspectorTab === key ? next[next.length - 1] : this.activeInspectorTab;
    this.settings.update(
      activeInspectorTab !== undefined
        ? { openInspectorTabs: next, activeInspectorTab }
        : { openInspectorTabs: next, activeInspectorTab: '' },
    );
  }

  #commitLayout(layout: LayoutNode, activePaneId = this.activePaneId): void {
    const active = findLeaf(layout, activePaneId) ?? firstLeaf(layout);
    this.settings.update({
      layout,
      activePaneId: active.id,
      tabs: active.tabs,
      activeTab: active.activeTab,
    });
    this.applyLayoutStyles();
  }

  focusPane(paneId: string): void {
    const leaf = findLeaf(this.layoutRoot, paneId);
    if (!leaf) return;
    if (this.settings.value.activePaneId === leaf.id && this.main.kind === 'tab') return;
    this.#commitLayout(this.layoutRoot, leaf.id);
  }

  splitPane(direction: SplitDirection, paneId: string = this.activePaneId): void {
    const { root, newPaneId } = splitLeaf(this.layoutRoot, paneId, direction);
    this.#commitLayout(root, newPaneId);
    this.main = { kind: 'tab' };
  }

  closePane(paneId: string): void {
    if (this.paneCount <= 1) return;
    const { root, nextActiveId } = closeLeaf(this.layoutRoot, paneId);
    this.#commitLayout(root, paneId === this.activePaneId ? nextActiveId : this.activePaneId);
  }

  resizeSplit(splitId: string, ratio: number): void {
    this.#commitLayout(setSplitRatio(this.layoutRoot, splitId, ratio));
  }

  // ---- tabs (active pane by default) ----

  get tabs(): TabSpec[] {
    return this.activePane.tabs;
  }

  get activeIndex(): number {
    return clampTabIndex(this.tabs, this.activePane.activeTab);
  }

  get activeTab(): TabSpec | undefined {
    return this.tabs[this.activeIndex];
  }

  /** The open thread of the active tab. */
  get activeThread(): ThreadAddress | undefined {
    const t = this.activeTab;
    return isThreadTab(t) && t.thread ? { connection: t.connection, workspace: t.workspace, thread: t.thread } : undefined;
  }

  /** The workspace the active tab is in: a thread tab's, or a view's if it has one. */
  get activeWorkspace(): { connection: string; workspace: string } | undefined {
    const t = this.activeTab;
    return t?.workspace !== undefined ? { connection: t.connection, workspace: t.workspace } : undefined;
  }

  /** Opens (or focuses) the tab of a workspace on a core in a specific pane (active pane by default). */
  openTab(connection: string, workspace: string, thread?: string, paneId: string = this.activePaneId): void {
    const target = findLeaf(this.layoutRoot, paneId) ?? this.activePane;
    const tabs = [...target.tabs];
    let i = tabs.findIndex((t) => isThreadTab(t) && t.connection === connection && t.workspace === workspace);
    if (i < 0) {
      tabs.push({ connection, workspace });
      i = tabs.length - 1;
      this.#watch(connection, workspace);
    }
    if (thread) tabs[i] = { connection, workspace, thread };
    const next = updateLeaf(this.layoutRoot, target.id, (leaf) => ({ ...leaf, tabs, activeTab: i }));
    this.#commitLayout(next, target.id);
    this.main = { kind: 'tab' };
  }

  /** Clears a thread from every pane tab showing it (for example after archiving or deleting). */
  #clearThreadFromTabs(connection: string, workspace: string, threadId: string): void {
    let changed = false;
    const walk = (n: LayoutNode): LayoutNode => {
      if (n.kind === 'split') {
        const first = walk(n.first);
        const second = walk(n.second);
        return first === n.first && second === n.second ? n : { ...n, first, second };
      }
      const tabs = n.tabs.map((t) => {
        if (isThreadTab(t) && t.connection === connection && t.workspace === workspace && t.thread === threadId) {
          changed = true;
          return { connection: t.connection, workspace: t.workspace };
        }
        return t;
      });
      return changed ? { ...n, tabs } : n;
    };
    const next = walk(this.layoutRoot);
    if (changed) this.#commitLayout(next, this.activePaneId);
  }

  #subtreeIds(c: CoreConnection, workspace: string, rootId: string): string[] {
    const out = [rootId];
    const seen = new Set(out);
    const sides = Object.values(c.sideThreads).filter((t) => t.workspace === workspace);
    for (let i = 0; i < out.length; i++) {
      const pid = out[i];
      for (const s of sides) {
        if (s.parent === pid && !seen.has(s.id)) {
          seen.add(s.id);
          out.push(s.id);
        }
      }
    }
    return out;
  }

  /** Archives a thread (and its sub-threads), moving them into the sidebar's Archived section. */
  async archiveThread(connection: string, workspace: string, threadId: string): Promise<boolean> {
    const c = this.connectionFor(connection);
    if (!c) return false;
    const ok = await this.attempt('Cannot archive thread', () => c.call('thread.archive', { thread: threadId }));
    if (!ok) return false;
    for (const id of this.#subtreeIds(c, workspace, threadId)) {
      const existing = (c.threads[workspace] ?? []).find((t) => t.id === id) ?? c.sideThreads[id];
      if (existing) c.noteThread({ ...existing, status: 'archived' });
      this.#clearThreadFromTabs(connection, workspace, id);
    }
    this.notify('Thread archived', 'info');
    return true;
  }

  /** Restores an archived thread (and any archived sub-threads via workspace events) back into its workspace. */
  async unarchiveThread(connection: string, workspace: string, threadId: string): Promise<boolean> {
    const c = this.connectionFor(connection);
    if (!c) return false;
    const res = await this.attempt('Cannot unarchive thread', () => c.call('thread.unarchive', { thread: threadId }));
    if (!res) return false;
    c.noteThread(res.thread);
    this.notify('Thread restored', 'success');
    return true;
  }

  /** Opens an in-app confirmation dialog. */
  confirm(options: {
    title: string;
    message: string;
    detail?: string;
    confirmLabel: string;
    tone?: 'danger' | 'primary';
    onConfirm: () => Promise<void> | void;
    onCancel?: () => void;
  }): void {
    this.dialog = { kind: 'confirm', ...options };
  }

  /** Opens the rename dialog for a thread, prefilled with its current title. */
  renameThread(address: ThreadAddress, title: string): void {
    this.dialog = { kind: 'rename-thread', address, title };
  }

  /**
   * Saves a thread's title as the user's own: the agent's suggestions no longer replace
   * it (ADR 0030). Returns `true` when it was saved.
   */
  async saveThreadTitle(address: ThreadAddress, title: string): Promise<boolean> {
    const trimmed = title.trim();
    if (!trimmed) return false;
    const saved = await this.attempt('Cannot rename thread', () =>
      this.threads.update(address, { title: trimmed }),
    );
    if (!saved) return false;
    this.notify('Thread renamed', 'success');
    return true;
  }

  /** Removes every tab of a deleted workspace across all split panes, closing empty secondary panes. */
  #removeWorkspaceFromTabs(connection: string, workspace: string): void {
    let changed = false;
    const walk = (n: LayoutNode): LayoutNode => {
      if (n.kind === 'split') {
        const first = walk(n.first);
        const second = walk(n.second);
        return first === n.first && second === n.second ? n : { ...n, first, second };
      }
      const tabs = n.tabs.filter((t) => !(t.connection === connection && t.workspace === workspace));
      if (tabs.length === n.tabs.length) return n;
      changed = true;
      return { ...n, tabs, activeTab: clampTabIndex(tabs, n.activeTab) };
    };
    let root = walk(this.layoutRoot);
    if (!changed) return;
    let activeId = this.activePaneId;
    for (const leaf of allLeaves(root)) {
      if (leaf.tabs.length === 0 && allLeaves(root).length > 1) {
        const closed = closeLeaf(root, leaf.id);
        root = closed.root;
        if (activeId === leaf.id) activeId = closed.nextActiveId;
      }
    }
    this.#commitLayout(root, activeId);
  }

  /** Permanently deletes a workspace and all its threads from Kumikit, closing its tabs. */
  async deleteWorkspace(connection: string, workspace: string): Promise<boolean> {
    const c = this.connectionFor(connection);
    if (!c) return false;
    const isChat = c.workspaces.find((w) => w.id === workspace)?.kind === 'chat';
    const ok = await this.attempt(isChat ? 'Cannot delete chats' : 'Cannot delete project', () =>
      c.call('workspace.delete', { workspace }),
    );
    if (!ok) return false;
    const key = `${connection}/${workspace}`;
    const stop = this.#unwatch.get(key);
    if (stop) {
      stop();
      this.#unwatch.delete(key);
    }
    c.removeWorkspace(workspace);
    this.#removeWorkspaceFromTabs(connection, workspace);
    this.notify(isChat ? 'Chats deleted' : 'Project deleted', 'info');
    return true;
  }

  /** Permanently deletes a thread and removes it from all open panes. */
  async deleteThread(connection: string, workspace: string, threadId: string): Promise<boolean> {
    const c = this.connectionFor(connection);
    if (!c) return false;
    const ok = await this.attempt('Cannot delete thread', () => c.call('thread.delete', { thread: threadId }));
    if (!ok) return false;
    c.removeThread(workspace, threadId);
    this.#clearThreadFromTabs(connection, workspace, threadId);
    this.notify('Thread deleted', 'info');
    return true;
  }

  #confirmDirtyClose(tab: ViewTab, onConfirm: () => void): void {
    const title = this.viewTitle(tab);
    this.confirm({
      title: `Close ${title}?`,
      message: `${title} has changes that are not saved. Closing the tab loses them.`,
      confirmLabel: 'Close',
      tone: 'danger',
      onConfirm,
    });
  }

  #mapThreadTab(root: LayoutNode, paneId: string, ownerKey: string, fn: (t: ThreadTab) => ThreadTab, activate = false): LayoutNode {
    return updateLeaf(root, paneId, (l) => {
      const idx = l.tabs.findIndex((t) => isThreadTab(t) && tabKey(t) === ownerKey);
      if (idx < 0) return l;
      const next = fn(l.tabs[idx] as ThreadTab);
      if (next === l.tabs[idx] && !activate) return l;
      return { ...l, tabs: l.tabs.map((t, i) => (i === idx ? next : t)), ...(activate ? { activeTab: idx } : {}) };
    });
  }

  #detachAttached(root: LayoutNode, paneId: string, ownerKey: string, key: string): LayoutNode {
    return this.#mapThreadTab(root, paneId, ownerKey, (t) => {
      if (!t.splits) return t;
      const splits = removeAttachedView(t.splits, key);
      if (splits) return { ...t, splits };
      const { splits: _r, ...rest } = t;
      return rest;
    });
  }

  /** Closes a tab; a dirty view asks first. */
  closeTab(index: number, paneId: string = this.activePaneId): void {
    const target = findLeaf(this.layoutRoot, paneId) ?? this.activePane;
    const tab = target.tabs[index];
    if (isViewTab(tab) && this.viewState[tab.key]?.dirty) {
      this.#confirmDirtyClose(tab, () => this.#closeTabNow(target.id, tab.key));
      return;
    }
    if (tab) this.#closeTabNow(target.id, tabKey(tab));
  }

  /** Closes the tab with this key in a pane (the tab may have moved since a dialog asked). */
  #closeTabNow(paneId: string, key: string): void {
    const target = findLeaf(this.layoutRoot, paneId);
    if (!target) return;
    const at = target.tabs.findIndex((t) => tabKey(t) === key);
    if (at < 0) return;
    const gone = target.tabs[at];
    if (isViewTab(gone)) {
      this.#forgetView(gone.key);
    } else if (isThreadTab(gone) && gone.splits) {
      for (const v of attachedViews(gone.splits)) this.#forgetView(v.key);
    }
    const tabs = target.tabs.filter((_, i) => i !== at);
    if (tabs.length === 0 && this.paneCount > 1) {
      this.closePane(target.id);
      return;
    }
    const activeTab = clampTabIndex(tabs, target.activeTab);
    const next = updateLeaf(this.layoutRoot, target.id, (leaf) => ({ ...leaf, tabs, activeTab }));
    this.#commitLayout(next, this.activePaneId);
  }

  /** Reorders a tab within its pane (optionally activating it). */
  reorderTabInPane(paneId: string, key: string, toIndex: number, activate = false): void {
    const leaf = findLeaf(this.layoutRoot, paneId);
    const from = leaf ? leaf.tabs.findIndex((t) => tabKey(t) === key) : -1;
    if (!leaf || from < 0) return;
    const moved = reorderTabs(leaf.tabs, activate ? from : leaf.activeTab, from, toIndex);
    this.#commitLayout(
      updateLeaf(this.layoutRoot, paneId, (l) => ({ ...l, tabs: moved.tabs, activeTab: moved.activeTab })),
      paneId,
    );
    if (activate) this.main = { kind: 'tab' };
  }

  /** Resizes an attached split divider inside a `ThreadTab`. */
  resizeAttachedSplit(paneId: string, ownerKey: string, splitId: string, ratio: number): void {
    const next = this.#mapThreadTab(this.layoutRoot, paneId, ownerKey, (t) => {
      if (!t.splits) return t;
      const splits = setAttachedSplitRatio(t.splits, splitId, ratio);
      return splits === t.splits ? t : { ...t, splits };
    });
    if (next === this.layoutRoot) return;
    this.#commitLayout(next, this.activePaneId);
    this.applyLayoutStyles();
  }

  #resolveDraggedTab(source: DragSource): TabSpec | undefined {
    return source.kind === 'tab'
      ? findLeaf(this.layoutRoot, source.paneId)?.tabs.find((t) => tabKey(t) === source.key)
      : source.kind === 'attached'
        ? viewTabs(this.layoutRoot).find((v) => v.tab.key === source.key)?.tab
        : undefined;
  }

  /** Validates whether dropping `source` on `target` is allowed. */
  canDropTab(source: DragSource, target: DropTarget): { ok: boolean; reason?: string } {
    const tab = this.#resolveDraggedTab(source);
    if (target.kind === 'right-sidebar') {
      return tab && isViewTab(tab) && this.moveTargets(`${tab.plugin}/${tab.view}`).includes('inspector.tab')
        ? { ok: true }
        : { ok: false, reason: 'Cannot move to right sidebar' };
    }
    if (source.kind === 'inspector') {
      return this.moveTargets(source.contribution).includes('view')
        ? { ok: true }
        : { ok: false, reason: 'Cannot move to main area' };
    }
    const dest = tab ? findLeaf(this.layoutRoot, target.paneId) : undefined;
    if (!tab || !dest) return { ok: false };
    const dupWs = isThreadTab(tab) && target.paneId !== source.paneId && dest.tabs.some((t) => tabKey(t) === tabKey(tab));
    if (target.kind === 'tabbar' || target.zone === 'center') {
      return dupWs ? { ok: false, reason: 'Already open in this pane' } : { ok: true };
    }
    const active = dest.tabs[clampTabIndex(dest.tabs, dest.activeTab)];
    if (isViewTab(tab) && isThreadTab(active)) {
      if (source.kind === 'attached' && source.key === target.subLeaf) return { ok: false };
      const scope = this.viewEntry(tab)?.contribution.scope;
      const isGlobal =
        scope === 'global' ||
        (scope !== 'workspace' && !((this.clientPlugins.requiresOf(tab.plugin)?.length ?? 0) > 0 && tab.workspace !== undefined));
      if (isGlobal || (tab.connection === active.connection && tab.workspace === active.workspace)) return { ok: true };
      const wsName =
        this.connectionFor(tab.connection)?.workspaces.find((w) => w.id === tab.workspace)?.name ?? tab.workspace ?? 'another project';
      return { ok: false, reason: `Belongs to ${wsName}` };
    }
    return source.kind === 'tab' && source.paneId === target.paneId && dest.tabs.length < 2 ? { ok: false } : { ok: true };
  }

  /** Performs a validated tab drag-and-drop operation. */
  executeTabDrop(source: DragSource, target: DropTarget): void {
    if (!this.canDropTab(source, target).ok) return;
    if (target.kind === 'right-sidebar') {
      const tab = this.#resolveDraggedTab(source);
      if (tab && isViewTab(tab)) this.moveContribution(`${tab.plugin}/${tab.view}`, 'inspector.tab');
      return;
    }
    if (source.kind === 'inspector') {
      const c = source.contribution;
      const slash = c.indexOf('/');
      const e = slash > 0 ? this.#placeable(c) : undefined;
      if (!e) return;
      const { [c]: _old, ...rest } = this.settings.value.placements;
      this.settings.update({ placements: 'view' === e.slot ? rest : { ...rest, [c]: 'view' } });
      this.closeInspectorTab(c);
      const key = this.openView(c.slice(0, slash), c.slice(slash + 1), undefined, { pane: { pane: target.paneId } });
      const created = viewTabs(this.layoutRoot).find((v) => v.tab.key === key);
      if (!created) return;
      if (target.kind === 'tabbar') this.reorderTabInPane(created.pane, key, target.insertIndex, true);
      else if (target.zone !== 'center') this.executeTabDrop({ kind: 'tab', paneId: created.pane, key }, target);
      return;
    }
    const tab = this.#resolveDraggedTab(source);
    if (!tab) return;
    if (target.kind === 'tabbar' && source.kind === 'tab' && source.paneId === target.paneId) {
      const from = findLeaf(this.layoutRoot, target.paneId)?.tabs.findIndex((t) => tabKey(t) === source.key) ?? -1;
      if (from >= 0) this.reorderTabInPane(target.paneId, source.key, target.insertIndex > from ? target.insertIndex - 1 : target.insertIndex, true);
      return;
    }
    if (target.kind === 'pane' && target.zone === 'center' && source.kind === 'tab' && source.paneId === target.paneId) return;

    const destBefore = findLeaf(this.layoutRoot, target.paneId);
    let root =
      source.kind === 'attached'
        ? this.#detachAttached(this.layoutRoot, source.paneId, source.ownerKey, source.key)
        : (() => {
            const src = findLeaf(this.layoutRoot, source.paneId);
            if (!src) return this.layoutRoot;
            const tabs = src.tabs.filter((t) => tabKey(t) !== source.key);
            return tabs.length === 0 && countLeaves(this.layoutRoot) > 1
              ? closeLeaf(this.layoutRoot, source.paneId).root
              : updateLeaf(this.layoutRoot, source.paneId, (l) => ({ ...l, tabs, activeTab: clampTabIndex(tabs, l.activeTab) }));
          })();
    const dest = findLeaf(root, target.paneId);
    if (!destBefore || !dest) return;

    if (target.kind === 'tabbar' || target.zone === 'center') {
      const at = target.kind === 'tabbar' ? Math.max(0, Math.min(target.insertIndex, dest.tabs.length)) : dest.tabs.length;
      this.#commitLayout(
        updateLeaf(root, target.paneId, (l) => ({ ...l, tabs: [...l.tabs.slice(0, at), tab, ...l.tabs.slice(at)], activeTab: at })),
        target.paneId,
      );
    } else {
      const activeDest = destBefore.tabs[clampTabIndex(destBefore.tabs, destBefore.activeTab)];
      if (isViewTab(tab) && isThreadTab(activeDest)) {
        const pinned: ViewTab = tab.preview ? { ...tab, preview: undefined } : tab;
        root = this.#mapThreadTab(
          root,
          target.paneId,
          tabKey(activeDest),
          (owner) => ({ ...owner, splits: attachViewToThread(owner.splits, target.subLeaf ?? 'thread', pinned, target.zone as SplitEdge, root) }),
          true,
        );
        this.#commitLayout(root, target.paneId);
      } else {
        const split = splitLeafWithTab(root, target.paneId, target.zone, tab);
        this.#commitLayout(split.root, split.newPaneId);
      }
    }
    this.applyLayoutStyles();
    this.main = { kind: 'tab' };
  }

  /** Moves a tab out of its pane into a new split next to it. A pane's only tab stays. */
  moveTabToSplit(key: string, paneId: string = this.activePaneId, direction: SplitDirection = 'horizontal'): void {
    const leaf = findLeaf(this.layoutRoot, paneId);
    const tab = leaf?.tabs.find((t) => tabKey(t) === key);
    if (!leaf || !tab || leaf.tabs.length < 2) return;
    const split = splitLeafWithTab(this.layoutRoot, leaf.id, direction === 'horizontal' ? 'right' : 'bottom', tab);
    const root = updateLeaf(split.root, leaf.id, (l) => {
      const tabs = l.tabs.filter((t) => tabKey(t) !== key);
      return { ...l, tabs, activeTab: clampTabIndex(tabs, l.activeTab) };
    });
    this.#commitLayout(root, split.newPaneId);
    this.main = { kind: 'tab' };
  }

  /** Closes every other tab of a pane; views with unsaved changes stay open. */
  closeOtherTabs(key: string, paneId: string = this.activePaneId): void {
    const leaf = findLeaf(this.layoutRoot, paneId);
    if (!leaf || !leaf.tabs.some((t) => tabKey(t) === key)) return;
    const keep = (t: TabSpec) => tabKey(t) === key || (isViewTab(t) && this.viewState[t.key]?.dirty === true);
    const tabs = leaf.tabs.filter(keep);
    for (const t of leaf.tabs) if (!keep(t) && isViewTab(t)) this.#forgetView(t.key);
    const activeTab = Math.max(0, tabs.findIndex((t) => tabKey(t) === key));
    this.#commitLayout(updateLeaf(this.layoutRoot, leaf.id, (l) => ({ ...l, tabs, activeTab })), leaf.id);
    if (tabs.length > 1) this.notify('Tabs with unsaved changes were left open.', 'info');
  }

  selectTab(index: number, paneId: string = this.activePaneId): void {
    const target = findLeaf(this.layoutRoot, paneId) ?? this.activePane;
    const activeTab = clampTabIndex(target.tabs, index);
    const next = updateLeaf(this.layoutRoot, target.id, (leaf) => ({ ...leaf, activeTab }));
    this.#commitLayout(next, target.id);
    this.main = { kind: 'tab' };
  }

  #watch(connection: string, workspace: string): void {
    const key = `${connection}/${workspace}`;
    const c = this.connectionFor(connection);
    if (c && !this.#unwatch.has(key)) this.#unwatch.set(key, c.watchWorkspace(workspace));
  }

  // ---- view tabs (ADR 0039) ----

  /** The `view` contribution a view tab shows, if its plugin registered it (and its
   * `requires.core` is met on the tab's core). */
  viewEntry(tab: Pick<ViewTab, 'plugin' | 'view' | 'connection'>): Entry<'view'> | undefined {
    return this.slotsIn('view', tab.connection).find((e) => e.plugin === tab.plugin && e.contribution.id === tab.view);
  }

  /** A view tab's title: the one the view set, else the contribution's, else its id. */
  viewTitle(tab: ViewTab): string {
    return tab.title ?? this.viewEntry(tab)?.contribution.title ?? tab.view;
  }

  /** Registers a mounted thread composer so plugins and panels can insert text into it
   * (`ctx.composer.register`, UI SDK 0.1.14). General registry; names no plugin. */
  registerComposer(address: ThreadAddress, handler: ComposerHandler): Dispose {
    const key = `${address.connection}/${address.workspace}/${address.thread}`;
    this.#composers.set(key, handler);
    return () => {
      if (this.#composers.get(key) === handler) this.#composers.delete(key);
    };
  }

  /** Inserts `text` at the caret of the composer for `address` (default: the focused
   * thread tab's composer) without sending. Returns `false` when no matching composer is
   * mounted (`ctx.composer.insert`, UI SDK 0.1.14). */
  insertIntoComposer(text: string, address?: ThreadAddress): boolean {
    let target = address;
    if (!target) {
      const tab = this.activeTab;
      if (isThreadTab(tab) && tab.thread) {
        target = { connection: tab.connection, workspace: tab.workspace, thread: tab.thread };
      }
    }
    if (!target) return false;
    const key = `${target.connection}/${target.workspace}/${target.thread}`;
    const handler = this.#composers.get(key);
    if (!handler) return false;
    handler.insert(text);
    return true;
  }

  /**
   * Opens a new instance of a plugin's view as a tab and returns its key. It acts for the
   * active tab's core and workspace unless `options` names others. `pane` is the active pane,
   * a new split of it, or a pane by id.
   */
  openView(
    plugin: string,
    view: string,
    args?: unknown,
    options: {
      pane?: ViewPane;
      connection?: string;
      workspace?: string;
      thread?: string;
      reuse?: boolean;
      preview?: boolean;
    } = {},
  ): string {
    const cur = this.activeTab;
    const connection = options.connection ?? cur?.connection ?? this.connection.id;
    const workspace = options.workspace ?? (options.connection === undefined ? this.activeWorkspace?.workspace : undefined);
    const thread = options.thread ?? (cur?.thread && cur.connection === connection && cur.workspace === workspace ? cur.thread : undefined);
    const sameViews = viewTabs(this.layoutRoot).filter(
      ({ tab }) => tab.plugin === plugin && tab.view === view && tab.connection === connection && tab.workspace === workspace,
    );

    if (this.slotsIn('view', connection).some((e) => e.plugin === plugin && e.contribution.id === view && e.contribution.singleton === true)) {
      if (sameViews[0]) {
        this.focusView(sameViews[0].tab.key);
        return sameViews[0].tab.key;
      }
    }

    if (options.reuse || options.preview) {
      const want = JSON.stringify(jsonClone(args) ?? null);
      const open = sameViews.find(({ tab }) => tab.thread === thread && JSON.stringify(tab.args ?? null) === want);
      if (open) {
        if (!options.preview && open.tab.preview) this.pinViewTab(open.tab.key);
        this.focusView(open.tab.key);
        return open.tab.key;
      }
    }

    if (options.preview) {
      const prev = sameViews.find(({ tab }) => tab.preview === true && !this.viewState[tab.key]?.dirty);
      if (prev) {
        const clonedArgs = jsonClone(args);
        this.#setViewTab(prev.tab.key, (tab) => {
          const { title: _oldTitle, args: _oldArgs, thread: _oldThread, ...rest } = tab;
          return {
            ...rest,
            preview: true,
            ...(thread !== undefined ? { thread } : {}),
            ...(clonedArgs !== undefined ? { args: clonedArgs } : {}),
          };
        });
        notifyPanelArgs(prev.tab.key, clonedArgs);
        this.focusView(prev.tab.key);
        return prev.tab.key;
      }
    }

    let root = this.layoutRoot;
    let paneId = this.activePaneId;
    const pane = options.pane ?? 'active';
    if (pane === 'split') {
      const split = splitLeaf(root, paneId, 'horizontal');
      root = updateLeaf(split.root, split.newPaneId, (l) => ({ ...l, tabs: [] }));
      paneId = split.newPaneId;
    } else if (pane !== 'active' && findLeaf(root, pane.pane)) {
      paneId = pane.pane;
    }
    const key = nextViewKey(root);
    const tab: ViewTab = { kind: 'view', key, plugin, view, connection };
    if (workspace !== undefined) tab.workspace = workspace;
    if (thread !== undefined) tab.thread = thread;
    if (args !== undefined) tab.args = jsonClone(args);
    if (options.preview) tab.preview = true;
    root = updateLeaf(root, paneId, (l) => ({ ...l, tabs: [...l.tabs, tab], activeTab: l.tabs.length }));
    this.#commitLayout(root, paneId);
    this.main = { kind: 'tab' };
    return key;
  }

  /** Pins a preview view tab so future single-clicks open in a separate preview tab. */
  pinViewTab(key: string): void {
    this.#setViewTab(key, (tab) => {
      if (!tab.preview) return tab;
      const { preview: _p, ...rest } = tab;
      return rest;
    });
  }

  /** Opens a registered view for a plugin: `ctx.ui.openView`, the bridge and `view.open`. */
  openPluginView(
    plugin: string,
    view: string,
    args?: unknown,
    options: {
      pane?: 'active' | 'split';
      reuse?: boolean;
      preview?: boolean;
      connection?: string;
      workspace?: string;
      thread?: string;
    } = {},
  ): string {
    const registered = this.slots.in('view').some((e) => e.plugin === plugin && e.contribution.id === view);
    if (!registered) {
      // If the user moved this placeable view to the inspector or left sidebar, focus it there.
      const contribKey = `${plugin}/${view}`;
      if (this.slots.in('inspector.tab').some((e) => e.plugin === plugin && e.contribution.id === view)) {
        this.openInspectorPlugin(contribKey);
        return '';
      }
      if (this.slots.in('sidebar.section').some((e) => e.plugin === plugin && e.contribution.id === view)) {
        this.toggleLeftSidebar(true);
        return '';
      }
      throw new Error(`${plugin} has no view ${view}`);
    }
    return this.openView(plugin, view, args, { ...options, pane: options.pane === 'split' ? 'split' : 'active' });
  }

  /** Tells the core which thread the active tab shows (`client.focus`), so agent tools
   * served here reach the window that shows the calling thread (ADR 0051). Call once. */
  #watchFocus(): void {
    $effect.root(() => {
      $effect(() => {
        const t = this.activeThread;
        const focus = t ? { connection: t.connection, thread: t.thread } : undefined;
        untrack(() => this.clientTools.focus(focus, this.connections));
      });
    });
  }

  /** One palette entry per registered view ("Open <title>"), offered where its plugin's
   * `requires.core` is met; follows the slot registry. Call once. */
  #watchViewCommands(): void {
    let registered: (() => void)[] = [];
    $effect.root(() => {
      $effect(() => {
        const views = this.slots.in('view');
        untrack(() => {
          for (const d of registered) d();
          registered = views
            .filter((e) => e.contribution.palette !== false)
            .map((e) =>
              this.commands.register(
                { id: `view.open:${e.plugin}/${e.contribution.id}`, title: `Open ${e.contribution.title}` },
                () => this.openView(e.plugin, e.contribution.id),
                e.plugin,
              ),
            );
        });
      });
    });
  }

  /** Focuses a view tab by key; returns whether it is open. */
  focusView(key: string): boolean {
    const found = viewTabs(this.layoutRoot).find((v) => v.tab.key === key);
    if (!found) return false;
    this.selectTab(found.index, found.pane);
    return true;
  }

  /** Closes a view tab by key (top-level or attached to a `ThreadTab`). */
  closeView(key: string, askIfDirty = false): void {
    const found = viewTabs(this.layoutRoot).find((v) => v.tab.key === key);
    if (!found) return;
    if (askIfDirty && this.viewState[key]?.dirty) {
      this.#confirmDirtyClose(found.tab, () => this.closeView(key));
      return;
    }
    if (found.attachedTo !== undefined) {
      this.#forgetView(key);
      this.#commitLayout(this.#detachAttached(this.layoutRoot, found.pane, found.attachedTo, key), this.activePaneId);
      this.applyLayoutStyles();
      return;
    }
    this.#closeTabNow(found.pane, key);
  }

  #setViewTab(key: string, fn: (tab: ViewTab) => ViewTab): void {
    const next = updateViewTab(this.layoutRoot, key, fn);
    if (next !== this.layoutRoot) this.#commitLayout(next, this.activePaneId);
  }

  #setViewState(key: string, change: ViewState): void {
    if (!viewTabs(this.layoutRoot).some((v) => v.tab.key === key)) return;
    const was = this.viewState[key] ?? {};
    if (Object.entries(change).every(([k, v]) => was[k as keyof ViewState] === v)) return;
    this.viewState = { ...this.viewState, [key]: { ...was, ...change } };
  }

  #forgetView(key: string): void {
    if (!(key in this.viewState)) return;
    const { [key]: _gone, ...rest } = this.viewState;
    this.viewState = rest;
  }

  /** The handle a mounted view changes its own tab with. Calls after the tab closed do nothing. */
  viewHandle(key: string): ViewHandle {
    return {
      key,
      setTitle: (title) => {
        const t = String(title).slice(0, 200);
        this.#setViewTab(key, (tab) => (tab.title === t ? tab : { ...tab, title: t }));
      },
      setStatus: (status) => {
        if (status === 'idle' || status === 'running' || status === 'attention') this.#setViewState(key, { status });
      },
      setDirty: (dirty) => {
        if (dirty === true) this.pinViewTab(key);
        this.#setViewState(key, { dirty: dirty === true });
      },
      setArgs: (args) => {
        const a = jsonClone(args);
        this.#setViewTab(key, (tab) => {
          const { args: _old, ...rest } = tab;
          return a === undefined ? rest : { ...rest, args: a };
        });
      },
      setCaptureKeys: (capture) => this.#setViewState(key, { captureKeys: capture === true }),
      close: () => this.closeView(key),
    };
  }

  /** Whether a keyboard event should bypass global Kumikit shortcuts because a view tab
   * with `setCaptureKeys(true)` currently holds focus (ADR 0041). */
  isCapturingKeys(target?: EventTarget | null): boolean {
    if (this.main.kind !== 'tab' || this.dialog) return false;
    const el = target instanceof Element ? target : this.#doc?.activeElement ?? null;
    const host = el?.closest?.('[data-view-key]');
    const key = host?.getAttribute('data-view-key');
    if (!key) return false;
    return this.viewState[key]?.captureKeys === true;
  }

  /** Escape chord (`Ctrl+Shift+Escape`): blurs any capturing view (including an iframe)
   * and opens the command palette so keyboard users always have a way back to Kumikit. */
  releaseKeyCapture(): void {
    const active = this.#doc?.activeElement;
    if (active instanceof HTMLElement) active.blur();
    this.dialog = { kind: 'palette' };
  }

  /** The props a view tab is mounted with. Built once per mount, so the view's own calls
   * (`setArgs`, `setTitle`) do not remount it. */
  viewProps(tab: ViewTab): ViewProps {
    const props: ViewProps = {
      connection: this.pluginConnection(tab.connection),
      view: this.viewHandle(tab.key),
      placement: 'view',
    };
    if (tab.args !== undefined) props.args = jsonClone(tab.args);
    if (tab.workspace !== undefined) props.workspace = tab.workspace;
    if (tab.thread !== undefined) props.thread = tab.thread;
    return props;
  }

  /** The active tab's core and workspace as plugins get them (`WorkspaceProps`), with or
   * without a thread. */
  workspaceProps(placement: Placement = 'sidebar.section'): WorkspaceProps {
    const ws = this.activeWorkspace;
    const props: WorkspaceProps = { connection: this.pluginConnection(this.activeTab?.connection), placement };
    if (ws) props.workspace = ws.workspace;
    return props;
  }

  /** An inspector tab's props: the workspace's, and the open thread's address. */
  inspectorProps(): InspectorProps {
    const thread = this.activeThread;
    const props: InspectorProps = this.workspaceProps('inspector.tab');
    if (thread) props.address = thread;
    return props;
  }

  // ---- placements (ADR 0039) ----

  /** The registered contribution `<plugin>/<id>` to a placeable slot, if any. */
  #placeable(key: string): Entry | undefined {
    return this.slots.entries.find((e) => entryKey(e) === key && placementsOf(e).length > 0);
  }

  /** Where else a contribution may be moved to, in menu order; empty if it cannot move. */
  moveTargets(key: string): Placement[] {
    const e = this.#placeable(key);
    if (!e) return [];
    const here = this.slots.placeOf(e);
    const places = placementsOf(e);
    return PLACEMENTS.filter((p) => p !== here && places.includes(p));
  }

  /**
   * Moves a contribution to another of its placements and shows it there; saved per
   * client. Its view tabs close when it leaves the main area, and its inspector tab when
   * it leaves the right sidebar.
   */
  moveContribution(key: string, to: Placement): void {
    const e = this.#placeable(key);
    if (!e || !this.moveTargets(key).includes(to)) return;
    const from = this.slots.placeOf(e);
    const id = (e.contribution as { id: string }).id;
    if (from === 'view') {
      for (const v of viewTabs(this.layoutRoot)) if (v.tab.plugin === e.plugin && v.tab.view === id) this.closeView(v.tab.key);
    }
    const { [key]: _old, ...rest } = this.settings.value.placements;
    this.settings.update({ placements: to === e.slot ? rest : { ...rest, [key]: to } });
    if (from === 'inspector.tab') this.closeInspectorTab(key);
    if (to === 'inspector.tab') this.openInspectorPlugin(key);
    else if (to === 'sidebar.section') this.toggleLeftSidebar(true);
    else this.openView(e.plugin, id);
  }

    /** A connection as the UI SDK shows it to plugins: the active tab's by default.
   * Inline plugins run in the page, so this is not a security boundary; the limits for
   * sandboxed panels come with them (M4). */
  pluginConnection(id?: string): Connection {
    const c = this.connectionFor(id) ?? this.connection;
    return {
      id: c.id,
      get ready() {
        return c.ready;
      },
      get protocol() {
        return c.hello?.protocol;
      },
      call: c.call.bind(c),
      subscribe: (topic, after, fn) => c.subscribe(topic, after, fn),
      models: (provider) => c.models(provider),
    };
  }

  // ---- web pages and core ports (ADR 0042) ----

  #webviews: PluginWebviews | undefined;

  /** The plugins' open web pages, once one was opened. */
  get webviews(): PluginWebviews | undefined {
    return this.#webviews;
  }

  #uiGrant(plugin: string, grant: 'webview' | 'ports' | 'automate'): boolean {
    const ui = this.clientPlugins.plugins.find((p) => p.entry.id === plugin)?.manifest.ui;
    return ui?.[grant] === true;
  }

  /** `ctx.ui.webview`: a page over `el` in a native child webview, for a plugin whose
   * manifest has `webview = true`; undefined where there are none (a browser). */
  openWebview(plugin: string, el: HTMLElement, options: WebviewOptions): WebviewHandle | undefined {
    const platform = this.platform.webviews;
    if (!platform) return undefined;
    if (!this.#uiGrant(plugin, 'webview')) {
      this.notify(`${plugin}: showing web pages needs \`webview = true\` in the plugin's [ui] section`, 'warning');
      return undefined;
    }
    this.#webviews ??= new PluginWebviews(platform, (p, m) => this.notify(`${p}: ${m}`, 'warning'));
    return this.#webviews.open(plugin, el, options, this.#uiGrant(plugin, 'automate'));
  }

  /** `ctx.ui.openPort`: makes a loopback port on a core's machine reachable here, for a
   * plugin whose manifest has `ports = true`. Undefined where nothing can listen. */
  async openPort(plugin: string, port: number, connection?: string): Promise<PortProxy | undefined> {
    if (!this.#uiGrant(plugin, 'ports')) {
      this.notify(`${plugin}: opening core ports needs \`ports = true\` in the plugin's [ui] section`, 'warning');
      return undefined;
    }
    if (!Number.isInteger(port) || port < 1 || port > 65535) throw new RangeError(`not a port: ${String(port)}`);
    const c = this.connectionFor(connection ?? this.activeTab?.connection) ?? this.connection;
    const opened = await c.call('proxy.open', { port });
    const close = async () => {
      await c.unservePort(opened.id).catch(() => {});
      await c.call('proxy.close', { id: opened.id }).catch(() => {});
    };
    let url: string | undefined;
    try {
      url = await c.servePort(opened.id, port, opened.ticket);
    } catch (e) {
      await close();
      throw e;
    }
    if (url === undefined) {
      await close();
      return undefined;
    }
    let closed = false;
    return {
      url,
      close: async () => {
        if (closed) return;
        closed = true;
        await close();
      },
    };
  }

  /** `ctx.ui.listPorts`: the ports listening on a core's machine (`proxy.listeners`), for a
   * plugin whose manifest has `ports = true` (ADR 0051). */
  async listPorts(plugin: string, connection?: string): Promise<PortListener[]> {
    if (!this.#uiGrant(plugin, 'ports')) {
      throw new Error(`${plugin}: listing core ports needs \`ports = true\` in the plugin's [ui] section`);
    }
    const c = this.connectionFor(connection ?? this.activeTab?.connection) ?? this.connection;
    return (await c.call('proxy.listeners', {})).listeners;
  }

  // ---- external links (ADR 0039) ----

  /**
   * Opens a plugin's link outside the app: the system browser on the desktop, a new tab in
   * the browser client. Only `https`, or `http` on this machine (`localhost`, `127.0.0.1`,
   * `[::1]`), without a user name or password in it. The first link a plugin opens to a
   * host shows its whole URL and asks; the answer "Open" is remembered for that plugin
   * and host. Resolves with whether the link was opened.
   */
  async openExternal(plugin: string, url: string): Promise<boolean> {
    const target = externalUrl(url);
    if (!target) {
      this.notify(`${plugin}: links must be https (or http on this computer): ${String(url).slice(0, 200)}`, 'warning');
      return false;
    }
    const open = this.platform.openExternal;
    if (!open) {
      this.notify(`Links cannot be opened here: ${target.href}`, 'warning');
      return false;
    }
    const go = async () => {
      try {
        await open(target.href);
        return true;
      } catch (e) {
        this.notify(`Cannot open the link: ${e instanceof Error ? e.message : String(e)}`, 'danger');
        return false;
      }
    };
    const known = this.settings.value.externalHosts[plugin] ?? [];
    if (known.includes(target.host)) return go();
    const name = this.clientPlugins.plugins.find((p) => p.entry.id === plugin)?.manifest.name ?? plugin;
    return new Promise<boolean>((resolve) => {
      this.confirm({
        title: `Open a link to ${target.host}?`,
        message: `${name} wants to open this link in your browser. Links it opens to ${target.host} later open without asking.`,
        detail: target.href,
        confirmLabel: 'Open',
        tone: 'primary',
        onConfirm: async () => {
          const all = this.settings.value.externalHosts;
          this.settings.update({ externalHosts: { ...all, [plugin]: [...new Set([...(all[plugin] ?? []), target.host])] } });
          resolve(await go());
        },
        onCancel: () => resolve(false),
      });
    });
  }

  // ---- actions ----

  notify(message: string, tone: Tone = 'info'): void {
    const toast = { id: ++this.#toastId, message, tone };
    if (this.toasts.length >= 5) {
      for (const old of this.toasts.slice(0, this.toasts.length - 4)) this.#clearToastTimer(old.id);
    }
    this.toasts = [...this.toasts.slice(-4), toast];
    this.#toastTimers.set(
      toast.id,
      (this.#timers ?? realTimers).set(() => this.dismiss(toast.id), 5000),
    );
  }

  dismiss(id: number): void {
    this.#clearToastTimer(id);
    this.toasts = this.toasts.filter((t) => t.id !== id);
  }

  #clearToastTimer(id: number): void {
    const h = this.#toastTimers.get(id);
    if (h === undefined) return;
    this.#toastTimers.delete(id);
    (this.#timers ?? realTimers).clear(h);
  }

  /** Runs an action and shows its failure instead of throwing. */
  async attempt<T>(what: string, f: () => Promise<T>): Promise<T | undefined> {
    try {
      return await f();
    } catch (e) {
      const message = e instanceof RpcError || e instanceof Error ? e.message : String(e);
      this.notify(`${what}: ${message}`, 'danger');
      return undefined;
    }
  }

  /** The first-run welcome's "Browse the starter pack": answers the welcome and shows
   * the registry's starter pack (the first time the registries are contacted). */
  openStarterPack(): void {
    this.settings.update({ welcomeDone: true });
    this.main = { kind: 'plugins', starter: true };
    void this.registries.search('');
  }

  /** The first-run welcome's "Not now": remembered; the palette still offers it. */
  dismissWelcome(): void {
    this.settings.update({ welcomeDone: true });
  }

  /** Opens a project folder on a core (the active tab's by default). Only the local core's
   * folders can be picked; other cores take a path on their machine, typed by the user. */
  async openWorkspaceFolder(connection: string = this.connection.id, typed?: string): Promise<void> {
    const c = this.connectionFor(connection);
    if (!c) return;
    const path = typed ?? (c.kind === 'local' ? await this.platform.pickFolder('Open a project folder') : null);
    if (!path) {
      if (c.kind !== 'local' && typed === undefined) this.dialog = { kind: 'open-folder', connection };
      return;
    }
    const ws = await this.attempt('Cannot open the folder', () => c.openWorkspace(path));
    if (ws) this.openTab(connection, ws.id);
  }

  /** Starts a new standalone chat without requiring a project folder. */
  async startNewChat(connection: string = this.connection.id, paneId: string = this.activePaneId): Promise<void> {
    const c = this.connectionFor(connection);
    if (!c || !c.ready) return;
    const existing = c.workspaces.find((w) => w.kind === 'chat');
    const ws = existing ?? (await this.attempt('Cannot start chat', () => c.openChatWorkspace()));
    if (ws) this.startDraftThread({ connection: c.id, workspace: ws.id }, paneId);
  }

  /** Opens the native multi-file attachment dialog rooted at the workspace (or thread worktree)
   * folder on the desktop shell, or returns `null` when the platform should fall back to `<input type="file">`. */
  async pickAttachments(connection: string, workspace: string, worktreePath?: string): Promise<PickedAttachment[] | null> {
    if (!this.platform.pickAttachments) return null;
    const conn = this.connectionFor(connection);
    const root =
      conn?.kind === 'local'
        ? (worktreePath ?? conn.workspaces.find((w) => w.id === workspace)?.root)
        : undefined;
    const picked = await this.attempt('Cannot attach files', () =>
      this.platform.pickAttachments!('Attach files', root),
    );
    return picked ?? [];
  }

  /** Starts a fresh draft thread in a workspace tab (clears its open thread so the inline
   * new-thread composer appears, with no modal dialog). Optionally pins the draft to a
   * linked Git worktree path while keeping the thread under the parent workspace. */
  startDraftThread(
    target?: { connection: string; workspace: string; worktreePath?: string },
    paneId: string = this.activePaneId,
  ): void {
    const dest = target ?? this.activeWorkspace;
    if (!dest) return;
    const leaf = findLeaf(this.layoutRoot, paneId) ?? this.activePane;
    const tabs = [...leaf.tabs];
    const draftTab: ThreadTab = target?.worktreePath
      ? { connection: dest.connection, workspace: dest.workspace, worktreePath: target.worktreePath }
      : { connection: dest.connection, workspace: dest.workspace };
    let i = tabs.findIndex((t) => isThreadTab(t) && t.connection === dest.connection && t.workspace === dest.workspace);
    if (i < 0) {
      tabs.push(draftTab);
      i = tabs.length - 1;
      this.#watch(dest.connection, dest.workspace);
    } else {
      tabs[i] = draftTab;
    }
    const next = updateLeaf(this.layoutRoot, leaf.id, (l) => ({ ...l, tabs, activeTab: i }));
    this.#commitLayout(next, leaf.id);
    this.main = { kind: 'tab' };
    this.draftFocusNonce++;
  }

  async createThread(
    provider: string,
    model: string | undefined,
    title: string | undefined,
    target?: { connection: string; workspace: string },
    paneId: string = this.activePaneId,
    permissionMode?: PermissionMode,
    worktreePath?: string,
    options?: Record<string, string>,
  ): Promise<Thread | undefined> {
    const tab = target ?? this.activeWorkspace;
    if (!tab) return undefined;
    const params: {
      workspace: string;
      provider: string;
      model?: string;
      title?: string;
      permissionMode?: PermissionMode;
      worktreePath?: string;
      options?: Record<string, string>;
    } = { workspace: tab.workspace, provider };
    if (model) params.model = model;
    if (options && Object.keys(options).length > 0) params.options = options;
    if (title) params.title = title;
    if (permissionMode && permissionMode !== 'standard') params.permissionMode = permissionMode;
    if (worktreePath) params.worktreePath = worktreePath;
    const c = this.connectionFor(tab.connection);
    if (!c) return undefined;
    const r = await this.attempt('Cannot start the thread', () => c.call('thread.create', params));
    if (!r) return undefined;
    const prefs: { lastProvider: string; lastModel?: string; lastOptions?: Record<string, string> } = {
      lastProvider: provider,
      lastOptions: { ...(options ?? {}) },
    };
    if (model) prefs.lastModel = model;
    this.settings.update(prefs);
    this.noteRecentModel(tab.connection, provider, r.thread.model);
    c.noteThread(r.thread);
    this.openTab(tab.connection, tab.workspace, r.thread.id, paneId);
    return r.thread;
  }

  /** Records `provider`/`model` as the most recent pick on `connection` (model picker). */
  noteRecentModel(connection: string, provider: string, model: string): void {
    const all = this.settings.value.recentModels ?? {};
    this.settings.update({ recentModels: { ...all, [connection]: pushRecent(all[connection] ?? [], { provider, model }) } });
  }

  /** Creates a new thread in `paneId` and sends the opening message in one seamless step. */
  async startThreadWithMessage(
    connection: string,
    workspace: string,
    provider: string,
    model: string | undefined,
    text: string,
    paneId: string = this.activePaneId,
    options?: {
      permissionMode?: PermissionMode;
      attachments?: Attachment[];
      worktreePath?: string;
      modelOptions?: Record<string, string>;
    },
  ): Promise<Thread | undefined> {
    const firstLine = text.split(/\r?\n/)[0]?.trim() ?? '';
    const fallbackTitle = options?.attachments?.[0]?.name;
    const rawTitle = firstLine || fallbackTitle || '';
    const title = rawTitle.length > 60 ? `${rawTitle.slice(0, 57)}…` : rawTitle || undefined;
    const thread = await this.createThread(
      provider,
      model,
      title,
      { connection, workspace },
      paneId,
      options?.permissionMode,
      options?.worktreePath,
      options?.modelOptions,
    );
    if (!thread) return undefined;
    await this.attempt('Cannot send', () =>
      this.threads.send({ connection, workspace, thread: thread.id }, text, options?.attachments),
    );
    return thread;
  }

  #bundledThemes: ThemeVariant[] = [];

  /** Loads bundled themes from `./themes/index.json` and merges user-imported custom themes. */
  async loadThemes(): Promise<void> {
    const loaded: ThemeVariant[] = [];
    try {
      const r = await fetch('./themes/index.json');
      if (r.ok) {
        const list = (await r.json()) as unknown;
        if (Array.isArray(list)) {
          for (const raw of list) {
            try {
              const parsed = parseThemeObject(raw);
              loaded.push({ ...parsed.theme, source: 'bundled' });
            } catch {
              // Skip malformed bundled theme entry.
            }
          }
        }
      }
    } catch {
      // No themes/index.json (development or unit tests without a bundle).
    }
    this.#bundledThemes = loaded;
    this.#syncThemes();
  }

  #syncThemes(): void {
    const custom: ThemeVariant[] = this.settings.value.customThemes.map((t) => ({
      id: t.id,
      name: t.name,
      appearance: t.appearance,
      source: 'custom',
      tokens: t.tokens,
    }));
    this.theme.setVariants([...this.#bundledThemes, ...custom]);
    this.refreshThemeCommands();
    this.applyTheme();
  }

  /** Prompts for a `.json` theme file on disk, validates and saves it, and selects it. */
  async importThemeFromFile(): Promise<import('@kumikit/ui-sdk').ThemeVariantInfo | undefined> {
    const picked = await this.platform.pickBytes('.json,application/json');
    if (!picked) return undefined;
    const text = new TextDecoder().decode(picked.bytes);
    return this.importThemeText(picked.name, text);
  }

  /** Validates and imports a theme from raw JSON text, saving it in client settings. */
  importThemeText(fileName: string, text: string): import('@kumikit/ui-sdk').ThemeVariantInfo | undefined {
    let parsed: ReturnType<typeof parseThemeFile>;
    try {
      parsed = parseThemeFile(text, fileName);
    } catch (e) {
      this.notify(`Cannot import theme: ${e instanceof Error ? e.message : String(e)}`, 'danger');
      return undefined;
    }
    const id = `custom:${parsed.theme.id}`;
    const entry = {
      id,
      name: parsed.theme.name,
      appearance: parsed.theme.appearance,
      tokens: parsed.theme.tokens,
    };
    const rest = this.settings.value.customThemes.filter((t) => t.id !== id);
    this.settings.update({ customThemes: [...rest, entry], themeVariant: id });
    this.#syncThemes();
    if (parsed.errors.length > 0) {
      this.notify(
        `Theme ${entry.name}: ${parsed.errors.length} token(s) ignored (${parsed.errors.slice(0, 3).join('; ')})`,
        'warning',
      );
    }
    if (parsed.warnings.length > 0) {
      this.notify(
        `${entry.name} has low contrast in places (${parsed.warnings.length}): ${parsed.warnings.slice(0, 2).join('; ')}`,
        'warning',
      );
    }
    this.notify(`Added theme ${entry.name}`, 'success');
    const variant = this.theme.variants.find((v) => v.id === id);
    return variant
      ? {
          key: variant.id,
          name: variant.name,
          appearance: variant.appearance,
          source: variant.source,
          preview: this.theme.previewTokens(variant),
        }
      : undefined;
  }

  /** Removes a user-imported theme from client settings. */
  removeCustomTheme(key: string): void {
    const existing = this.settings.value.customThemes.find((t) => t.id === key);
    if (!existing) return;
    const next = this.settings.value.customThemes.filter((t) => t.id !== key);
    const change: Partial<typeof this.settings.value> = { customThemes: next };
    if (this.settings.value.themeVariant === key) change.themeVariant = undefined;
    this.settings.update(change);
    this.#syncThemes();
    this.notify(`Removed theme ${existing.name}`, 'info');
  }

  applyTheme(): void {
    const s = this.settings.value;
    const choice: { variant?: string; appearance: typeof s.appearance; reduceMotion: boolean } = {
      appearance: s.appearance,
      reduceMotion: s.reduceMotion,
    };
    if (s.themeVariant) choice.variant = s.themeVariant;
    this.theme.apply(choice, this.#systemDark());
  }

  selectTheme(variant: string | undefined, appearance?: 'system' | 'light' | 'dark'): void {
    const change: Partial<typeof this.settings.value> = {};
    if (appearance) change.appearance = appearance;
    this.settings.update({ ...change, themeVariant: variant } as Partial<typeof this.settings.value>);
    this.applyTheme();
  }

  /** Quick 1-click toggle between light and dark appearances. */
  toggleAppearance(): void {
    const next = this.theme.appearance === 'dark' ? 'light' : 'dark';
    this.selectTheme(undefined, next);
  }

  /** Context for `when` clauses. */
  get when(): WhenContext {
    return {
      'connection.ready': this.connection.ready,
      'tab.open': this.activeTab !== undefined,
      'workspace.open': this.activeWorkspace !== undefined,
      'thread.open': this.activeThread !== undefined,
      'pane.split': this.paneCount > 1,
      // Restarting is offered for the local core only: stopping a core elsewhere would
      // not start it again.
      'core.mismatch': this.connection.status === 'mismatch' && this.connection.kind === 'local',
      'core.down': this.connection.status === 'reconnecting' || this.connection.status === 'connecting',
    };
  }

  #registerCommands(): void {
    const c = this.commands;
    c.register({ id: 'kernel.palette', title: 'Show all commands', keybinding: 'Mod+K' }, () => {
      this.dialog = { kind: 'palette' };
    });
    c.register({ id: 'workspace.open', title: 'Open a project folder…', keybinding: 'Mod+O', when: 'connection.ready' }, () =>
      this.openWorkspaceFolder(),
    );
    c.register({ id: 'chat.new', title: 'New chat', keybinding: 'Mod+Shift+N', when: 'connection.ready' }, () =>
      this.startNewChat(),
    );
    c.register({ id: 'thread.new', title: 'New thread', keybinding: 'Mod+N', when: 'connection.ready && workspace.open' }, (args) => {
      const a = args as { connection?: string; workspace?: string; worktreePath?: string } | undefined;
      if (a?.connection && a?.workspace) {
        const target: { connection: string; workspace: string; worktreePath?: string } = {
          connection: a.connection,
          workspace: a.workspace,
        };
        if (a.worktreePath) target.worktreePath = a.worktreePath;
        this.startDraftThread(target);
      } else {
        this.startDraftThread();
      }
    });
    c.register({ id: 'thread.cancel', title: 'Cancel the running turn', when: 'thread.open' }, async () => {
      const t = this.activeThread;
      if (t) await this.attempt('Cannot cancel', () => this.threads.cancel(t));
    });
    c.register({ id: 'tab.close', title: 'Close tab', keybinding: 'Mod+W', when: 'tab.open' }, () => this.closeTab(this.activeIndex));
    c.register({ id: 'tab.next', title: 'Next tab', keybinding: 'Ctrl+Tab', when: 'tab.open' }, () =>
      this.selectTab((this.activeIndex + 1) % Math.max(this.tabs.length, 1)),
    );
    c.register({ id: 'layout.toggleLeftSidebar', title: 'Toggle left sidebar', keybinding: 'Mod+B' }, () => this.toggleLeftSidebar());
    c.register({ id: 'layout.toggleRightSidebar', title: 'Toggle right inspector', keybinding: 'Mod+Shift+B' }, () => this.toggleRightSidebar());
    c.register({ id: 'layout.splitRight', title: 'Split pane right', keybinding: 'Mod+\\' }, () => this.splitPane('horizontal'));
    c.register({ id: 'layout.splitDown', title: 'Split pane down', keybinding: 'Mod+Shift+\\' }, () => this.splitPane('vertical'));
    c.register({ id: 'layout.closePane', title: 'Close split pane', when: 'pane.split' }, () => this.closePane(this.activePaneId));
    c.register({ id: 'settings.open', title: 'Open settings', keybinding: 'Mod+,' }, () => {
      this.main = { kind: 'settings' };
    });
    c.register({ id: 'agents.open', title: 'Agents: install, remove and configure' }, () => {
      this.main = { kind: 'settings', page: 'agents' };
    });
    c.register({ id: 'plugins.open', title: 'Manage plugins' }, () => {
      this.main = { kind: 'plugins' };
    });
    c.register({ id: 'plugins.starter', title: 'Starter pack: common plugins from the registry' }, () => this.openStarterPack());
    c.register({ id: 'plugins.reloadLocal', title: 'Reload local UI plugins' }, async () => {
      await this.clientPlugins.reloadLocal();
    });
    c.register({ id: 'plugins.updates', title: 'Check for plugin updates' }, async () => {
      this.main = { kind: 'plugins' };
      await this.registries.checkUpdates();
    });
    const browser =
      typeof __KK_PLATFORM__ === 'undefined' || __KK_PLATFORM__ === 'browser' ? this.platform.browser : undefined;
    if (browser) {
      c.register({ id: 'core.signOut', title: 'Sign out of this core' }, async () => {
        await this.attempt('Cannot sign out', () => browser.signOut());
        this.connection.reconnectNow();
      });
    }
    c.register({ id: 'theme.system', title: 'Theme: follow the system' }, () => this.selectTheme(undefined, 'system'));
    c.register({ id: 'theme.toggle', title: 'Theme: toggle light and dark' }, () => this.toggleAppearance());
    c.register({ id: 'cores.open', title: 'Cores: add, remove, reconnect' }, () => {
      this.main = { kind: 'cores' };
    });
    c.register({ id: 'core.reconnect', title: 'Reconnect to this core now', when: 'core.down' }, () => this.connection.reconnectNow());
    c.register({ id: 'core.restart', title: 'Restart the core', when: 'core.mismatch' }, async () => {
      const ok = await this.connection.restartMismatchedCore();
      if (ok) await this.connection.start();
      else this.notify('This core cannot be restarted from here. Stop the running `kumikit serve` and reopen the window.', 'warning');
    });
    c.register({ id: 'approval.respond', title: 'Answer an approval', when: 'never' }, async (args) => {
      // The approval is on the active tab's core, unless the caller names the thread.
      const a = args as {
        approval: string;
        decision: 'allow' | 'allow_always' | 'deny';
        values?: Record<string, unknown>;
        address?: ThreadAddress;
      };
      const connection = a.address?.connection ?? this.connection.id;
      await this.attempt('Cannot answer the approval', () =>
        this.threads.respond(connection, a.approval, a.decision, a.values),
      );
    });
    c.register({ id: 'thread.send', title: 'Send a message', when: 'never' }, async (args) => {
      const a = args as { address: ThreadAddress; text: string; attachments?: Attachment[] };
      await this.attempt('Cannot send', () => this.threads.send(a.address, a.text, a.attachments));
    });
    c.register({ id: 'thread.steer', title: 'Steer the running turn', when: 'never' }, async (args) => {
      const a = args as { address: ThreadAddress; text: string };
      await this.attempt('Cannot steer', async () => {
        const status = await this.threads.steer(a.address, a.text);
        if (status === 'queued') this.notify('This agent cannot be steered; the message is first in the queue.', 'info');
      });
    });
    type QueueArgs = { address: ThreadAddress; entry: string };
    c.register({ id: 'thread.queue.update', title: 'Edit a queued message', when: 'never' }, async (args) => {
      const a = args as QueueArgs & { text: string };
      await this.attempt('Cannot edit the queued message', () => this.threads.queueUpdate(a.address, a.entry, a.text));
    });
    c.register({ id: 'thread.queue.remove', title: 'Remove a queued message', when: 'never' }, async (args) => {
      const a = args as QueueArgs;
      await this.attempt('Cannot remove the queued message', () => this.threads.queueRemove(a.address, a.entry));
    });
    c.register({ id: 'thread.queue.move', title: 'Reorder the queue', when: 'never' }, async (args) => {
      const a = args as QueueArgs & { before?: string };
      await this.attempt('Cannot reorder the queue', () => this.threads.queueMove(a.address, a.entry, a.before));
    });
    c.register({ id: 'thread.queue.sendNow', title: 'Send a queued message now', when: 'never' }, async (args) => {
      const a = args as QueueArgs;
      await this.attempt('Cannot send the queued message', () => this.threads.queueSendNow(a.address, a.entry));
    });
    c.register({ id: 'thread.queue.steer', title: 'Steer with a queued message', when: 'never' }, async (args) => {
      const a = args as QueueArgs;
      await this.attempt('Cannot steer', async () => {
        const status = await this.threads.queueSteer(a.address, a.entry);
        if (status === 'queued') this.notify('This agent cannot be steered; the message is first in the queue.', 'info');
      });
    });
    c.register({ id: 'thread.queue.resume', title: 'Resume the queue', when: 'never' }, async (args) => {
      const a = args as { address: ThreadAddress };
      await this.attempt('Cannot resume the queue', () => this.threads.queueResume(a.address));
    });
    c.register({ id: 'thread.defer', title: 'Schedule a deferred message', when: 'never' }, async (args) => {
      const a = args as {
        address: ThreadAddress;
        text: string;
        trigger: import('@kumikit/protocol').QueueTrigger;
        attachments?: Attachment[];
      };
      await this.attempt('Cannot schedule message', () =>
        this.threads.defer(a.address, a.text, a.trigger, a.attachments),
      );
    });
    c.register({ id: 'thread.update', title: 'Update thread settings', when: 'never' }, async (args) => {
      const a = args as {
        address: ThreadAddress;
        provider?: string;
        model?: string;
        permissionMode?: PermissionMode;
        title?: string;
        handoff?: import('@kumikit/protocol').HandoffMode;
      };
      const patch: {
        provider?: string;
        model?: string;
        permissionMode?: PermissionMode;
        title?: string;
        handoff?: import('@kumikit/protocol').HandoffMode;
      } = {};
      if (a.provider !== undefined) patch.provider = a.provider;
      if (a.model !== undefined) patch.model = a.model;
      if (a.permissionMode !== undefined) patch.permissionMode = a.permissionMode;
      if (a.title !== undefined) patch.title = a.title;
      if (a.handoff !== undefined) patch.handoff = a.handoff;
      await this.attempt('Cannot update thread', () => this.threads.update(a.address, patch));
    });
    c.register({ id: 'thread.open', title: 'Open a thread', when: 'never' }, (args) => {
      const a = args as { address: ThreadAddress };
      this.openTab(a.address.connection, a.address.workspace, a.address.thread);
    });
    c.register({ id: 'thread.fork', title: 'Fork a thread', when: 'never' }, async (args) => {
      const a = args as {
        address: ThreadAddress;
        atTurn?: string;
        beforeTurn?: string;
        title?: string;
        open?: boolean;
      };
      const opts: { atTurn?: string; beforeTurn?: string; title?: string } = {};
      if (a.atTurn !== undefined) opts.atTurn = a.atTurn;
      if (a.beforeTurn !== undefined) opts.beforeTurn = a.beforeTurn;
      if (a.title !== undefined) opts.title = a.title;
      const forked = await this.attempt('Cannot fork thread', () => this.threads.fork(a.address, opts));
      if (forked && a.open !== false) {
        this.openTab(a.address.connection, a.address.workspace, forked.id);
      }
      return forked;
    });
    c.register({ id: 'view.open', title: 'Open a plugin view', when: 'never' }, (args) => {
      const a = (args ?? {}) as { view?: unknown; args?: unknown; pane?: unknown; reuse?: unknown };
      const name = typeof a.view === 'string' ? a.view : '';
      const slash = name.lastIndexOf('/');
      if (slash <= 0) throw new Error('view.open needs { view: "<plugin>/<view id>" }');
      return this.openPluginView(name.slice(0, slash), name.slice(slash + 1), a.args, {
        pane: a.pane === 'split' ? 'split' : 'active',
        reuse: a.reuse === true,
      });
    });
    c.register({ id: 'inspector.open', title: 'Open inspector panel', when: 'never' }, (args) => {
      const a = args as { tab: string };
      if (a?.tab) this.openInspectorPlugin(a.tab);
    });
    c.register({ id: 'composer.insert', title: 'Insert text into composer', when: 'never' }, (args) => {
      const a = args as { address?: ThreadAddress; text: string };
      if (typeof window !== 'undefined' && a?.text) {
        window.dispatchEvent(new CustomEvent('kumikit:composer-insert', { detail: a }));
      }
    });
    c.register({ id: 'attachment.pick', title: 'Attach files', when: 'never' }, async (args) => {
      const a = args as { address?: ThreadAddress; connection?: string; workspace?: string; worktreePath?: string } | undefined;
      const connection = a?.address?.connection ?? a?.connection ?? this.activeTab?.connection ?? this.connection.id;
      const workspace = a?.address?.workspace ?? a?.workspace ?? this.activeTab?.workspace ?? '';
      return this.pickAttachments(connection, workspace, a?.worktreePath);
    });
    if (this.updates.supported) {
      c.register({ id: 'app.updates.check', title: 'Check for updates' }, () => {
        this.main = { kind: 'settings', page: 'about' };
        void this.updates.checkNow();
      });
    }
  }

  /** One command per theme variant; called when the installed themes change. */
  #themeCommands: (() => void)[] = [];
  refreshThemeCommands(): void {
    for (const d of this.#themeCommands) d();
    this.#themeCommands = this.theme.variants.map((v) =>
      this.commands.register({ id: `theme.select:${variantKey(v)}`, title: `Theme: ${v.name}` }, () => this.selectTheme(variantKey(v))),
    );
  }
}
