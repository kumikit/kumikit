// @vitest-environment jsdom
/** Plugin views as tabs (06-client, Layout and splits; ADR 0039). */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import type { ViewProps } from '@kumikit/ui-sdk';
import { Kernel } from '../src/app.svelte';
import {
  defaultLayout,
  isViewTab,
  nextViewKey,
  parseLayout,
  splitLeaf,
  updateViewTab,
  viewTabs,
  type LayoutNode,
} from '../src/layout/layout';
import { parseSettings, type ViewTab } from '../src/settings/settings.svelte';
import { FakeCore, platformOf, settle } from './fake-core';

class MemoryStorage {
  items = new Map<string, string>();
  getItem(key: string): string | null {
    return this.items.get(key) ?? null;
  }
  setItem(key: string, value: string): void {
    this.items.set(key, value);
  }
}

function core(): FakeCore {
  const c = new FakeCore();
  c.handle('workspace.list', () => ({ workspaces: [{ id: 'w1', name: 'proj', root: '/p' }] }));
  c.handle('thread.list', () => ({ threads: [] }));
  return c;
}

async function kernel(storage = new MemoryStorage()) {
  const k = new Kernel({ platform: platformOf({ local: core() }), storage });
  await k.start();
  await settle();
  return { k, storage };
}

beforeEach(() => {
  vi.stubGlobal('fetch', async () => new Response('{}'));
});
afterEach(() => {
  vi.unstubAllGlobals();
});

const view = (key: string, extra: Partial<ViewTab> = {}): ViewTab => ({
  kind: 'view',
  key,
  plugin: 'acme.term',
  view: 'term',
  connection: 'local',
  ...extra,
});

describe('the layout model with view tabs', () => {
  it('parses saved view tabs next to workspace tabs and drops broken or repeated ones', () => {
    const raw = {
      kind: 'split',
      id: 'split-1',
      direction: 'horizontal',
      ratio: 0.5,
      first: {
        kind: 'leaf',
        id: 'pane-1',
        activeTab: 1,
        tabs: [
          { connection: 'local', workspace: 'w1', thread: 't1' },
          { kind: 'view', key: 'view-1', plugin: 'acme.term', view: 'term', connection: 'local', workspace: 'w1', args: { session: 's1' }, title: 'zsh' },
          { kind: 'view', key: 'nope', plugin: 'acme.term', view: 'term', connection: 'local' },
          { kind: 'view', key: 'view-3', view: 'term', connection: 'local' },
          { kind: 'other', connection: 'local', workspace: 'w1' },
        ],
      },
      second: {
        kind: 'leaf',
        id: 'pane-2',
        activeTab: 0,
        tabs: [
          { kind: 'view', key: 'view-1', plugin: 'acme.term', view: 'term', connection: 'local' },
          { kind: 'view', key: 'view-2', plugin: 'acme.term', view: 'term', connection: 'local' },
        ],
      },
    };
    const layout = parseLayout(raw, [], 0);
    expect(viewTabs(layout).map((v) => [v.pane, v.tab.key])).toEqual([
      ['pane-1', 'view-1'],
      ['pane-2', 'view-2'],
    ]);
    const first = layout.kind === 'split' && layout.first.kind === 'leaf' ? layout.first : undefined;
    expect(first?.tabs).toEqual([
      { connection: 'local', workspace: 'w1', thread: 't1' },
      view('view-1', { workspace: 'w1', args: { session: 's1' }, title: 'zsh' }),
    ]);
    expect(nextViewKey(layout)).toBe('view-3');
  });

  it('splitting a view tab opens its workspace draft, or an empty pane without one', () => {
    const withWs = splitLeaf(defaultLayout([view('view-1', { workspace: 'w1' })]), 'pane-1', 'horizontal');
    expect(viewTabs(withWs.root)).toHaveLength(1);
    const second = (r: LayoutNode) => (r.kind === 'split' && r.second.kind === 'leaf' ? r.second.tabs : undefined);
    expect(second(withWs.root)).toEqual([{ connection: 'local', workspace: 'w1' }]);
    const bare = splitLeaf(defaultLayout([view('view-1')]), 'pane-1', 'vertical');
    expect(second(bare.root)).toEqual([]);
  });

  it('updates one view tab by key, leaving the tree alone when the key is unknown', () => {
    const root = defaultLayout([{ connection: 'local', workspace: 'w1' }, view('view-1')]);
    const next = updateViewTab(root, 'view-1', (t) => ({ ...t, title: 'build' }));
    expect(next.kind === 'leaf' && next.tabs[1]).toEqual(view('view-1', { title: 'build' }));
    expect(updateViewTab(root, 'view-9', (t) => t)).toBe(root);
  });
});

