// @vitest-environment jsdom
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import type { ViewProps } from '@kumikit/ui-sdk';
import { Kernel } from '../src/app.svelte';
import App from '../src/ui/App.svelte';
import { FakeCore, platformOf, settle } from './fake-core';

beforeEach(() => {
  vi.stubGlobal('fetch', async () => new Response('{}'));
});
afterEach(() => {
  vi.unstubAllGlobals();
});

describe('view tab keyboard capture', () => {
  it('bypasses global shortcuts while focused inside a capturing view, and Ctrl+Shift+Escape releases to palette', async () => {
    const core = new FakeCore();
    core.handle('workspace.list', () => ({ workspaces: [{ id: 'w1', name: 'proj', root: '/p' }] }));
    core.handle('thread.list', () => ({ threads: [] }));
    const kernel = new Kernel({ platform: platformOf({ local: core }), document, mac: false });
    await kernel.start();
    await settle();

    let capturedHandle: ViewProps['view'] | undefined;
    let inputEl: HTMLInputElement | undefined;
    kernel.slots.register('acme.term', 'view', {
      id: 'shell',
      title: 'Terminal',
      mount(el: HTMLElement, props: ViewProps) {
        capturedHandle = props.view;
        const input = el.ownerDocument.createElement('input');
        input.setAttribute('aria-label', 'Terminal input');
        el.append(input);
        inputEl = input;
        return () => input.remove();
      },
    });

    const target = document.createElement('div');
    document.body.append(target);
    const app = mount(App, { target, props: { kernel } });
    flushSync();

    kernel.openPluginView('acme.term', 'shell');
    flushSync();
    await settle();
    expect(capturedHandle).toBeDefined();
    expect(inputEl).toBeDefined();

    const dialogKind = () => kernel.dialog?.kind;

    // Without capture, Ctrl+K opens the command palette.
    inputEl!.focus();
    inputEl!.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', ctrlKey: true, bubbles: true, cancelable: true }));
    flushSync();
    expect(dialogKind()).toBe('palette');
    kernel.dialog = undefined;
    flushSync();

    // With capture enabled, Ctrl+K does NOT open the palette while focus is inside the view.
    capturedHandle!.setCaptureKeys(true);
    flushSync();
    inputEl!.focus();
    const ctrlK = new KeyboardEvent('keydown', { key: 'k', ctrlKey: true, bubbles: true, cancelable: true });
    inputEl!.dispatchEvent(ctrlK);
    flushSync();
    expect(dialogKind()).toBeUndefined();
    expect(ctrlK.defaultPrevented).toBe(false);

    // IME composition is ignored even for the escape chord.
    const ime = new KeyboardEvent('keydown', {
      key: 'Escape',
      ctrlKey: true,
      shiftKey: true,
      isComposing: true,
      bubbles: true,
      cancelable: true,
    });
    inputEl!.dispatchEvent(ime);
    flushSync();
    expect(dialogKind()).toBeUndefined();

    // Ctrl+Shift+Escape releases capture and opens the command palette.
    const esc = new KeyboardEvent('keydown', {
      key: 'Escape',
      ctrlKey: true,
      shiftKey: true,
      bubbles: true,
      cancelable: true,
    });
    inputEl!.dispatchEvent(esc);
    flushSync();
    expect(esc.defaultPrevented).toBe(true);
    expect(dialogKind()).toBe('palette');

    unmount(app);
    target.remove();
  });
});
