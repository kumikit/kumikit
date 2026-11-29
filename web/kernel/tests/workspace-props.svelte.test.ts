// @vitest-environment jsdom
/** Workspace context without a thread (ADR 0039): sidebar sections and inspector tabs get
 * the active tab's core and workspace, follow it, and are not remounted by anything else. */
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import type { InspectorProps, WorkspaceProps } from '@kumikit/ui-sdk';
import { Kernel } from '../src/app.svelte';
import RightSidebar from '../src/ui/RightSidebar.svelte';
import Sidebar from '../src/ui/Sidebar.svelte';
import { FakeCore, ManualTimers, settle } from './fake-core';

async function setup() {
  const core = new FakeCore();
  core.handle('workspace.list', () => ({
    workspaces: [
      { id: 'w1', name: 'one', root: '/one' },
      { id: 'w2', name: 'two', root: '/two' },
    ],
  }));
  core.handle('thread.list', () => ({ threads: [] }));
  const kernel = new Kernel({ platform: { ...core.platform(), registry: undefined }, timers: new ManualTimers() });
  await kernel.start();
  await settle();
  return kernel;
}

beforeEach(() => {
  vi.stubGlobal('fetch', async () => new Response('{}'));
  localStorage.clear();
});
afterEach(() => vi.unstubAllGlobals());

describe('workspace props', () => {
  it('names the active workspace with or without a thread, and none for a view without one', async () => {
    const k = await setup();
    expect(k.workspaceProps().workspace).toBeUndefined();
    expect(k.workspaceProps().connection.id).toBe('local');
    k.openTab('local', 'w1');
    expect(k.workspaceProps().workspace).toBe('w1');
    k.openTab('local', 'w2', 't9');
    expect(k.workspaceProps().workspace).toBe('w2');
    k.openView('acme.term', 'term', undefined, { connection: 'local' });
    expect(k.workspaceProps().workspace).toBeUndefined();
    k.openView('acme.term', 'term', undefined, { connection: 'local', workspace: 'w1' });
    expect(k.workspaceProps().workspace).toBe('w1');
  });

  it('a sidebar section follows the workspace and is not remounted by other changes', async () => {
    const k = await setup();
    const seen: (string | undefined)[] = [];
    k.slots.register('acme.files', 'sidebar.section', {
      id: 'files',
      title: 'Files',
      mount(_el: HTMLElement, props: WorkspaceProps) {
        seen.push(props.workspace);
      },
    });
    const target = document.createElement('div');
    document.body.append(target);
    const comp = mount(Sidebar, { target, props: { kernel: k } });
    flushSync();
    k.openTab('local', 'w1');
    flushSync();
    k.toggleRightSidebar(true);
    k.setLeftSidebarWidth(300);
    flushSync();
    k.openTab('local', 'w2');
    flushSync();
    expect(seen).toEqual([undefined, 'w1', 'w2']);
    unmount(comp);
    target.remove();
  });

  it('an inspector tab gets the workspace before any thread is open', async () => {
    const k = await setup();
    const seen: Pick<InspectorProps, 'workspace' | 'address'>[] = [];
    k.slots.register('acme.files', 'inspector.tab', {
      id: 'files',
      title: 'Files',
      mount(_el: HTMLElement, props: InspectorProps) {
        seen.push({ workspace: props.workspace, address: props.address });
      },
    });
    k.openTab('local', 'w1');
    k.toggleRightSidebar(true);
    const target = document.createElement('div');
    document.body.append(target);
    const comp = mount(RightSidebar, { target, props: { kernel: k } });
    flushSync();
    k.openTab('local', 'w1', 't1');
    flushSync();
    expect(seen).toEqual([
      { workspace: 'w1', address: undefined },
      { workspace: 'w1', address: { connection: 'local', workspace: 'w1', thread: 't1' } },
    ]);
    unmount(comp);
    target.remove();
  });
});
