// @vitest-environment jsdom
/** Draft composer BranchPicker tests: branch slug suggestion and missing worktree state (#65 part A). */
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, describe, expect, it } from 'vitest';

import type { CoreConnection } from '../src/connections/connection.svelte';
import BranchPicker from '../src/ui/BranchPicker.svelte';
import { suggestBranchName } from '../src/ui/branch-slug';

function fakeConn(handlers: Record<string, (params: unknown) => unknown>) {
  return {
    ready: true,
    call: async (method: string, params: unknown) => {
      const h = handlers[method];
      if (!h) throw new Error(`unexpected call: ${method}`);
      return h(params);
    },
  } as unknown as CoreConnection;
}

async function flush() {
  flushSync();
  for (let i = 0; i < 6; i++) await Promise.resolve();
  flushSync();
}

afterEach(() => {
  document.body.replaceChildren();
});

describe('draft BranchPicker', () => {
  it('prefills an editable branch name suggestion from the draft text', async () => {
    expect(suggestBranchName('#128 Search index rebuilds')).toBe('128-search-index-rebuilds');
    const conn = fakeConn({
      'workspace.git.status': () => ({
        isRepo: true,
        branch: 'main',
        detached: false,
        isWorktree: false,
        repoRoot: '/proj',
        defaultBranch: 'main',
        branches: [{ name: 'main', current: true, worktreePath: '/proj' }],
      }),
      'core.config.get': () => ({ homeDir: '/home/u/.kumikit', defaultHomeDir: '/home/u/.kumikit' }),
    });
    const target = document.createElement('div');
    document.body.append(target);
    const c = mount(BranchPicker, {
      target,
      props: {
        connection: conn,
        workspaceId: 'w1',
        workspaceRoot: '/proj',
        workspaceName: 'proj',
        suggestedBranch: '#128 Search index rebuilds',
        onNotify: () => {},
        onSelectWorktree: () => {},
      },
    });
    await flush();

    target.querySelector<HTMLButtonElement>('.branch-trigger')!.click();
    flushSync();
    [...target.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')]
      .find((b) => b.textContent?.includes('New thread in a worktree'))!
      .click();
    await flush();

    const input = target.querySelector<HTMLInputElement>('.wt-form input[type="text"]')!;
    expect(input.value).toBe('128-search-index-rebuilds');
    unmount(c);
  });

  it('shows Worktree missing when a draft points at a missing worktree', async () => {
    const conn = fakeConn({
      'workspace.git.status': (p) => {
        if ((p as { path?: string }).path) throw new Error('missing');
        return {
          isRepo: true,
          branch: 'main',
          detached: false,
          isWorktree: false,
          repoRoot: '/proj',
          defaultBranch: 'main',
          branches: [{ name: 'main', current: true, worktreePath: '/proj' }],
        };
      },
      'workspace.git.worktreeStatus': () => ({
        exists: false,
        branch: 'feat/gone',
        dirtyFiles: 0,
        ahead: 0,
        behind: 0,
      }),
    });
    const target = document.createElement('div');
    document.body.append(target);
    const c = mount(BranchPicker, {
      target,
      props: {
        connection: conn,
        workspaceId: 'w1',
        workspaceRoot: '/proj',
        workspaceName: 'proj',
        worktreePath: '/home/u/.kumikit/worktrees/proj/feat-gone',
        onNotify: () => {},
        onSelectWorktree: () => {},
      },
    });
    await flush();

    expect(target.querySelector<HTMLButtonElement>('.branch-trigger')!.textContent).toContain('Worktree missing');
    unmount(c);
  });
});
