// @vitest-environment jsdom
/** BranchPicker worktree lifecycle UI & branch name suggestion tests (#65 part A). */
import type { Connection } from '@kumikit/ui-sdk';
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, describe, expect, it } from 'vitest';

import BranchPicker from '../src/BranchPicker.svelte';
import { suggestBranchName } from '../src/branch-slug';

type CallRecord = { method: string; params: unknown };

function fakeConnection(handlers: Record<string, (params: unknown) => unknown>) {
  const calls: CallRecord[] = [];
  const connection = {
    id: 'local',
    ready: true,
    call: async (method: string, params: unknown) => {
      calls.push({ method, params });
      const h = handlers[method];
      if (!h) throw new Error(`unexpected call: ${method}`);
      return h(params);
    },
    subscribe: () => () => {},
    models: async () => [],
  } as unknown as Connection;
  return { connection, calls };
}

async function flush() {
  flushSync();
  for (let i = 0; i < 6; i++) await Promise.resolve();
  flushSync();
}

afterEach(() => {
  document.body.replaceChildren();
});

describe('branch name suggestion', () => {
  it('slugifies issue numbers, titles and drafts', () => {
    expect(suggestBranchName('#128 Search index rebuilds')).toBe('128-search-index-rebuilds');
    expect(suggestBranchName('Fix: Handle UTF-8 paths!\nsecond line ignored')).toBe('fix-handle-utf-8-paths');
    expect(suggestBranchName('   ...   ')).toBe('');
    expect(suggestBranchName(undefined)).toBe('');
  });
});

