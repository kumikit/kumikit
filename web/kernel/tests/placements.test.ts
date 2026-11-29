// @vitest-environment jsdom
/** Placements and Move to… (07-ui-plugins; ADR 0039). */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { Kernel } from '../src/app.svelte';
import { isViewTab } from '../src/layout/layout';
import { SlotRegistry, placementsOf, type Entry } from '../src/slots/registry.svelte';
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

async function kernel(storage = new MemoryStorage()) {
  const c = new FakeCore();
  c.handle('workspace.list', () => ({ workspaces: [{ id: 'w1', name: 'proj', root: '/p' }] }));
  c.handle('thread.list', () => ({ threads: [] }));
  const k = new Kernel({ platform: platformOf({ local: c }), storage });
  await k.start();
  await settle();
  return k;
}

const files = { id: 'files', title: 'Files', placements: ['inspector.tab', 'view', 'sidebar.section'] as const, mount() {} };

beforeEach(() => {
  vi.stubGlobal('fetch', async () => new Response('{}'));
});
afterEach(() => {
  vi.unstubAllGlobals();
});

describe('placementsOf', () => {
  const entry = (slot: string, placements?: unknown): Entry =>
    ({ plugin: 'a.b', slot, contribution: { id: 'x', title: 'X', placements, mount() {} } }) as unknown as Entry;

  it('lists the default first, then the other placeable slots in menu order', () => {
    expect(placementsOf(entry('view', ['sidebar.section', 'view', 'inspector.tab']))).toEqual(['view', 'sidebar.section', 'inspector.tab']);
  });

  it('cannot move without placements, from a slot that is not placeable, or to its own slot only', () => {
    expect(placementsOf(entry('view'))).toEqual([]);
    expect(placementsOf(entry('view', ['view']))).toEqual([]);
    expect(placementsOf(entry('statusbar.item', ['statusbar.item', 'view']))).toEqual([]);
    // A list that leaves out the default slot is refused as a whole.
    expect(placementsOf(entry('view', ['inspector.tab']))).toEqual([]);
    expect(placementsOf(entry('view', ['view', 'statusbar.item', 'thread.view']))).toEqual([]);
  });

  it('the registry lists a moved contribution where it was moved, and ignores choices it may not make', () => {
    let chosen: Record<string, string> = { 'a.b/x': 'inspector.tab', 'a.b/y': 'inspector.tab' };
    const r = new SlotRegistry(undefined, (key) => chosen[key] as never);
    r.register('a.b', 'view', { id: 'x', title: 'X', placements: ['view', 'inspector.tab'], mount() {} });
    r.register('a.b', 'view', { id: 'y', title: 'Y', mount() {} });
    expect(r.in('inspector.tab').map((e) => e.contribution.id)).toEqual(['x']);
    expect(r.in('view').map((e) => e.contribution.id)).toEqual(['y']);
    chosen = {};
    expect(r.in('view').map((e) => e.contribution.id)).toEqual(['x', 'y']);
  });
});

describe('moving a contribution', () => {
  it('moves between the right sidebar, a main tab and the left sidebar, and shows it there', async () => {
    const k = await kernel();
    k.openTab('local', 'w1');
    k.slots.register('acme.files', 'inspector.tab', files);
    expect(k.moveTargets('acme.files/files')).toEqual(['sidebar.section', 'view']);
    k.openInspectorPlugin('acme.files/files');

    k.moveContribution('acme.files/files', 'view');
    expect(k.slotsIn('inspector.tab')).toEqual([]);
    expect(k.slotsIn('view').map((e) => e.contribution.id)).toEqual(['files']);
    expect(k.openInspectorTabs).toEqual([]);
    expect(k.activeTab).toMatchObject({ kind: 'view', plugin: 'acme.files', view: 'files', workspace: 'w1' });
    expect(k.settings.value.placements).toEqual({ 'acme.files/files': 'view' });
    expect(k.moveTargets('acme.files/files')).toEqual(['sidebar.section', 'inspector.tab']);

    // Leaving the main area closes every view tab of it.
    k.openView('acme.files', 'files');
    k.moveContribution('acme.files/files', 'sidebar.section');
    expect(k.allTabs.filter(isViewTab)).toEqual([]);
    expect(k.slotsIn('sidebar.section').map((e) => e.contribution.id)).toEqual(['files']);
    expect(k.leftSidebarOpen).toBe(true);

    // Back to its default: the saved choice goes away.
    k.moveContribution('acme.files/files', 'inspector.tab');
    expect(k.settings.value.placements).toEqual({});
    expect(k.rightSidebarOpen).toBe(true);
    expect(k.activeInspectorTab).toBe('acme.files/files');
  });

  it('refuses moves to places a contribution did not declare, and contributions that cannot move', async () => {
    const k = await kernel();
    k.slots.register('acme.files', 'inspector.tab', { ...files, placements: ['inspector.tab', 'view'] });
    k.slots.register('acme.git', 'inspector.tab', { id: 'graph', title: 'Graph', mount() {} });
    k.moveContribution('acme.files/files', 'sidebar.section');
    k.moveContribution('acme.git/graph', 'view');
    k.moveContribution('acme.none/x', 'view');
    expect(k.settings.value.placements).toEqual({});
    expect(k.moveTargets('acme.git/graph')).toEqual([]);
  });

  it('keeps the choice across restarts, applied when the plugin registers again', async () => {
    const storage = new MemoryStorage();
    const k1 = await kernel(storage);
    k1.slots.register('acme.files', 'inspector.tab', files);
    k1.moveContribution('acme.files/files', 'sidebar.section');

    const k2 = await kernel(storage);
    expect(k2.settings.value.placements).toEqual({ 'acme.files/files': 'sidebar.section' });
    k2.slots.register('acme.files', 'inspector.tab', files);
    expect(k2.slotsIn('sidebar.section').map((e) => e.contribution.id)).toEqual(['files']);
    expect(k2.slotsIn('inspector.tab')).toEqual([]);
  });

  it('tells a mounted contribution where it is', async () => {
    const k = await kernel();
    k.openTab('local', 'w1', 't1');
    expect(k.workspaceProps().placement).toBe('sidebar.section');
    expect(k.inspectorProps()).toMatchObject({ placement: 'inspector.tab', workspace: 'w1', address: { thread: 't1' } });
    const key = k.openView('acme.files', 'files');
    expect(k.viewProps(k.allTabs.filter(isViewTab).find((t) => t.key === key)!).placement).toBe('view');
  });
});
