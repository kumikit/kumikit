// @vitest-environment jsdom
/**
 * Sidebar spawned-thread tree (ADR 0038): threads spawned from a parent thread render
 * nested under their parent in a collapsible tree while preserving status semaphore dots,
 * live updates, filtering, and click-to-open behavior.
 */
import type { Thread } from '@kumikit/protocol';
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { Kernel } from '../src/app.svelte';
import Sidebar from '../src/ui/Sidebar.svelte';
import { FakeCore, ManualTimers, settle } from './fake-core';

const ws = { id: 'w1', name: 'proj', root: '/proj' };

function makeThread(id: string, title: string, extra: Partial<Thread> = {}): Thread {
  return {
    id,
    workspace: 'w1',
    title,
    provider: 'acme/agent',
    model: 'sonnet',
    status: 'idle',
    created: '2026-11-29T10:00:00.000Z',
    updated: '2026-11-29T10:00:00.000Z',
    ...extra,
  };
}

async function setup(threads: Thread[]) {
  const core = new FakeCore();
  core.handle('workspace.list', () => ({ workspaces: [ws] }));
  core.handle('provider.list', () => ({
    providers: [{ id: 'acme/agent', name: 'Acme Agent', icon: 'data:image/svg+xml,<svg/>' }],
  }));
  core.handle('thread.list', () => ({ threads }));
  const kernel = new Kernel({ platform: { ...core.platform(), registry: undefined }, timers: new ManualTimers() });
  await kernel.start();
  kernel.openTab('local', 'w1', threads[0]?.id);
  await settle();

  const target = document.createElement('div');
  document.body.append(target);
  const comp = mount(Sidebar, { target, props: { kernel } });
  flushSync();
  return {
    core,
    kernel,
    target,
    cleanup() {
      unmount(comp);
      target.remove();
    },
  };
}

beforeEach(() => {
  vi.stubGlobal('fetch', async () => new Response('{}'));
  localStorage.clear();
});
afterEach(() => vi.unstubAllGlobals());

