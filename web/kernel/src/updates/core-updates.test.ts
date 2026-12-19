import type { CoreUpdateCheckResult, HelloResult } from '@kumikit/protocol';
import { describe, expect, it, vi } from 'vitest';

import type { CoreConnection } from '../connections/connection.svelte';
import { RpcError } from '../rpc/client';
import { CoreUpdate, CoreUpdates } from './core-updates.svelte';

const available: CoreUpdateCheckResult = {
  currentVersion: '0.1.0',
  latestVersion: '0.2.0',
  updateAvailable: true,
  channel: 'stable',
  tag: 'v0.2.0',
  publishedAt: '2026-12-01T00:00:00Z',
  notesUrl: 'https://github.com/kumikit/kumikit/releases/tag/v0.2.0',
  canApply: true,
};

function hello(version: string, capabilities = ['threads', 'updates']): HelloResult {
  return { protocol: '0.27', core: { version, name: 'devbox', os: 'linux' }, plugins: [], capabilities };
}

function makeConn(call: (method: string, params: unknown) => Promise<unknown>) {
  return {
    ready: true,
    hello: hello('0.1.0'),
    updateProgress: undefined,
    call: vi.fn(call),
  } as unknown as CoreConnection & { hello: HelloResult; ready: boolean; call: ReturnType<typeof vi.fn> };
}

describe('CoreUpdate', () => {
  it('needs the updates capability', async () => {
    const conn = makeConn(async () => available);
    conn.hello = hello('0.1.0', ['threads']);
    const u = new CoreUpdate(conn);
    expect(u.supported).toBe(false);
    expect(await u.checkNow()).toBeUndefined();
    expect(conn.call).not.toHaveBeenCalled();
  });

  it('checks, applies the version it saw, and is updated once the core is back on it', async () => {
    const conn = makeConn(async (method) => (method === 'core.update.check' ? available : { version: '0.2.0' }));
    const u = new CoreUpdate(conn);
    await u.checkNow();
    expect(u.state).toBe('available');
    expect(await u.apply()).toBe(true);
    expect(conn.call).toHaveBeenLastCalledWith('core.update.apply', { version: '0.2.0', channel: 'stable' });
    expect(u.state).toBe('restarting');
    // The core restarted and the connection reconnected to the new version.
    conn.hello = hello('0.2.0');
    expect(u.state).toBe('updated');
  });

  it('does not apply what this connection cannot install', async () => {
    const conn = makeConn(async () => ({ ...available, canApply: false, reason: 'update the app' }));
    const u = new CoreUpdate(conn);
    await u.checkNow();
    expect(await u.apply()).toBe(false);
    expect(conn.call).toHaveBeenCalledTimes(1);
  });

  it('stays available when agents are busy, and shows why', async () => {
    const conn = makeConn(async (method) => {
      if (method === 'core.update.check') return available;
      throw new RpcError('conflict', 'cannot update while 1 active turn(s) and 0 queued message(s) are pending');
    });
    const u = new CoreUpdate(conn);
    await u.checkNow();
    expect(await u.apply()).toBe(false);
    expect(u.state).toBe('available');
    expect(u.error).toContain('1 active turn');
  });
});

describe('CoreUpdates', () => {
  it('keeps one update per connection', () => {
    const updates = new CoreUpdates();
    const a = makeConn(async () => available);
    const b = makeConn(async () => available);
    expect(updates.for(a)).toBe(updates.for(a));
    expect(updates.for(a)).not.toBe(updates.for(b));
  });
});
