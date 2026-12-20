/**
 * Sandboxed panels (07-ui-plugins, Level 2; ADR 0019): the frame, the bridge and what a
 * panel may call. The SDK side is `@kumikit/ui-sdk/panel`.
 */
import type { Slot, ViewProps } from '@kumikit/ui-sdk';

import type { Kernel } from '../app.svelte';
import { isThreadTab } from '../layout/layout';

/** Slots a panel may contribute to. */
export const PANEL_SLOTS: readonly Slot[] = ['sidebar.section', 'inspector.tab', 'view', 'settings.page'];

/** Declarative buttons a panel plugin may contribute; they open a frame of its panel. */
export const PANEL_BUTTON_SLOTS: readonly Slot[] = ['composer.button', 'statusbar.button'];

/** What a frame in a popover or dialog is mounted with (a panel button opened it). */
export interface PanelOverlayProps {
  /** Closes the popover or dialog. */
  close(): void;
  /** The core, workspace and thread it acts for, when fixed (a composer's thread). */
  scope?: { connection: string; workspace?: string; thread?: string };
  /** Inserts text at the composer's cursor, for frames opened from a composer button. */
  insert?(text: string): void;
}

/** Largest bridge message, and most calls in flight per panel. */
export const MAX_MESSAGE = 1 << 20;
export const MAX_IN_FLIGHT = 64;

/** Kernel methods a panel may call: reads only. */
const READS = new Set(['workspace.list', 'thread.list', 'thread.get', 'provider.list', 'provider.models', 'plugin.list']);

/** What the policy needs to know about the panel's place. */
export interface PanelScope {
  /** The tab's workspace, if there is a tab. */
  workspace?: string;
  /** The workspace a thread is in, if the UI kernel knows it. */
  threadWorkspace(thread: string): string | undefined;
  /** Plugin ids from the plugin's `requires.core`. */
  requires: readonly string[];
  /** Contract ids from the plugin's `requires.uses` (ADR 0052 §5). */
  uses?: readonly string[];
}

/** A panel's params for a `<pluginId>/*` call: any `workspace` or `thread` it names is
 * replaced by the tab's (or removed without one), so a panel reaches no other workspace
 * or thread checkout through a plugin (ADR 0050). */
export function panelMethodParams(
  params: unknown,
  workspace: string | undefined,
  thread?: string | undefined,
): Record<string, unknown> {
  const p = { ...(typeof params === 'object' && params !== null && !Array.isArray(params) ? (params as Record<string, unknown>) : {}) };
  delete p.workspace;
  delete p.thread;
  if (workspace !== undefined) p.workspace = workspace;
  if (workspace !== undefined && thread !== undefined) p.thread = thread;
  return p;
}

/** PTY methods a panel may call for sessions owned by a plugin in `requires.core`
 * within the tab's workspace (ADR 0041). */
const PTY_METHODS = new Set(['pty.list', 'pty.write', 'pty.resize', 'pty.close']);

/** Whether a panel may make this core call: `null` if it may, otherwise why not. */
export function panelRefusal(method: string, params: unknown, scope: PanelScope): string | null {
  const p = (typeof params === 'object' && params !== null ? params : {}) as Record<string, unknown>;
  const slash = method.indexOf('/');
  if (slash > 0) {
    const rest = method.slice(slash + 1);
    const second = rest.indexOf('/');
    if (second > 0) {
      // Contract call: `<plugin id>/<contract id>/<method>` gated by `requires.uses` (ADR 0052 §5).
      const contract = rest.slice(0, second);
      const contractMethod = rest.slice(second + 1);
      if (!contract.includes('@') || !contractMethod || contractMethod.includes('/')) {
        return `${method}: malformed contract call`;
      }
      return scope.uses?.includes(contract)
        ? null
        : `${method}: the panel does not declare ${contract} in requires.uses`;
    }
    return scope.requires.includes(method.slice(0, slash)) ? null : `${method}: the panel does not require ${method.slice(0, slash)}`;
  }
  if (PTY_METHODS.has(method)) {
    if (scope.requires.length === 0) return `${method}: panels need a required core plugin to use PTY sessions`;
    if (scope.workspace === undefined) return `${method}: only the tab’s workspace`;
    if (method !== 'pty.list' && (typeof p.id !== 'string' || p.id.length === 0)) {
      return `${method}: missing PTY session id`;
    }
    return null;
  }
  if (!READS.has(method)) return `${method}: panels may only read`;
  const inTab = (thread: unknown) => typeof thread === 'string' && scope.workspace !== undefined && scope.threadWorkspace(thread) === scope.workspace;
  if (method === 'thread.list' && (scope.workspace === undefined || p.workspace !== scope.workspace)) {
    return 'thread.list: only the tab’s workspace';
  }
  if (method === 'thread.get' && !inTab(p.thread)) return 'thread.get: only threads of the tab’s workspace';
  return null;
}