describe('Sidebar spawned-thread tree', () => {
  it('renders spawned threads nested under their parent with status semaphore lights and collapse toggle', async () => {
    const parent = makeThread('t1', 'Main coordinator', { status: 'running', created: '2026-11-29T10:00:00.000Z' });
    const childA = makeThread('t2', 'Security review', {
      status: 'awaiting_approval',
      parent: 't1',
      side: true,
      created: '2026-11-29T10:01:00.000Z',
      updated: '2026-11-29T10:01:00.000Z',
    });
    const childB = makeThread('t3', 'Perf check', {
      status: 'idle',
      parent: 't1',
      side: true,
      created: '2026-11-29T10:02:00.000Z',
      updated: '2026-11-29T10:02:00.000Z',
    });
    const grand = makeThread('t4', 'Deep benchmark', {
      status: 'failed',
      parent: 't3',
      side: true,
      created: '2026-11-29T10:03:00.000Z',
      updated: '2026-11-29T10:03:00.000Z',
    });

    const { core, kernel, target, cleanup } = await setup([parent, childA, childB, grand]);

    // Parent row has a disclosure button, provider icon, status-colored title, and nested subthreads list (expanded by default).
    const parentRow = target.querySelector<HTMLElement>('li[data-thread-id="t1"]')!;
    expect(parentRow).not.toBeNull();
    expect(parentRow.querySelector(':scope > .row-line > button.thread[data-status="running"]')).not.toBeNull();
    expect(parentRow.querySelector<HTMLImageElement>(':scope > .row-line img.kk-provider-icon')?.getAttribute('src')).toBe(
      'data:image/svg+xml,<svg/>',
    );

    const subList = parentRow.querySelector<HTMLElement>(':scope > ul.subthreads')!;
    expect(subList).not.toBeNull();
    const directChildIds = [...subList.querySelectorAll(':scope > li[data-thread-id]')].map((el) =>
      el.getAttribute('data-thread-id'),
    );
    expect(directChildIds).toEqual(['t2', 't3']);

    // Provider icons and status attributes are preserved on spawned children and nested grandchildren.
    expect(target.querySelector('li[data-thread-id="t2"] > .row-line > button.thread[data-status="awaiting_approval"]')).not.toBeNull();
    expect(target.querySelector('li[data-thread-id="t3"] > .row-line > button.thread[data-status="idle"]')).not.toBeNull();
    expect(target.querySelector('li[data-thread-id="t4"] > .row-line > button.thread[data-status="failed"]')).not.toBeNull();
    expect(subList.querySelectorAll('.kk-provider-icon')).toHaveLength(3);

    // Live status update changes a spawned child's status attribute immediately.
    core.notify('events.event', {
      topic: 'workspace:w1',
      seq: 1,
      time: '2026-11-29T10:04:00.000Z',
      kind: 'thread.updated',
      data: { thread: { ...childA, status: 'running', updated: '2026-11-29T10:04:00.000Z' } },
    });
    flushSync();
    expect(target.querySelector('li[data-thread-id="t2"] > .row-line > button.thread[data-status="running"]')).not.toBeNull();

    // Clicking a spawned child opens it in the active pane.
    target.querySelector<HTMLButtonElement>('li[data-thread-id="t2"] > .row-line > button.thread')!.click();
    flushSync();
    expect(kernel.activeThread?.thread).toBe('t2');

    // Collapsing the parent hides its nested list and shows a count badge; expanding brings it back.
    const toggle = parentRow.querySelector<HTMLButtonElement>(':scope > .row-line > button.thread-disclosure')!;
    expect(toggle.getAttribute('aria-expanded')).toBe('true');
    toggle.click();
    flushSync();
    expect(toggle.getAttribute('aria-expanded')).toBe('false');
    expect(parentRow.querySelector(':scope > ul.subthreads')).toBeNull();
    expect(parentRow.querySelector(':scope > .row-line .count')?.textContent?.trim()).toBe('2');

    // Search filter matching a collapsed child expands the branch and reveals it.
    target.querySelector<HTMLButtonElement>('button[aria-label="Filter workspaces and threads"]')!.click();
    flushSync();
    const search = target.querySelector<HTMLInputElement>('input[aria-label="Filter workspaces or threads"]')!;
    search.value = 'Deep benchmark';
    search.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    expect(target.querySelector('li[data-thread-id="t4"]')).not.toBeNull();

    cleanup();
  });

  it('preserves parent/sub-thread grouping inside the Archived section and cascades archive', async () => {
    const parent = makeThread('p1', 'Archived parent', { status: 'idle', created: '2026-11-29T10:00:00.000Z' });
    const child = makeThread('c1', 'Archived child', {
      status: 'idle',
      parent: 'p1',
      side: true,
      created: '2026-11-29T10:01:00.000Z',
      updated: '2026-11-29T10:01:00.000Z',
    });
    const grand = makeThread('g1', 'Archived grand', {
      status: 'idle',
      parent: 'c1',
      side: true,
      created: '2026-11-29T10:02:00.000Z',
      updated: '2026-11-29T10:02:00.000Z',
    });

    const { core, kernel, target, cleanup } = await setup([parent, child, grand]);
    core.handle('thread.archive', () => ({}));

    await kernel.archiveThread('local', 'w1', 'p1');
    flushSync();

    // Open the Archived section and verify parent -> child -> grandchild grouping is kept.
    target.querySelector<HTMLButtonElement>('button.archived-toggle')!.click();
    flushSync();

    const archList = target.querySelector<HTMLElement>('ul.archived-list')!;
    expect(archList).not.toBeNull();
    const rootRows = [...archList.querySelectorAll(':scope > li[data-thread-id]')].map((el) =>
      el.getAttribute('data-thread-id'),
    );
    expect(rootRows).toEqual(['p1']);

    const pRow = archList.querySelector<HTMLElement>('li[data-thread-id="p1"]')!;
    const sub = pRow.querySelector<HTMLElement>(':scope > ul.subthreads')!;
    expect(sub.querySelector(':scope > li[data-thread-id="c1"]')).not.toBeNull();
    expect(sub.querySelector('li[data-thread-id="c1"] > ul.subthreads > li[data-thread-id="g1"]')).not.toBeNull();

    // Collapsing the archived parent hides its nested sub-threads and shows count badge.
    pRow.querySelector<HTMLButtonElement>(':scope > .row-line > button.thread-disclosure')!.click();
    flushSync();
    expect(pRow.querySelector(':scope > ul.subthreads')).toBeNull();
    expect(pRow.querySelector(':scope > .row-line .count')?.textContent?.trim()).toBe('1');

    cleanup();
  });
});
