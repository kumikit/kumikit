/**
 * UI plugins on this client (06-client, Plugin manager): which are enabled, activating
 * inline modules with a plugin context, and mounting sandboxed iframe panels.
 * Themes are plain resource files loaded separately by the theme engine (ADR 0037).
 */
import { PLACEMENTS, type PanelButton, type PanelButtonOpens, type PanelButtonTopic, type Plugin, type SettingsSchema } from '@kumikit/ui-sdk';
import { mount, unmount } from 'svelte';

import type { Kernel } from '../app.svelte';
import Form from '../declarative/Form.svelte';
import type { ClientPluginEntry, ClientRef } from '../platform/index';
import { createContext } from './context';
import { declaredTools, type DeclaredTool } from './tools';
import { closeOverlaysOf } from '../ui/overlay';
import { PANEL_BUTTON_SLOTS, PANEL_SLOTS, mountPanel, type PanelPlugin } from './panel';

/** A button's `opens`, if it is one the UI kernel knows. */
function parseOpens(v: unknown): PanelButtonOpens | undefined {
  if (typeof v !== 'object' || v === null) return undefined;
  const o = v as Record<string, unknown>;
  if (o.in === 'popover') return { in: 'popover' };
  if (o.in === 'dialog') {
    return o.size === 'small' || o.size === 'medium' || o.size === 'large' ? { in: 'dialog', size: o.size } : { in: 'dialog' };
  }
  if (o.in === 'tab' && typeof o.view === 'string') return { in: 'tab', view: o.view };
  return undefined;
}

/** A button's live text topic, if it names a core plugin in `requires.core` or a
 * contract in `requires.uses` (ADR 0040, ADR 0052). */
function parseButtonTopic(
  v: unknown,
  requires: readonly string[],
  uses: readonly string[],
): PanelButtonTopic | undefined {
  if (typeof v !== 'object' || v === null) return undefined;
  const o = v as Record<string, unknown>;
  const scope = o.scope === 'workspace' ? 'workspace' : o.scope === undefined || o.scope === 'core' ? 'core' : undefined;
  if (!scope || typeof o.name !== 'string' || !o.name) return undefined;
  if (typeof o.contract === 'string' && o.contract) {
    if (!uses.includes(o.contract)) return undefined;
    return { contract: o.contract, name: o.name, scope };
  }
  if (typeof o.plugin === 'string' && o.plugin) {
    if (!requires.includes(o.plugin)) return undefined;
    return { plugin: o.plugin, name: o.name, scope };
  }
  return undefined;
}

/** A relative path to an SVG inside the package: no `..`, no scheme, nothing CSS could
 * misread. */
export function iconPath(v: unknown): string | undefined {
  if (typeof v !== 'string' || !/^[A-Za-z0-9_][A-Za-z0-9._/-]*\.svg$/.test(v)) return undefined;
  return v.split('/').some((part) => part === '..' || part === '.' || part === '') ? undefined : v;
}

/** Whether `next` needs more than `prev` (10-distribution, Updates): a new network host,
 * web pages, core ports or page automation where there were none, or inline code where there was a
 * sandboxed panel. The shell's store decides the same for registry updates. */
export function uiWidens(prev: ClientManifest, next: ClientManifest): boolean {
  const hosts = (m: ClientManifest) => (Array.isArray(m.ui?.network) ? m.ui.network : []);
  const uses = (m: ClientManifest) => (Array.isArray(m.requires?.uses) ? m.requires.uses : []);
  const inline = (m: ClientManifest) => m.ui !== undefined && (m.ui.isolation ?? 'inline') === 'inline';
  const oldHosts = hosts(prev);
  const oldUses = uses(prev);
  return (
    hosts(next).some((h) => !oldHosts.includes(h)) ||
    uses(next).some((c) => !oldUses.includes(c)) ||
    (next.ui?.webview === true && prev.ui?.webview !== true) ||
    (next.ui?.ports === true && prev.ui?.ports !== true) ||
    (next.ui?.automate === true && prev.ui?.automate !== true) ||
    (inline(next) && !inline(prev))
  );
}

