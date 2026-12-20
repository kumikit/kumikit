// @vitest-environment jsdom
/** Tests for status bar cleanup, VS Code-style preview tabs, singleton views per
 * workspace, workspace-scoped tab drag-and-drop onto thread tabs, and tab bar overflow. */
import { PROTOCOL_VERSION } from '@kumikit/protocol';
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import { Kernel } from '../src/app.svelte';
import { isThreadTab, isViewTab, viewTabs } from '../src/layout/layout';
import { hashQuery, type ClientPluginEntry, type Platform } from '../src/platform/index';
import StatusBar from '../src/ui/StatusBar.svelte';
import { FakeCore, settle } from './fake-core';

async function makeKernel() {
  const c = new FakeCore();
  c.handle('core.hello', () => ({
    protocol: PROTOCOL_VERSION,
    core: { version: '0', name: 'fake', os: 'linux' },
    plugins: [
      { id: 'acme.files', version: '0.1.0', contributes: { providers: [], commands: [], settings: false } },
      { id: 'acme.term', version: '0.1.0', contributes: { providers: [], commands: [], settings: false } },
    ],
    capabilities: ['threads', 'approvals', 'plugins', 'providers', 'workspace_events', 'plugin_topics', 'confirm'],
  }));
  c.handle('workspace.list', () => ({
    workspaces: [
      { id: 'w1', name: 'proj-a', root: '/a' },
      { id: 'w2', name: 'proj-b', root: '/b' },
    ],
  }));
  c.handle('thread.list', () => ({ threads: [] }));
  const entries: ClientPluginEntry[] = [
    {
      id: 'acme.ui-files',
      version: '0.1.0',
      source: 'installed',
      manifest: {
        id: 'acme.ui-files',
        name: 'Files',
        version: '0.1.0',
        kind: ['ui'],
        ui: { entry: 'index.html', isolation: 'iframe' },
        requires: { core: ['acme.files@^0.1'] },
        contributes: {
          slots: [{ slot: 'view', id: 'file', title: 'File', palette: false, scope: 'workspace' }],
        },
      },
    },
    {
      id: 'acme.ui-term',
      version: '0.1.0',
      source: 'installed',
      manifest: {
        id: 'acme.ui-term',
        name: 'Terminal',
        version: '0.1.0',
        kind: ['ui'],
        ui: { entry: 'index.html', isolation: 'iframe' },
        requires: { core: ['acme.term@^0.1'] },
        contributes: {
          slots: [
            {
              slot: 'view',
              id: 'terminal',
              title: 'Terminal',
              singleton: true,
              scope: 'workspace',
              placements: ['view', 'inspector.tab'],
            },
          ],
        },
      },
    },
  ];
  const platform: Platform = {
    ...c.platform(),
    pluginUrl: (id, path, hash) => `kk-test://${id}/${path}${hashQuery(hash)}`,
    clientPlugins: {
      list: async () => entries,
      install: async () => {
        throw new Error('no');
      },
      remove: async () => {},
    },
  };
  const k = new Kernel({ platform });
  await k.start();
  await settle();
  // Register a global-scoped inline view as well.
  k.slots.register('acme.ui-browser', 'view', {
    id: 'browser',
    title: 'Browser',
    scope: 'global',
    placements: ['view', 'inspector.tab'],
    mount: () => () => {},
  });
  return k;
}

describe('status bar', () => {
  let target: HTMLElement;
  beforeEach(() => {
    target = document.createElement('div');
    document.body.append(target);
  });
  afterEach(() => {
    target.remove();
  });

  it('omits Connected text when ready and provides an icon button for Cores', async () => {
    const k = await makeKernel();
    const bar = mount(StatusBar, { target, props: { kernel: k } });
    flushSync();
    expect(target.textContent).not.toContain('Connected');
    const coresBtn = target.querySelector<HTMLButtonElement>('button[aria-label="Manage cores"]');
    expect(coresBtn).not.toBeNull();
    coresBtn!.click();
    flushSync();
    expect(k.main).toEqual({ kind: 'cores' });
    void unmount(bar);
  });
});