describe('view tabs in the kernel', () => {
  it('opens several instances of a view, each with its own args, in the active pane or a split', async () => {
    const { k } = await kernel();
    k.openTab('local', 'w1');
    const a = k.openView('acme.term', 'term', { shell: 'zsh' });
    const b = k.openView('acme.term', 'term', { shell: 'bash' });
    expect([a, b]).toEqual(['view-1', 'view-2']);
    expect(k.tabs.map((t) => (isViewTab(t) ? [t.key, t.args, t.workspace] : t.workspace))).toEqual([
      'w1',
      ['view-1', { shell: 'zsh' }, 'w1'],
      ['view-2', { shell: 'bash' }, 'w1'],
    ]);
    expect(k.activeIndex).toBe(2);

    const c = k.openView('acme.term', 'term', undefined, { pane: 'split' });
    expect(k.paneCount).toBe(2);
    expect(k.tabs).toEqual([view(c, { workspace: 'w1' })]);
    expect(k.activeWorkspace).toEqual({ connection: 'local', workspace: 'w1' });
    expect(k.activeThread).toBeUndefined();
  });

  it('a workspace tab and a view tab of the same workspace stay apart', async () => {
    const { k } = await kernel();
    const key = k.openView('acme.term', 'term', undefined, { connection: 'local', workspace: 'w1' });
    k.openTab('local', 'w1', 't1');
    expect(k.tabs).toEqual([view(key, { workspace: 'w1' }), { connection: 'local', workspace: 'w1', thread: 't1' }]);
    k.startDraftThread();
    expect(k.tabs[1]).toEqual({ connection: 'local', workspace: 'w1' });
    expect(k.tabs[0]).toEqual(view(key, { workspace: 'w1' }));
  });

  it('restores view tabs, their saved args and titles at start', async () => {
    const storage = new MemoryStorage();
    const first = await kernel(storage);
    const key = first.k.openView('acme.term', 'term', { session: 's1' });
    const handle = first.k.viewHandle(key);
    handle.setTitle('zsh — ~/p');
    handle.setArgs({ session: 's2' });
    handle.setStatus('running');
    handle.setDirty(true);

    const again = await kernel(storage);
    expect(again.k.tabs).toEqual([view(key, { args: { session: 's2' }, title: 'zsh — ~/p' })]);
    // Status and the dirty flag belong to the running view, not to the saved tab.
    expect(again.k.viewState).toEqual({});
  });

  it('builds the mount props from the tab: its own core, workspace, args and handle', async () => {
    const { k } = await kernel();
    k.openTab('local', 'w1');
    const key = k.openView('acme.term', 'term', { n: 1 });
    const tab = k.tabs.find(isViewTab)!;
    const props: ViewProps = k.viewProps(tab);
    expect(props.args).toEqual({ n: 1 });
    expect(props.workspace).toBe('w1');
    expect(props.connection.id).toBe('local');
    expect(props.view.key).toBe(key);
    // The args are a copy: changing them changes nothing saved.
    (props.args as { n: number }).n = 2;
    expect(k.tabs.find(isViewTab)!.args).toEqual({ n: 1 });
  });

  it('keeps status and dirty per instance, and asks before closing a dirty view', async () => {
    const { k } = await kernel();
    const a = k.openView('acme.term', 'term');
    const b = k.openView('acme.term', 'term');
    k.viewHandle(a).setStatus('attention');
    k.viewHandle(b).setDirty(true);
    k.viewHandle(b).setStatus('bogus' as 'idle');
    expect(k.viewState).toEqual({ [a]: { status: 'attention' }, [b]: { dirty: true } });

    k.closeTab(1);
    expect(k.dialog?.kind).toBe('confirm');
    expect(k.tabs).toHaveLength(2);
    const d = k.dialog;
    if (d?.kind === 'confirm') await d.onConfirm();
    k.dialog = undefined;
    expect(k.tabs.map((t) => isViewTab(t) && t.key)).toEqual([a]);
    expect(k.viewState).toEqual({ [a]: { status: 'attention' } });

    // A handle whose tab is gone does nothing.
    k.viewHandle(b).setTitle('late');
    k.viewHandle(b).setDirty(true);
    expect(k.viewState).toEqual({ [a]: { status: 'attention' } });

    // A view that is not dirty closes at once.
    k.closeTab(0);
    expect(k.dialog).toBeUndefined();
    expect(k.tabs).toEqual([]);
    expect(k.viewState).toEqual({});
  });

  it('a view closes itself without asking, and setArgs drops args that are not JSON', async () => {
    const { k } = await kernel();
    const a = k.openView('acme.term', 'term', { n: 1 });
    const h = k.viewHandle(a);
    h.setArgs(1n);
    expect(k.tabs[0]).toEqual(view(a));
    h.setDirty(true);
    h.close();
    expect(k.tabs).toEqual([]);
    expect(k.dialog).toBeUndefined();
  });

  it('moves a tab into a new split, and closes other tabs but dirty views', async () => {
    const { k } = await kernel();
    k.openTab('local', 'w1');
    const a = k.openView('acme.term', 'term');
    const b = k.openView('acme.term', 'term');
    k.moveTabToSplit(b);
    expect(k.paneCount).toBe(2);
    expect(k.tabs).toEqual([view(b, { workspace: 'w1' })]);
    k.focusView(a);
    expect(k.activeTab).toEqual(view(a, { workspace: 'w1' }));

    k.openView('acme.term', 'term');
    k.viewHandle(a).setDirty(true);
    const c = k.openView('acme.term', 'term');
    k.closeOtherTabs(c);
    expect(k.tabs.map((t) => (isViewTab(t) ? t.key : t.workspace))).toEqual([a, c]);
  });

  it('removing a workspace closes its views too; clearing a thread leaves them', async () => {
    const { k } = await kernel();
    k.openTab('local', 'w1', 't1');
    k.openView('acme.term', 'term');
    const free = k.openView('acme.term', 'term', undefined, { connection: 'local' });
    k.connections[0]!.call = (async () => ({})) as never;
    await k.archiveThread('local', 'w1', 't1');
    expect(k.tabs.length).toBe(3);
    await k.deleteWorkspace('local', 'w1');
    expect(k.tabs).toEqual([view(free)]);
  });

  it('migrates nothing it does not know: old settings load as before', () => {
    const parsed = parseSettings(JSON.stringify({ tabs: [{ connection: 'local', workspace: 'w1' }], activeTab: 0 }));
    expect(parsed.layout).toEqual(defaultLayout([{ connection: 'local', workspace: 'w1' }]));
  });
});