/** What the UI kernel reads from a UI plugin manifest. */
export interface ClientManifest {
  id: string;
  name: string;
  version: string;
  description?: string;
  repository?: string;
  kind: ['ui'];
  /** `webview` and `ports` are grants for `ctx.ui.webview` and `ctx.ui.openPort` (ADR 0042);
   * `automate` for reading and controlling those pages (ADR 0051). */
  ui?: { entry: string; isolation?: string; network?: string[]; webview?: boolean; ports?: boolean; automate?: boolean };
  contributes?: {
    settings?: string;
    /** Agent tools the plugin serves with `ctx.tools.handle` (ADR 0051). */
    tools?: DeclaredTool[];
    slots?: {
      slot?: unknown;
      id?: unknown;
      title?: unknown;
      palette?: unknown;
      singleton?: unknown;
      scope?: unknown;
      placements?: unknown;
      icon?: unknown;
      text?: unknown;
      tooltip?: unknown;
      topic?: unknown;
      opens?: unknown;
    }[];
  };
  /** Core plugins (`core`) and contracts (`uses`) this UI plugin relies on (07-ui-plugins, ADR 0052). */
  requires?: { core?: string[]; uses?: string[] };
}

export interface ClientPlugin {
  entry: ClientPluginEntry;
  manifest: ClientManifest;
  kind: 'ui';
  enabled: boolean;
  /** Third-party inline code waiting for the user's trust. */
  needsTrust: boolean;
  /** Why it is not running, if it failed. */
  error?: string;
}

/** Data shipped with the app next to the UI kernel. */
export interface Bundled {
  fallbackLight?: string;
  fallbackDark?: string;
}

export class ClientPlugins {
  plugins = $state.raw<ClientPlugin[]>([]);
  /** Every enabled plugin has been activated (or failed) once: a view tab whose view is
   * still missing now will not appear by itself. */
  loaded = $state(false);
  bundled: Bundled = {};
  #active = new Map<string, { plugin: Plugin; dispose: (() => void)[] }>();
  #panels = new Map<string, PanelPlugin>();

  constructor(private readonly kernel: Kernel) {}

  /** An active sandboxed plugin's panel document and requirements, for frames opened
   * from its buttons. */
  panelOf(id: string): PanelPlugin | undefined {
    return this.#panels.get(id);
  }

  /** A plugin's `requires.core` entries, if it has any. */
  requiresOf(id: string): string[] | undefined {
    const core = this.plugins.find((p) => p.entry.id === id)?.manifest.requires?.core;
    return Array.isArray(core) ? core.filter((x): x is string => typeof x === 'string') : undefined;
  }

  /** Reads `bundled.json`, loads bundled + custom themes, and activates enabled UI plugins. */
  async load(): Promise<void> {
    const k = this.kernel;
    try {
      const r = await fetch('./bundled.json');
      if (r.ok) this.bundled = (await r.json()) as Bundled;
    } catch {
      // No bundled.json (development): default fallback ids apply.
    }
    if (this.bundled.fallbackLight) k.theme.fallbackLight = this.bundled.fallbackLight;
    if (this.bundled.fallbackDark) k.theme.fallbackDark = this.bundled.fallbackDark;
    await k.loadThemes();
    let entries: ClientPluginEntry[] = [];
    try {
      entries = await k.platform.clientPlugins.list();
    } catch (e) {
      k.notify(`Cannot list UI plugins: ${String(e)}`, 'danger');
    }
    this.plugins = entries
      .filter((entry) => {
        const m = entry.manifest as Partial<ClientManifest>;
        return Array.isArray(m.kind) && m.kind[0] === 'ui';
      })
      .map((entry) => this.#describe(entry));
    try {
      if (k.platform.safeMode) return;
      for (const p of this.plugins) if (p.enabled) await this.#activate(p);
    } finally {
      this.loaded = true;
    }
  }

  #describe(entry: ClientPluginEntry): ClientPlugin {
    const manifest = entry.manifest as ClientManifest;
    const s = this.kernel.settings.value;
    // Only inline code asks for trust; a sandboxed panel cannot reach the app (ADR 0019).
    const inline = (manifest.ui?.isolation ?? 'inline') === 'inline';
    const needsTrust = inline && entry.source === 'installed' && !s.trustedPlugins.includes(entry.id);
    return { entry, manifest, kind: 'ui', enabled: !s.disabledPlugins.includes(entry.id) && !needsTrust, needsTrust };
  }