/** Rewrites a plugin or contract workspace topic so its workspace is always the tab's,
 * matching `panelMethodParams` (ADR 0040, ADR 0052). */
export function panelTopic(topic: string, workspace: string | undefined): string {
  for (const prefix of ['plugin:', 'contract:'] as const) {
    if (!topic.startsWith(prefix)) continue;
    const parts = topic.slice(prefix.length).split('/');
    if (parts.length === 3 && workspace !== undefined) {
      return `${prefix}${parts[0]}/${parts[1]}/${workspace}`;
    }
    return topic;
  }
  return topic;
}

/** Whether a panel may follow this topic. */
export function topicRefusal(topic: string, scope: PanelScope): string | null {
  if (topic.startsWith('workspace:')) {
    return scope.workspace !== undefined && topic === `workspace:${scope.workspace}` ? null : 'only the tab’s workspace';
  }
  if (topic.startsWith('thread:')) {
    const thread = topic.slice('thread:'.length);
    return scope.workspace !== undefined && scope.threadWorkspace(thread) === scope.workspace ? null : 'only threads of the tab’s workspace';
  }
  if (topic.startsWith('plugin:')) {
    const parts = topic.slice('plugin:'.length).split('/');
    const [plugin, name, ws] = parts;
    if ((parts.length !== 2 && parts.length !== 3) || !plugin || !name || (parts.length === 3 && !ws)) {
      return `${topic}: malformed plugin topic`;
    }
    if (!scope.requires.includes(plugin)) {
      return `${topic}: the panel does not require ${plugin}`;
    }
    if (parts.length === 3 && scope.workspace === undefined) {
      return 'only the tab’s workspace';
    }
    return null;
  }
  if (topic.startsWith('contract:')) {
    const parts = topic.slice('contract:'.length).split('/');
    const [contract, name, ws] = parts;
    if ((parts.length !== 2 && parts.length !== 3) || !contract || !contract.includes('@') || !name || (parts.length === 3 && !ws)) {
      return `${topic}: malformed contract topic`;
    }
    if (!scope.uses?.includes(contract)) {
      return `${topic}: the panel does not declare ${contract} in requires.uses`;
    }
    if (parts.length === 3 && scope.workspace === undefined) {
      return 'only the tab’s workspace';
    }
    return null;
  }
  if (topic.startsWith('pty:')) {
    const id = topic.slice('pty:'.length);
    if (!id) return `${topic}: malformed PTY topic`;
    if (scope.requires.length === 0) return `${topic}: panels need a required core plugin to follow PTY topics`;
    if (scope.workspace === undefined) return 'only the tab’s workspace';
    return null;
  }
  return `${topic}: not a topic panels may follow`;
}

interface Request {
  id: number;
  method: string;
  params?: Record<string, unknown>;
}

/** What a panel plugin's manifest says. */
export interface PanelPlugin {
  id: string;
  entry: string;
  requires: string[];
  /** Contract ids from `[requires] uses` (ADR 0052 §5). */
  uses?: string[];
  /** The installed package's SHA-256: a reinstall loads the frame afresh. */
  hash?: string;
}

