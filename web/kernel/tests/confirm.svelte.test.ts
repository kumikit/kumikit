// @vitest-environment jsdom
/** Core-initiated confirmations outside a turn (`confirm.requested` -> `confirm.respond`;
 * ADR 0040): the UI kernel shows a confirmation dialog and sends the answer back. */
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { Kernel } from '../src/app.svelte';
import ConfirmDialog from '../src/ui/ConfirmDialog.svelte';
import { FakeCore, settle } from './fake-core';

beforeEach(() => {
  vi.stubGlobal('fetch', async () => new Response('{}'));
  localStorage.clear();
});

afterEach(() => {
  vi.unstubAllGlobals();
  document.body.replaceChildren();
});

describe('confirm.requested', () => {
  it('opens a confirm dialog and sends confirm.respond true when confirmed', async () => {
    const core = new FakeCore();
    const responses: unknown[] = [];
    core.handle('confirm.respond', (p) => {
      responses.push(p);
      return {};
    });
    const k = new Kernel({ platform: core.platform() });
    await k.start();
    await settle();

    core.notify('confirm.requested', {
      id: 'cfm_1',
      plugin: 'acme.files',
      summary: 'Delete old.txt?',
      detail: 'old.txt will be removed from the workspace.',
    });
    flushSync();

    expect(k.dialog?.kind).toBe('confirm');
    if (k.dialog?.kind !== 'confirm') throw new Error('expected confirm dialog');
    const target = document.createElement('div');
    document.body.append(target);
    const dlg = mount(ConfirmDialog, {
      target,
      props: {
        kernel: k,
        title: k.dialog.title,
        message: k.dialog.message,
        detail: k.dialog.detail,
        confirmLabel: k.dialog.confirmLabel,
        tone: k.dialog.tone ?? 'primary',
        onConfirm: k.dialog.onConfirm,
        onCancel: k.dialog.onCancel,
      },
    });
    flushSync();

    expect(target.textContent).toContain('Delete old.txt?');
    expect(target.textContent).toContain('old.txt will be removed from the workspace.');
    const buttons = [...target.querySelectorAll('button')];
    buttons.find((b) => b.textContent?.trim() === 'Confirm')!.click();
    await settle();
    flushSync();

    expect(responses).toEqual([{ id: 'cfm_1', confirmed: true }]);
    expect(k.dialog).toBeUndefined();
    unmount(dlg);
  });

  it('sends confirm.respond false when cancelled', async () => {
    const core = new FakeCore();
    const responses: unknown[] = [];
    core.handle('confirm.respond', (p) => {
      responses.push(p);
      return {};
    });
    const k = new Kernel({ platform: core.platform() });
    await k.start();
    await settle();

    core.notify('confirm.requested', {
      id: 'cfm_2',
      plugin: 'acme.files',
      summary: 'Merge PR #12?',
    });
    flushSync();

    expect(k.dialog?.kind).toBe('confirm');
    if (k.dialog?.kind !== 'confirm') throw new Error('expected confirm dialog');
    k.dialog.onCancel?.();
    await settle();

    expect(responses).toEqual([{ id: 'cfm_2', confirmed: false }]);
  });

  it('renders a form in confirm.requested and sends validated values on confirm', async () => {
    const core = new FakeCore();
    const responses: unknown[] = [];
    core.handle('confirm.respond', (p) => {
      responses.push(p);
      return {};
    });
    const k = new Kernel({ platform: core.platform() });
    await k.start();
    await settle();

    core.notify('confirm.requested', {
      id: 'cfm_form',
      plugin: 'acme.deploy',
      summary: 'Deploy release?',
      form: {
        type: 'object',
        description: 'Pick a target environment.',
        properties: {
          env: {
            type: 'string',
            title: 'Environment',
            oneOf: [{ const: 'staging' }, { const: 'prod' }],
          },
          dryRun: {
            type: 'boolean',
            title: 'Dry run',
            default: true,
          },
        },
        required: ['env', 'dryRun'],
      },
    });
    flushSync();

    expect(k.dialog?.kind).toBe('confirm');
    if (k.dialog?.kind !== 'confirm') throw new Error('expected confirm dialog');
    const target = document.createElement('div');
    document.body.append(target);
    const dlg = mount(ConfirmDialog, {
      target,
      props: {
        kernel: k,
        title: k.dialog.title,
        message: k.dialog.message,
        detail: k.dialog.detail,
        form: k.dialog.form,
        confirmLabel: k.dialog.confirmLabel,
        tone: k.dialog.tone ?? 'primary',
        onConfirm: k.dialog.onConfirm,
        onCancel: k.dialog.onCancel,
      },
    });
    flushSync();

    const confirmBtn = [...target.querySelectorAll('button')].find(
      (b) => b.textContent?.trim() === 'Confirm',
    )!;
    // Disabled until required choice `env` is picked.
    expect(confirmBtn.disabled).toBe(true);

    const radios = [...target.querySelectorAll<HTMLInputElement>('input[type="radio"]')];
    expect(radios.length).toBe(2);
    radios[0]!.click();
    flushSync();
    expect(confirmBtn.disabled).toBe(false);

    confirmBtn.click();
    await settle();
    flushSync();

    expect(responses).toEqual([
      { id: 'cfm_form', confirmed: true, values: { env: 'staging', dryRun: true } },
    ]);
    expect(k.dialog).toBeUndefined();
    unmount(dlg);
  });
});