describe('preview tabs, singletons, and workspace-scoped drag-and-drop', () => {
  it('reuses a preview tab on single-click and pins it on non-preview open', async () => {
    const k = await makeKernel();
    k.openTab('local', 'w1');
    const k1 = k.openPluginView('acme.ui-files', 'file', { path: 'a.ts' }, { preview: true, reuse: true });
    const k2 = k.openPluginView('acme.ui-files', 'file', { path: 'b.ts' }, { preview: true, reuse: true });
    expect(k2).toBe(k1);
    const v1 = viewTabs(k.layoutRoot).find((v) => v.tab.key === k1);
    expect(v1?.tab.preview).toBe(true);
    expect(v1?.tab.args).toEqual({ path: 'b.ts' });

    // Opening the same file without `preview` (double-click) pins the tab.
    const kPin = k.openPluginView('acme.ui-files', 'file', { path: 'b.ts' }, { reuse: true });
    expect(kPin).toBe(k1);
    expect(viewTabs(k.layoutRoot).find((v) => v.tab.key === k1)?.tab.preview).toBeUndefined();

    // Now single-clicking a new file opens a fresh preview tab while the pinned tab stays open.
    const k3 = k.openPluginView('acme.ui-files', 'file', { path: 'c.ts' }, { preview: true, reuse: true });
    expect(k3).not.toBe(k1);
    expect(viewTabs(k.layoutRoot)).toHaveLength(2);
  });

  it('keeps at most one singleton terminal tab per workspace', async () => {
    const k = await makeKernel();
    k.openTab('local', 'w1');
    const t1 = k.openPluginView('acme.ui-term', 'terminal');
    const t1Again = k.openPluginView('acme.ui-term', 'terminal');
    expect(t1Again).toBe(t1);

    k.openTab('local', 'w2');
    const t2 = k.openPluginView('acme.ui-term', 'terminal');
    expect(t2).not.toBe(t1);
    expect(viewTabs(k.layoutRoot)).toHaveLength(2);
  });

  it('restricts attaching workspace-scoped views to their own project tab while allowing global views anywhere', async () => {
    const k = await makeKernel();
    k.openTab('local', 'w1');
    const fileW1 = k.openPluginView('acme.ui-files', 'file', { path: 'a.ts' }, { reuse: true });
    const browser = k.openPluginView('acme.ui-browser', 'browser');
    k.openTab('local', 'w2');
    // Active tab is now w2 (`proj-b`).
    const paneId = k.activePaneId;

    // File from w1 cannot be dropped onto w2's right edge.
    const checkWrong = k.canDropTab(
      { kind: 'tab', paneId, key: fileW1 },
      { kind: 'pane', paneId, zone: 'right' },
    );
    expect(checkWrong.ok).toBe(false);
    expect(checkWrong.reason).toContain('proj-a');

    // Global-scoped Browser CAN attach to w2's right edge.
    const checkGlobal = k.canDropTab(
      { kind: 'tab', paneId, key: browser },
      { kind: 'pane', paneId, zone: 'right' },
    );
    expect(checkGlobal.ok).toBe(true);
    k.executeTabDrop(
      { kind: 'tab', paneId, key: browser },
      { kind: 'pane', paneId, zone: 'right' },
    );
    const w2Tab = k.activePane.tabs.find((t) => isThreadTab(t) && t.workspace === 'w2');
    expect(isThreadTab(w2Tab) && w2Tab.splits?.kind).toBe('split');

    // Switching to w1 allows attaching fileW1 to w1's bottom edge.
    const w1Idx = k.activePane.tabs.findIndex((t) => isThreadTab(t) && t.workspace === 'w1');
    k.selectTab(w1Idx, paneId);
    const checkSame = k.canDropTab(
      { kind: 'tab', paneId, key: fileW1 },
      { kind: 'pane', paneId, zone: 'bottom' },
    );
    expect(checkSame.ok).toBe(true);
    k.executeTabDrop(
      { kind: 'tab', paneId, key: fileW1 },
      { kind: 'pane', paneId, zone: 'bottom' },
    );
    const attached = viewTabs(k.layoutRoot).find((v) => v.tab.key === fileW1);
    expect(attached?.attachedTo).toBe('local/w1');

    // Detaching back to the tab bar restores it as a top-level view tab.
    k.executeTabDrop(
      { kind: 'attached', paneId, ownerKey: 'local/w1', key: fileW1 },
      { kind: 'tabbar', paneId, insertIndex: 0 },
    );
    expect(isViewTab(k.activePane.tabs[0])).toBe(true);
    expect(viewTabs(k.layoutRoot).find((v) => v.tab.key === fileW1)?.attachedTo).toBeUndefined();
  });
});
