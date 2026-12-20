// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';

import { Kernel } from '../src/app.svelte';
import { FakeCore, ManualTimers } from './fake-core';

describe('notifications', () => {
  it('auto-dismisses each notification after 5 seconds and clears timers on manual dismiss or eviction', () => {
    const timers = new ManualTimers();
    const kernel = new Kernel({ platform: new FakeCore().platform(), timers });

    kernel.notify('Thread renamed', 'success');
    expect(kernel.toasts.map((t) => t.message)).toEqual(['Thread renamed']);
    expect(timers.pending).toHaveLength(1);
    expect(timers.pending[0]!.ms).toBe(5000);

    // Firing the 5s timer removes the toast.
    expect(timers.fire()).toBe(5000);
    expect(kernel.toasts).toEqual([]);
    expect(timers.pending).toHaveLength(0);

    // Manual dismiss cancels the pending timer cleanly.
    kernel.notify('Manual close', 'info');
    expect(timers.pending).toHaveLength(1);
    kernel.dismiss(kernel.toasts[0]!.id);
    expect(kernel.toasts).toEqual([]);
    expect(timers.pending).toHaveLength(0);

    // Keeping at most 5 toasts cancels the evicted oldest toast's timer.
    for (let i = 1; i <= 6; i++) kernel.notify(`Toast ${i}`, 'info');
    expect(kernel.toasts.map((t) => t.message)).toEqual(['Toast 2', 'Toast 3', 'Toast 4', 'Toast 5', 'Toast 6']);
    expect(timers.pending).toHaveLength(5);

    // Firing the remaining timers dismisses all 5 toasts in order.
    while (timers.pending.length > 0) timers.fire();
    expect(kernel.toasts).toEqual([]);
  });
});