describe('opening views (ctx.ui.openView, view.open, the palette)', () => {
  const contribution = (id: string, extra: object = {}) => ({ id, title: `T ${id}`, mount() {}, ...extra });

  it('opens only views the plugin registered, and reuses an instance with the same args', async () => {
    const { k } = await kernel();
    k.openTab('local', 'w1');
    expect(() => k.openPluginView('acme.term', 'term')).toThrow('acme.term has no view term');
    k.slots.register('acme.term', 'view', contribution('term'));
    const a = k.openPluginView('acme.term', 'term', { cwd: 'src' });
    k.selectTab(0);
    expect(k.openPluginView('acme.term', 'term', { cwd: 'src' }, { reuse: true })).toBe(a);
    expect(k.activeTab).toEqual(view(a, { workspace: 'w1', args: { cwd: 'src' } }));
    const b = k.openPluginView('acme.term', 'term', { cwd: 'lib' }, { reuse: true });
    expect(b).not.toBe(a);
    const c = k.openPluginView('acme.term', 'term', { cwd: 'src' }, { pane: 'split' });
    expect(c).not.toBe(a);
    expect(k.paneCount).toBe(2);
  });

  it('offers one palette entry per registered view, gone when the plugin is removed', async () => {
    const { k } = await kernel();
    k.slots.register('acme.term', 'view', contribution('term'));
    k.slots.register('acme.term', 'view', contribution('raw', { palette: false }));
    await settle();
    const entries = () => k.commands.commands.filter((c) => c.id.startsWith('view.open:')).map((c) => [c.id, c.title, c.source]);
    expect(entries()).toEqual([['view.open:acme.term/term', 'Open T term', 'acme.term']]);
    await k.commands.run('view.open:acme.term/term');
    expect(k.tabs).toEqual([view('view-1')]);
    k.slots.removePlugin('acme.term');
    await settle();
    expect(entries()).toEqual([]);
  });

  it('view.open names the view as <plugin>/<id> and returns the key', async () => {
    const { k } = await kernel();
    k.slots.register('acme.term', 'view', contribution('term'));
    await expect(k.commands.run('view.open', { view: 'term' })).rejects.toThrow('<plugin>/<view id>');
    await expect(k.commands.run('view.open', { view: 'acme.term/term', args: { n: 1 }, pane: 'split' })).resolves.toBe('view-1');
    expect(k.tabs).toEqual([view('view-1', { args: { n: 1 } })]);
  });

  it('ctx.ui.openView opens the calling plugin\'s own view only', async () => {
    const { k } = await kernel();
    const { createContext } = await import('../src/plugins/context');
    k.slots.register('acme.term', 'view', contribution('term'));
    const other = createContext(k, 'other.plugin', []);
    expect(() => other.ui.openView?.('term')).toThrow('other.plugin has no view term');
    const ctx = createContext(k, 'acme.term', []);
    expect(ctx.ui.openView?.('term', { n: 2 })).toBe('view-1');
    expect(k.tabs).toEqual([view('view-1', { args: { n: 2 } })]);
  });
});