function overlayProps(slot: string, props: unknown): PanelOverlayProps | undefined {
  if ((slot !== 'popover' && slot !== 'dialog') || typeof props !== 'object' || props === null) return undefined;
  const p = props as Partial<PanelOverlayProps>;
  return typeof p.close === 'function' ? (p as PanelOverlayProps) : undefined;
}

/** The view props of a panel mounted in a view tab, if these are they. */
function viewProps(slot: string, props: unknown): ViewProps | undefined {
  if (slot !== 'view' || typeof props !== 'object' || props === null) return undefined;
  const p = props as Partial<ViewProps>;
  return p.view && p.connection ? (p as ViewProps) : undefined;
}

/** Maps mounted view-tab keys to their live `args` updater so preview tabs can switch
 * items in place without reloading the sandboxed iframe. */
const viewArgsSenders = new Map<string, (args: unknown) => void>();

/** Pushes updated `args` into an already-mounted view panel. Returns true if delivered. */
export function notifyPanelArgs(key: string, args: unknown): boolean {
  const send = viewArgsSenders.get(key);
  if (!send) return false;
  send(args);
  return true;
}

/**
 * Mounts a panel into `el`: a sandboxed frame of the plugin's entry, and the bridge.
 * Returns the unmount.
 */
export function mountPanel(
  k: Kernel,
  plugin: PanelPlugin,
  slot: string,
  contribution: { id: string; title: string },
  el: HTMLElement,
  props?: unknown,
): () => void {
  const tab = k.activeTab;
  const view = viewProps(slot, props);
  const overlay = overlayProps(slot, props);
  // A panel in a view tab acts for that tab's core and workspace, and one opened from a
  // composer for that thread's. Elsewhere it acts for the active tab at the time of each
  // call (a sidebar panel is not tied to one tab).
  const fixed = view
    ? { connectionId: view.connection.id, workspace: view.workspace, thread: view.thread }
    : overlay?.scope
      ? { connectionId: overlay.scope.connection, workspace: overlay.scope.workspace, thread: overlay.scope.thread }
      : undefined;
  const here = () => {
    if (fixed) return fixed;
    const t = k.activeTab;
    return {
      connectionId: t?.connection ?? k.connection.id,
      workspace: t?.workspace,
      thread: isThreadTab(t) ? t.thread : t?.thread,
    };
  };
  const canInsertComposer = Boolean(
    overlay?.insert || slot === 'inspector.tab' || slot === 'sidebar.section' || slot === 'view',
  );
  const scope: PanelScope = {
    get workspace() {
      return here().workspace;
    },
    threadWorkspace(thread) {
      const conn = k.connectionFor(here().connectionId);
      if (!conn) return undefined;
      for (const [ws, threads] of Object.entries(conn.threads)) if (threads.some((t) => t.id === thread)) return ws;
      return undefined;
    },
    requires: plugin.requires,
    uses: plugin.uses ?? [],
  };
  const doc = el.ownerDocument;
  const host = Object.assign(doc.createElement('div'), { className: 'kk-panel-host' });
  const loader = Object.assign(doc.createElement('div'), { className: 'kk-panel-loader' });
  loader.append(Object.assign(doc.createElement('span'), { className: 'kk-panel-loader-bar' }));
  const frame = doc.createElement('iframe');
  frame.setAttribute('sandbox', 'allow-scripts');
  frame.setAttribute('referrerpolicy', 'no-referrer');
  frame.setAttribute('allow', '');
  frame.title = contribution.title;
  frame.className = 'kk-panel kk-panel-loading';
  const cleanups: (() => void)[] = [];
  const subs = new Map<number, () => void>();
  const ownedPtys = new Set<string>();
  let port: MessagePort | undefined;
  let loads = 0;
  let inFlight = 0;
  let nextSub = 0;
  let closed = false;
  let revealed = false;
  let revealTimer: ReturnType<typeof setTimeout> | undefined;
  let latestArgs = view?.args;

  const reveal = () => {
    if (closed || revealed) return;
    revealed = true;
    clearTimeout(revealTimer);
    const show = () => !closed && (frame.classList.remove('kk-panel-loading'), loader.remove());
    (doc.defaultView?.requestAnimationFrame ?? ((fn: FrameRequestCallback) => fn(0)))(show);
  };

  const close = (why?: string) => {
    if (closed) return;
    closed = true;
    if (revealTimer !== undefined) {
      clearTimeout(revealTimer);
      revealTimer = undefined;
    }
    if (view && viewArgsSenders.get(view.view.key) === sendArgs) {
      viewArgsSenders.delete(view.view.key);
    }
    for (const d of subs.values()) d();
    subs.clear();
    for (const c of cleanups) c();
    port?.close();
    host.remove();
    if (why) {
      const p = doc.createElement('p');
      p.className = 'kk-muted';
      p.textContent = why;
      el.append(p);
    }
  };

  const send = (m: unknown) => {
    if (!closed) port?.postMessage(m);
  };

  const sendArgs = (args: unknown) => {
    latestArgs = args;
    send({ type: 'args', args });
  };
  if (view) viewArgsSenders.set(view.view.key, sendArgs);

  const ensureOwnedPty = async (
    conn: ReturnType<Kernel['pluginConnection']>,
    workspace: string | undefined,
    id: string,
  ) => {
    if (workspace === undefined || scope.requires.length === 0) {
      throw { code: 'permission_denied', message: 'only PTY sessions of the tab’s workspace' };
    }
    if (ownedPtys.has(id)) return;
    const listed = (await conn.call('pty.list', { workspace })) as {
      sessions: { id: string; plugin: string; workspace: string }[];
    };
    for (const s of listed.sessions) {
      if (s.workspace === workspace && scope.requires.includes(s.plugin)) ownedPtys.add(s.id);
    }
    if (!ownedPtys.has(id)) {
      throw {
        code: 'permission_denied',
        message: 'only PTY sessions owned by a required plugin in this tab’s workspace',
      };
    }
  };

  const answer = async (r: Request): Promise<unknown> => {
    const p = r.params ?? {};
    const { connectionId, workspace, thread } = here();
    const conn = k.pluginConnection(connectionId);
    switch (r.method) {
      case 'call': {
        const method = String(p.method);
        const why = panelRefusal(method, p.params, scope);
        if (why) throw { code: 'permission_denied', message: why };
        if (method === 'pty.list') {
          const reqParams = typeof p.params === 'object' && p.params !== null ? (p.params as Record<string, unknown>) : {};
          const pluginFilter = typeof reqParams.plugin === 'string' ? reqParams.plugin : undefined;
          if (pluginFilter !== undefined && !scope.requires.includes(pluginFilter)) {
            return { sessions: [] };
          }
          const result = (await conn.call('pty.list', {
            ...(workspace !== undefined ? { workspace } : {}),
            ...(pluginFilter !== undefined ? { plugin: pluginFilter } : {}),
          })) as { sessions: { id: string; plugin: string; workspace: string }[] };
          const sessions = result.sessions.filter((s) => s.workspace === workspace && scope.requires.includes(s.plugin));
          for (const s of sessions) ownedPtys.add(s.id);
          return { sessions };
        }
        if (method === 'pty.write' || method === 'pty.resize' || method === 'pty.close') {
          const reqParams = p.params as { id: string };
          await ensureOwnedPty(conn, workspace, reqParams.id);
          const result = (await conn.call(method as never, p.params as never)) as unknown;
          if (method === 'pty.close') ownedPtys.delete(reqParams.id);
          return result;
        }
        const params = method.includes('/') ? panelMethodParams(p.params, workspace, thread) : p.params;
        const result = (await conn.call(method as never, params as never)) as unknown;
        if (method === 'workspace.list') {
          // Panels see only the tab's workspace.
          const list = (result as { workspaces: { id: string }[] }).workspaces;
          return { workspaces: list.filter((w) => w.id === workspace) };
        }
        return result;
      }
      case 'subscribe': {
        const rawTopic = String(p.topic);
        const why = topicRefusal(rawTopic, scope);
        if (why) throw { code: 'permission_denied', message: why };
        if (rawTopic.startsWith('pty:')) {
          await ensureOwnedPty(conn, workspace, rawTopic.slice('pty:'.length));
        }
        const topic = panelTopic(rawTopic, workspace);
        const sub = ++nextSub;
        subs.set(sub, conn.subscribe(topic, Number(p.after ?? 0), (event) => send({ type: 'event', sub, event })));
        return { sub };
      }
      case 'watch': {
        const a = p.address as { connection?: string; workspace?: string; thread?: string } | undefined;
        if (workspace === undefined || !a || a.connection !== connectionId || a.workspace !== workspace || typeof a.thread !== 'string' || scope.threadWorkspace(a.thread) !== workspace) {
          throw { code: 'permission_denied', message: 'only threads of the tab’s workspace' };
        }
        const sub = ++nextSub;
        subs.set(sub, k.threads.watch({ connection: connectionId, workspace, thread: a.thread }, (view) => send({ type: 'thread', sub, view })));
        return { sub };
      }
      case 'unsubscribe':
      case 'unwatch': {
        const sub = Number(p.sub);
        subs.get(sub)?.();
        subs.delete(sub);
        return {};
      }
      case 'storage.get':
        return k.settings.value.pluginStorage[plugin.id]?.[String(p.key)];
      case 'storage.set':
      case 'storage.delete': {
        const store = { ...(k.settings.value.pluginStorage[plugin.id] ?? {}) };
        if (r.method === 'storage.set') store[String(p.key)] = String(p.value);
        else delete store[String(p.key)];
        k.settings.update({ pluginStorage: { ...k.settings.value.pluginStorage, [plugin.id]: store } });
        return {};
      }
      case 'notify': {
        const tone = p.tone === 'success' || p.tone === 'warning' || p.tone === 'danger' ? p.tone : 'info';
        k.notify(`${plugin.id}: ${String(p.message).slice(0, 300)}`, tone);
        return {};
      }
      case 'view.setTitle':
      case 'view.setStatus':
      case 'view.setDirty':
      case 'view.setArgs':
      case 'view.setCaptureKeys':
      case 'view.escape':
      case 'view.close': {
        if (!view) throw { code: 'method_not_found', message: `${r.method}: the panel is not in a view tab` };
        const h = view.view;
        if (r.method === 'view.setTitle') h.setTitle(String(p.title ?? ''));
        else if (r.method === 'view.setStatus') h.setStatus(p.status as 'idle');
        else if (r.method === 'view.setDirty') h.setDirty(p.dirty === true);
        else if (r.method === 'view.setArgs') h.setArgs(p.args);
        else if (r.method === 'view.setCaptureKeys') h.setCaptureKeys(p.capture === true);
        else if (r.method === 'view.escape') k.releaseKeyCapture();
        else h.close();
        return {};
      }
      case 'ui.openView': {
        // Only the panel's own views, acting for the panel's core, workspace and thread.
        const opts: {
          pane: 'active' | 'split';
          reuse?: boolean;
          preview?: boolean;
          connection: string;
          workspace?: string;
          thread?: string;
        } = {
          pane: p.pane === 'split' ? 'split' : 'active',
          connection: connectionId,
        };
        if (p.reuse === true) opts.reuse = true;
        if (p.preview === true) opts.preview = true;
        if (workspace !== undefined) opts.workspace = workspace;
        if (thread !== undefined) opts.thread = thread;
        try {
          return { key: k.openPluginView(plugin.id, String(p.id), p.args, opts) };
        } catch (e) {
          throw { code: 'not_found', message: e instanceof Error ? e.message : String(e) };
        }
      }
      case 'ui.openExternal':
        return { opened: await k.openExternal(plugin.id, String(p.url ?? '')) };
      case 'ui.close': {
        if (!overlay) throw { code: 'method_not_found', message: 'ui.close: the panel is not in a popover or dialog' };
        overlay.close();
        return {};
      }
      case 'composer.insert': {
        const snippet = String(p.text ?? '').slice(0, 100_000);
        if (overlay?.insert) {
          overlay.insert(snippet);
          return { inserted: true };
        }
        if (!canInsertComposer) {
          throw { code: 'method_not_found', message: 'composer.insert: not available in this slot' };
        }
        if (workspace === undefined || thread === undefined) {
          return { inserted: false };
        }
        return { inserted: k.insertIntoComposer(snippet, { connection: connectionId, workspace, thread }) };
      }
      case 'commands.run': {
        const id = String(p.id);
        if (!id.startsWith(`${plugin.id}.`)) throw { code: 'permission_denied', message: 'panels run only their own commands' };
        return (await k.commands.run(id, p.args)) ?? null;
      }
      default:
        throw { code: 'method_not_found', message: `no bridge method ${r.method}` };
    }
  };

  const onPortMessage = (e: MessageEvent) => {
    if (typeof e.data === 'object' && e.data !== null && (e.data as { type?: unknown }).type === 'ready') {
      reveal();
      return;
    }
    let size = 0;
    try {
      size = JSON.stringify(e.data).length;
    } catch {
      return;
    }
    const r = e.data as Request;
    if (typeof r !== 'object' || r === null || typeof r.id !== 'number' || typeof r.method !== 'string') return;
    if (size > MAX_MESSAGE) {
      send({ id: r.id, error: { code: 'invalid_request', message: 'the message is over 1 MiB' } });
      return;
    }
    if (inFlight >= MAX_IN_FLIGHT) {
      send({ id: r.id, error: { code: 'invalid_request', message: 'too many calls in flight' } });
      return;
    }
    inFlight++;
    answer(r).then(
      (result) => send({ id: r.id, result: result ?? null }),
      (err: unknown) => {
        const e2 = err as { code?: unknown; message?: unknown; data?: { code?: unknown } };
        const code = typeof e2?.code === 'string' ? e2.code : typeof e2?.data?.code === 'string' ? e2.data.code : 'internal';
        send({ id: r.id, error: { code, message: String(e2?.message ?? err) } });
      },
    ).finally(() => inFlight--);
  };

  frame.addEventListener('load', () => {
    loads++;
    if (loads > 1) {
      // It loaded another document: it must not keep the bridge.
      close('This panel navigated away and was closed.');
      return;
    }
    const channel = new MessageChannel();
    port = channel.port1;
    port.onmessage = onPortMessage;
    // The frame's origin is opaque, so the target is '*'; it goes to this window, once.
    frame.contentWindow?.postMessage({ type: 'kumikit.panel', version: 1 }, '*', [channel.port2]);
    send({
      type: 'hello',
      hello: {
        slot,
        contribution: contribution.id,
        address: fixed
          ? {
              connection: fixed.connectionId,
              ...(fixed.workspace !== undefined ? { workspace: fixed.workspace } : {}),
              ...(fixed.thread !== undefined ? { thread: fixed.thread } : {}),
            }
          : tab
            ? {
                connection: tab.connection,
                ...(tab.workspace !== undefined ? { workspace: tab.workspace } : {}),
                ...(isThreadTab(tab) ? (tab.thread ? { thread: tab.thread } : {}) : tab.thread ? { thread: tab.thread } : {}),
              }
            : { connection: here().connectionId },
        ...(view ? { view: { key: view.view.key, ...(latestArgs !== undefined ? { args: latestArgs } : {}) } } : {}),
        ...(canInsertComposer ? { composer: true } : {}),
        theme: { tokens: { ...k.theme.tokens }, appearance: k.theme.appearance },
      },
    });
    // Fallback reveal for panels built against an older SDK that does not send `ready`.
    revealTimer = setTimeout(reveal, 250);
    cleanups.push(k.theme.onChange(() => send({ type: 'theme', tokens: { ...k.theme.tokens }, appearance: k.theme.appearance })));
  });
  frame.src = k.platform.pluginUrl(plugin.id, plugin.entry, plugin.hash);
  host.append(loader, frame);
  el.append(host);
  return () => close();
}