  #update(id: string, change: Partial<ClientPlugin>): void {
    this.plugins = this.plugins.map((p) => (p.entry.id === id ? { ...p, ...change } : p));
  }

  async #activate(p: ClientPlugin): Promise<void> {
    const k = this.kernel;
    const id = p.entry.id;
    const dispose: (() => void)[] = [];
    try {
      const entry = p.manifest.ui?.entry;
      if (!entry) throw new Error('the manifest names no entry');
      if (p.manifest.ui?.isolation === 'iframe') {
        this.#activatePanels(p, entry, dispose);
        this.#active.set(id, { plugin: { activate() {} }, dispose });
        this.#update(id, { error: undefined });
        return;
      }
      // The package hash in the URL makes a reinstalled local plugin a new module.
      const module = (await import(/* @vite-ignore */ k.platform.pluginUrl(id, entry, p.entry.sha256))) as { default?: Plugin };
      const plugin = module.default;
      if (!plugin || typeof plugin.activate !== 'function') throw new Error('its module exports no plugin');
      const ctx = createContext(k, id, dispose);
      this.#active.set(id, { plugin, dispose });
      await plugin.activate(ctx);
      const schema = p.manifest.contributes?.settings;
      if (schema) dispose.push(await this.#settingsPage(p, schema));
      this.#update(id, { error: undefined });
      if (p.manifest.contributes?.tools?.length) this.#toolsChanged();
    } catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      this.#update(id, { error: message });
      if (k.slots.fail(id, e)) return;
      k.notify(`The UI plugin ${p.manifest.name} could not start: ${message}`, 'danger');
    }
  }

  /** A sandboxed plugin's slots, from its manifest: each mounts a panel when shown. Its
   * code loads only then, inside the frame. */
  #activatePanels(p: ClientPlugin, entry: string, dispose: (() => void)[]): void {
    const k = this.kernel;
    const id = p.entry.id;
    const uses = Array.isArray(p.manifest.requires?.uses)
      ? p.manifest.requires.uses.filter((x): x is string => typeof x === 'string')
      : [];
    const plugin: PanelPlugin = {
      id,
      entry,
      requires: (this.requiresOf(id) ?? []).map((r) => r.split('@')[0]!),
      uses,
    };
    if (p.entry.sha256) plugin.hash = p.entry.sha256;
    this.#panels.set(id, plugin);
    dispose.push(() => this.#panels.delete(id));
    for (const c of p.manifest.contributes?.slots ?? []) {
      const slot = String(c.slot);
      if ((PANEL_BUTTON_SLOTS as readonly string[]).includes(slot)) {
        const opens = parseOpens(c.opens);
        if (typeof c.id !== 'string' || typeof c.title !== 'string' || !opens) {
          k.notify(`${p.manifest.name}: a ${slot} needs an id, a title and what it opens`, 'warning');
          continue;
        }
        const button: PanelButton = { id: c.id, title: c.title, opens };
        const icon = iconPath(c.icon);
        if (icon) button.icon = icon;
        if (typeof c.text === 'string') button.text = c.text.slice(0, 40);
        if (typeof c.tooltip === 'string') button.tooltip = c.tooltip.slice(0, 200);
        const topic = parseButtonTopic(c.topic, plugin.requires, plugin.uses ?? []);
        if (topic) button.topic = topic;
        dispose.push(k.slots.register(id, slot as 'statusbar.button', button));
        continue;
      }
      if (!(PANEL_SLOTS as readonly string[]).includes(slot) || typeof c.id !== 'string') {
        k.notify(`${p.manifest.name}: a sandboxed panel cannot go in ${slot}`, 'warning');
        continue;
      }
      const title = typeof c.title === 'string' ? c.title : c.id;
      // Placements are limited to the slots a panel may use (they are all placeable).
      const placements = Array.isArray(c.placements)
        ? PLACEMENTS.filter((x) => (PANEL_SLOTS as readonly string[]).includes(x) && (c.placements as unknown[]).includes(x))
        : undefined;
      const contribution = {
        id: c.id,
        title,
        ...(slot === 'view' && c.palette === false ? { palette: false } : {}),
        ...(slot === 'view' && c.singleton === true ? { singleton: true } : {}),
        ...(slot === 'view' && (c.scope === 'workspace' || c.scope === 'global') ? { scope: c.scope } : {}),
        ...(placements ? { placements } : {}),
        // Mounted in whatever place it is now (props say which).
        mount: (el: HTMLElement, props: unknown) => {
          const at = (props as { placement?: unknown } | undefined)?.placement;
          return mountPanel(k, plugin, typeof at === 'string' ? at : slot, { id: c.id as string, title }, el, props);
        },
      };
      dispose.push(k.slots.register(id, slot as 'inspector.tab', contribution));
    }
  }

  /** A settings page drawn from the plugin's declarative schema; values live in its
   * client storage. */
  async #settingsPage(p: ClientPlugin, path: string): Promise<() => void> {
    const k = this.kernel;
    const id = p.entry.id;
    const schema = (await (await fetch(k.platform.pluginUrl(id, path))).json()) as SettingsSchema;
    return k.slots.register(id, 'settings.page', {
      id: `${id}.settings`,
      title: p.manifest.name,
      mount(el) {
        const stored = k.settings.value.pluginStorage[id]?.['settings'];
        const values = stored ? (JSON.parse(stored) as Record<string, unknown>) : {};
        const c = mount(Form, {
          target: el,
          props: {
            schema,
            values,
            onchange: (v: Record<string, unknown>) => {
              const all = k.settings.value.pluginStorage;
              k.settings.update({ pluginStorage: { ...all, [id]: { ...all[id], settings: JSON.stringify(v) } } });
            },
          },
        });
        return () => void unmount(c);
      },
    });
  }

  /** Stops a plugin's contributions now; its module stays loaded until a restart. */
  async #deactivate(id: string): Promise<void> {
    const a = this.#active.get(id);
    this.#active.delete(id);
    try {
      await a?.plugin.deactivate?.();
    } catch {
      // A failing deactivate does not keep its contributions alive.
    }
    for (const d of a?.dispose ?? []) d();
    closeOverlaysOf(id);
    this.kernel.slots.removePlugin(id);
    this.kernel.commands.removeSource(id);
    if (a) this.#toolsChanged();
  }

  #toolsGeneration = 0;
  #schemas = new Map<string, Promise<unknown>>();

  /** Recomputes the agent tools of the active inline plugins and registers them on every
   * connection (ADR 0051). Only the latest of overlapping runs applies. */
  #toolsChanged(): void {
    const k = this.kernel;
    const generation = ++this.#toolsGeneration;
    const active = this.plugins.filter((p) => this.#active.has(p.entry.id) && (p.manifest.ui?.isolation ?? 'inline') === 'inline');
    void Promise.all(
      active.map((p) =>
        declaredTools(p.entry.id, p.manifest.contributes?.tools, (path) => {
          const key = `${p.entry.id}@${p.entry.version}/${p.entry.sha256 ?? ''}/${path}`;
          let schema = this.#schemas.get(key);
          if (!schema) {
            schema = fetch(k.platform.pluginUrl(p.entry.id, path, p.entry.sha256)).then((r) => r.json() as Promise<unknown>);
            schema.catch(() => this.#schemas.delete(key));
            this.#schemas.set(key, schema);
          }
          return schema;
        }),
      ),
    ).then((lists) => {
      if (generation === this.#toolsGeneration) k.clientTools.setDeclared(lists.flat(), k.connections);
    });
  }

  async setEnabled(id: string, enabled: boolean): Promise<void> {
    const k = this.kernel;
    const s = k.settings.value;
    const disabled = s.disabledPlugins.filter((x) => x !== id);
    if (!enabled) disabled.push(id);
    k.settings.update({ disabledPlugins: disabled });
    const p = this.plugins.find((x) => x.entry.id === id);
    if (!p) return;
    this.#update(id, { enabled });
    if (enabled && !k.platform.safeMode) await this.#activate({ ...p, enabled });
    else await this.#deactivate(id);
  }

  /** Trusts an installed inline plugin and enables it. */
  async trust(id: string): Promise<void> {
    const s = this.kernel.settings.value;
    this.kernel.settings.update({ trustedPlugins: [...new Set([...s.trustedPlugins, id])] });
    this.#update(id, { needsTrust: false });
    await this.setEnabled(id, true);
  }

  /** Called when the slot registry gives up on a plugin. */
  async failed(id: string): Promise<void> {
    await this.#deactivate(id);
    const s = this.kernel.settings.value;
    this.kernel.settings.update({ disabledPlugins: [...new Set([...s.disabledPlugins, id])] });
    this.#update(id, { enabled: false });
  }

  /** Installs a package picked by the user; third-party inline code waits for trust. */
  async install(path: string): Promise<ClientPlugin | undefined> {
    const k = this.kernel;
    const entry = await k.attempt('Cannot install', () => k.platform.clientPlugins.install(path));
    return entry ? this.added(entry) : undefined;
  }

  /** Installs a UI plugin from the app's registries. */
  async installFrom(plugin: ClientRef): Promise<ClientPlugin | undefined> {
    const k = this.kernel;
    const registry = k.platform.registry;
    if (!registry) return undefined;
    const entry = await k.attempt('Cannot install', () => registry.install(plugin));
    return entry ? this.added(entry) : undefined;
  }

  /** After an update: the new version replaces the old in the list. An update that brings
   * inline code no longer counts as trusted; the user is asked again (10-distribution,
   * Updates). Its old module stays loaded until the app restarts. */
  async updated(entry: ClientPluginEntry): Promise<ClientPlugin> {
    const k = this.kernel;
    const p = this.#describe(entry);
    if ((p.manifest.ui?.isolation ?? 'inline') === 'inline') {
      const was = this.plugins.find((x) => x.entry.id === entry.id);
      const wasInline = was && (was.manifest.ui?.isolation ?? 'inline') === 'inline';
      if (!wasInline) {
        k.settings.update({ trustedPlugins: k.settings.value.trustedPlugins.filter((x) => x !== entry.id) });
        await this.#deactivate(entry.id);
      }
    }
    const now = this.#describe(entry);
    this.plugins = this.plugins.map((x) => (x.entry.id === entry.id ? now : x));
    return now;
  }

  /** Adds an installed UI plugin to the list and activates it if trusted or sandboxed. */
  async added(entry: ClientPluginEntry): Promise<ClientPlugin> {
    const k = this.kernel;
    const p = this.#describe(entry);
    this.plugins = [...this.plugins.filter((x) => x.entry.id !== entry.id), p];
    // A sandboxed panel needs no trust, so it starts at once (inline code waits for trust).
    if (p.enabled && !k.platform.safeMode) await this.#activate(p);
    k.notify(`Installed ${p.manifest.name}`, 'success');
    return p;
  }

  /** Loads a local plugin's files again after it was reinstalled (`kumikit plugin add
   * --replace`): its contributions are disposed and registered anew, so open panels
   * remount and an inline module is imported again (ADR 0049). Inline code that now asks
   * for more (see {@link uiWidens}) is no longer trusted. Only plugins installed from a
   * file or folder reload. */
  async reload(id: string): Promise<boolean> {
    const k = this.kernel;
    const entries = await k.attempt('Cannot list UI plugins', () => k.platform.clientPlugins.list());
    if (!entries) return false;
    const entry = entries.find((e) => e.id === id);
    if (!entry?.local) {
      k.notify(`${id} was not installed from a local file or folder, so it cannot be reloaded`, 'warning');
      return false;
    }
    await this.#reloadEntry(entry);
    k.notify(`Reloaded ${(entry.manifest as Partial<ClientManifest>).name ?? id}`, 'success');
    return true;
  }

  /** Reloads every local UI plugin, and picks up local ones installed since the app
   * started. Returns how many were reloaded or added. */
  async reloadLocal(): Promise<number> {
    const k = this.kernel;
    const entries = await k.attempt('Cannot list UI plugins', () => k.platform.clientPlugins.list());
    if (!entries) return 0;
    const local = entries.filter((e) => e.local && (e.manifest as Partial<ClientManifest>).kind?.[0] === 'ui');
    for (const entry of local) await this.#reloadEntry(entry);
    k.notify(local.length ? `Reloaded ${local.length} local UI plugin${local.length === 1 ? '' : 's'}` : 'No local UI plugins are installed', local.length ? 'success' : 'info');
    return local.length;
  }

  async #reloadEntry(entry: ClientPluginEntry): Promise<void> {
    const k = this.kernel;
    const was = this.plugins.find((x) => x.entry.id === entry.id);
    if (was) await this.#deactivate(entry.id);
    if (was && uiWidens(was.manifest, entry.manifest as ClientManifest)) {
      k.settings.update({ trustedPlugins: k.settings.value.trustedPlugins.filter((x) => x !== entry.id) });
    }
    const p = this.#describe(entry);
    this.plugins = was ? this.plugins.map((x) => (x.entry.id === entry.id ? p : x)) : [...this.plugins, p];
    if (p.enabled && !k.platform.safeMode) await this.#activate(p);
  }

  async remove(id: string): Promise<void> {
    const k = this.kernel;
    await this.#deactivate(id);
    const ok = await k.attempt('Cannot remove', () => k.platform.clientPlugins.remove(id).then(() => true));
    if (!ok) return;
    this.plugins = this.plugins.filter((p) => p.entry.id !== id);
  }
}