describe('BranchPicker worktree lifecycle', () => {
  const baseGit = {
    isRepo: true,
    branch: 'feat/search',
    detached: false,
    isWorktree: true,
    repoRoot: '/home/u/.kumikit/worktrees/proj/feat-search',
    defaultBranch: 'main',
    branches: [
      { name: 'feat/search', current: true, worktreePath: '/home/u/.kumikit/worktrees/proj/feat-search' },
      { name: 'main', current: false, worktreePath: '/proj' },
    ],
  };

  it('prefills an editable branch name suggestion in New thread in a worktree', async () => {
    const { connection } = fakeConnection({
      'workspace.list': () => ({ workspaces: [{ id: 'w1', name: 'proj', root: '/proj' }] }),
      'workspace.git.status': () => ({ ...baseGit, isWorktree: false, branch: 'main' }),
      'core.config.get': () => ({ homeDir: '/home/u/.kumikit', defaultHomeDir: '/home/u/.kumikit' }),
    });
    const target = document.createElement('div');
    document.body.append(target);
    const c = mount(BranchPicker, {
      target,
      props: {
        connection,
        workspaceId: 'w1',
        threadId: 't1',
        suggestedBranch: '#128 Search index rebuilds',
        onNotify: () => {},
        onSelectWorktree: () => {},
      },
    });
    await flush();

    target.querySelector<HTMLButtonElement>('.branch-trigger')!.click();
    flushSync();
    const wtBtn = [...target.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].find((b) =>
      b.textContent?.includes('New thread in a worktree'),
    )!;
    wtBtn.click();
    await flush();

    const input = target.querySelector<HTMLInputElement>('.wt-form input[type="text"]')!;
    expect(input.value).toBe('128-search-index-rebuilds');
    unmount(c);
  });

  it('merges into default branch and offers Remove worktree on success, or lists conflict files on conflict', async () => {
    let failMerge = true;
    const { connection, calls } = fakeConnection({
      'workspace.list': () => ({ workspaces: [{ id: 'w1', name: 'proj', root: '/proj' }] }),
      'workspace.git.status': () => baseGit,
      'workspace.git.worktreeStatus': () => ({
        exists: true,
        branch: 'feat/search',
        dirtyFiles: 0,
        ahead: 2,
        behind: 0,
        upstream: 'origin/feat/search',
      }),
      'workspace.git.merge': () => {
        if (failMerge) {
          const err = new Error('merge conflicted in 1 file; aborted') as Error & { conflicts?: string[] };
          err.conflicts = ['src/search.rs'];
          throw err;
        }
        return { merged: true, commit: 'abcdef1234567890' };
      },
    });

    const target = document.createElement('div');
    document.body.append(target);
    const c = mount(BranchPicker, {
      target,
      props: {
        connection,
        workspaceId: 'w1',
        threadId: 't1',
        worktreePath: '/home/u/.kumikit/worktrees/proj/feat-search',
        onNotify: () => {},
        onSelectWorktree: () => {},
      },
    });
    await flush();

    target.querySelector<HTMLButtonElement>('.branch-trigger')!.click();
    flushSync();
    const mergeItem = [...target.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].find((b) =>
      b.textContent?.includes('Merge into main'),
    )!;
    mergeItem.click();
    await flush();

    const dlg = target.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(dlg.textContent).toContain('feat/search');
    expect(dlg.textContent).toContain('2 commits ahead');
    expect(dlg.textContent).toContain('main');

    // First attempt conflicts -> shows conflicting file.
    const confirmBtn = [...dlg.querySelectorAll<HTMLButtonElement>('button')].find((b) =>
      b.textContent?.includes('Merge into main'),
    )!;
    confirmBtn.click();
    await flush();
    expect(dlg.textContent).toContain('src/search.rs');

    // Second attempt succeeds -> shows short SHA and offers Remove worktree.
    failMerge = false;
    confirmBtn.click();
    await flush();
    expect(calls.some((x) => x.method === 'workspace.git.merge')).toBe(true);
    expect(dlg.textContent).toContain('abcdef1');
    expect(dlg.textContent).toContain('Remove worktree');

    unmount(c);
  });

  it('blocks removal when dirty and unchecks deleteBranch by default when unmerged', async () => {
    let status = {
      exists: true,
      branch: 'feat/search',
      dirtyFiles: 2,
      ahead: 1,
      behind: 0,
      upstream: undefined as string | undefined,
      mergedInto: undefined as string | undefined,
    };
    const { connection, calls } = fakeConnection({
      'workspace.list': () => ({ workspaces: [{ id: 'w1', name: 'proj', root: '/proj' }] }),
      'workspace.git.status': () => baseGit,
      'workspace.git.worktreeStatus': () => status,
      'workspace.git.worktreeRemove': () => ({
        branchDeleted: false,
        branchKeptReason: 'branch `feat/search` is not fully merged',
      }),
    });

    const target = document.createElement('div');
    document.body.append(target);
    const c = mount(BranchPicker, {
      target,
      props: {
        connection,
        workspaceId: 'w1',
        threadId: 't1',
        worktreePath: '/home/u/.kumikit/worktrees/proj/feat-search',
        onNotify: () => {},
        onSelectWorktree: () => {},
      },
    });
    await flush();

    // Open Remove worktree while dirty -> Remove button disabled, checkbox unchecked.
    target.querySelector<HTMLButtonElement>('.branch-trigger')!.click();
    flushSync();
    [...target.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')]
      .find((b) => b.textContent?.includes('Remove worktree'))!
      .click();
    await flush();

    let dlg = target.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(dlg.textContent).toContain('2 uncommitted changes');
    expect(dlg.textContent).toContain('1 unmerged commit');
    expect(dlg.textContent).toContain('Unpushed commits');
    const checkbox = dlg.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
    expect(checkbox.checked).toBe(false);
    const removeBtn = [...dlg.querySelectorAll<HTMLButtonElement>('button')].find(
      (b) => b.textContent?.trim() === 'Remove worktree',
    )!;
    expect(removeBtn.disabled).toBe(true);

    // Close, become clean (still unmerged), reopen and confirm removal.
    [...dlg.querySelectorAll<HTMLButtonElement>('button')]
      .find((b) => b.textContent?.trim() === 'Cancel')!
      .click();
    flushSync();

    status = { ...status, dirtyFiles: 0 };
    target.querySelector<HTMLButtonElement>('.branch-trigger')!.click();
    flushSync();
    [...target.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')]
      .find((b) => b.textContent?.includes('Remove worktree'))!
      .click();
    await flush();

    dlg = target.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(dlg.querySelector<HTMLInputElement>('input[type="checkbox"]')!.checked).toBe(false);
    const confirmRemove = [...dlg.querySelectorAll<HTMLButtonElement>('button')].find(
      (b) => b.textContent?.trim() === 'Remove worktree',
    )!;
    expect(confirmRemove.disabled).toBe(false);
    confirmRemove.click();
    await flush();

    const rmCall = calls.find((x) => x.method === 'workspace.git.worktreeRemove');
    expect(rmCall?.params).toEqual({
      workspace: 'w1',
      path: '/home/u/.kumikit/worktrees/proj/feat-search',
      deleteBranch: false,
    });
    expect(dlg.textContent).toContain('not fully merged');

    unmount(c);
  });

  it('shows Worktree missing chip and offers Recreate worktree and Detach thread', async () => {
    const { connection, calls } = fakeConnection({
      'workspace.list': () => ({ workspaces: [{ id: 'w1', name: 'proj', root: '/proj' }] }),
      'workspace.git.status': (p) => {
        if ((p as { path?: string }).path) throw new Error('not found');
        return { ...baseGit, isWorktree: false, branch: 'main' };
      },
      'workspace.git.worktreeStatus': () => ({
        exists: false,
        branch: 'feat/gone',
        dirtyFiles: 0,
        ahead: 0,
        behind: 0,
      }),
      'workspace.git.worktreeRecreate': () => ({
        path: '/home/u/.kumikit/worktrees/proj/feat-gone',
        git: { ...baseGit, branch: 'feat/gone' },
      }),
      'thread.update': () => ({ thread: { id: 't1', workspace: 'w1' } }),
    });

    const target = document.createElement('div');
    document.body.append(target);
    const c = mount(BranchPicker, {
      target,
      props: {
        connection,
        workspaceId: 'w1',
        threadId: 't1',
        worktreePath: '/home/u/.kumikit/worktrees/proj/feat-gone',
        onNotify: () => {},
        onSelectWorktree: () => {},
      },
    });
    await flush();

    const trigger = target.querySelector<HTMLButtonElement>('.branch-trigger')!;
    expect(trigger.textContent).toContain('Worktree missing');
    trigger.click();
    flushSync();

    const recreateBtn = [...target.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].find((b) =>
      b.textContent?.includes('Recreate worktree'),
    )!;
    recreateBtn.click();
    await flush();
    expect(calls.some((x) => x.method === 'workspace.git.worktreeRecreate')).toBe(true);

    // Reopen and click Detach thread.
    trigger.click();
    flushSync();
    const detachBtn = [...target.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].find((b) =>
      b.textContent?.includes('Detach thread'),
    )!;
    detachBtn.click();
    await flush();
    expect(
      calls.find((x) => x.method === 'thread.update')?.params,
    ).toEqual({ thread: 't1', detachWorktree: true });

    unmount(c);
  });
});
