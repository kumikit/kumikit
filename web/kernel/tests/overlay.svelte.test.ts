// @vitest-environment jsdom
/** Popovers and dialogs hosted by the UI kernel (07-ui-plugins; ADR 0039). */
import type { Mountable, OverlayProps } from '@kumikit/ui-sdk';
import { afterEach, describe, expect, it } from 'vitest';

import { SlotRegistry } from '../src/slots/registry.svelte';
import { closeOverlaysOf, openOverlay, openOverlayCount } from '../src/ui/overlay';

const tick = () => new Promise<void>((r) => queueMicrotask(r));

function content(): Mountable<OverlayProps> & { closes: (() => void)[]; unmounts: number } {
  const c = {
    closes: [] as (() => void)[],
    unmounts: 0,
    mount(el: HTMLElement, props: OverlayProps) {
      c.closes.push(props.close);
      const input = document.createElement('input');
      input.setAttribute('aria-label', 'When');
      const done = document.createElement('button');
      done.textContent = 'Done';
      done.addEventListener('click', () => props.close());
      el.append(input, done);
      return () => {
        c.unmounts++;
      };
    },
  };
  return c;
}

function anchorButton(): HTMLButtonElement {
  const b = document.createElement('button');
  b.textContent = 'Schedule';
  document.body.append(b);
  b.focus();
  return b;
}

afterEach(() => {
  closeOverlaysOf('acme.p');
  closeOverlaysOf('other.p');
  document.body.replaceChildren();
});

describe('popovers', () => {
  it('moves focus in, closes on Escape, and gives focus back to the anchor', async () => {
    const slots = new SlotRegistry();
    const anchor = anchorButton();
    const c = content();
    const h = openOverlay(slots, { kind: 'popover', plugin: 'acme.p', content: c, anchor, label: 'Schedule a message' });
    const pop = document.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(pop.getAttribute('aria-label')).toBe('Schedule a message');
    expect(pop.getAttribute('aria-modal')).toBeNull();
    expect(document.activeElement?.getAttribute('aria-label')).toBe('When');

    // Escape in an IME composition does nothing.
    document.activeElement!.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, isComposing: true }));
    await tick();
    expect(openOverlayCount()).toBe(1);

    document.activeElement!.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    await h.closed;
    expect(openOverlayCount()).toBe(0);
    expect(c.unmounts).toBe(1);
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(document.activeElement).toBe(anchor);
  });

  it('closes on a click outside, but not on the anchor or inside', async () => {
    const slots = new SlotRegistry();
    const anchor = anchorButton();
    const outside = document.createElement('div');
    document.body.append(outside);
    const h = openOverlay(slots, { kind: 'popover', plugin: 'acme.p', content: content(), anchor, label: 'P' });
    anchor.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }));
    document.querySelector('input')!.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }));
    await tick();
    expect(openOverlayCount()).toBe(1);
    outside.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }));
    await h.closed;
    expect(openOverlayCount()).toBe(0);
  });

  it('opening another popover closes the first; the content can close itself', async () => {
    const slots = new SlotRegistry();
    const a = openOverlay(slots, { kind: 'popover', plugin: 'acme.p', content: content(), anchor: anchorButton(), label: 'A' });
    const c = content();
    openOverlay(slots, { kind: 'popover', plugin: 'other.p', content: c, anchor: anchorButton(), label: 'B' });
    await a.closed;
    expect(openOverlayCount()).toBe(1);
    document.querySelector<HTMLButtonElement>('.body button')!.click();
    await tick();
    expect(openOverlayCount()).toBe(0);
  });

  it('a content that throws counts as a failure of its plugin', () => {
    const slots = new SlotRegistry();
    openOverlay(slots, {
      kind: 'popover',
      plugin: 'acme.p',
      content: {
        mount() {
          throw new Error('boom');
        },
      },
      anchor: anchorButton(),
      label: 'P',
    });
    expect(slots.failures['acme.p']).toBe(1);
    expect(document.querySelector('[role="alert"]')?.textContent).toContain('boom');
  });
});

describe('dialogs', () => {
  it('is modal and titled, traps Tab, closes on the backdrop and gives focus back', async () => {
    const slots = new SlotRegistry();
    const before = anchorButton();
    const h = openOverlay(slots, { kind: 'dialog', plugin: 'acme.p', content: content(), label: 'Merge pull request', size: 'large' });
    const d = document.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(d.getAttribute('aria-modal')).toBe('true');
    expect(document.getElementById(d.getAttribute('aria-labelledby')!)?.textContent).toBe('Merge pull request');
    expect(d.classList.contains('large')).toBe(true);
    expect(document.activeElement?.getAttribute('aria-label')).toBe('When');

    // Tab from the last control wraps to the first (the header's close button).
    const done = [...d.querySelectorAll('button')].at(-1)!;
    done.focus();
    done.dispatchEvent(new KeyboardEvent('keydown', { key: 'Tab', bubbles: true, cancelable: true }));
    expect(document.activeElement?.getAttribute('aria-label')).toBe('Close');

    document.querySelector<HTMLElement>('.scrim')!.click();
    await h.closed;
    expect(document.activeElement).toBe(before);
  });

  it('refuses sizes it does not know, and closes with its plugin', async () => {
    const slots = new SlotRegistry();
    openOverlay(slots, { kind: 'dialog', plugin: 'acme.p', content: content(), label: 'D', size: 'huge' as 'small' });
    const d = document.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(d.className).toContain('medium');
    expect(d.className).not.toContain('huge');
    openOverlay(slots, { kind: 'dialog', plugin: 'other.p', content: content(), label: 'E' });
    closeOverlaysOf('acme.p');
    expect(openOverlayCount()).toBe(1);
  });
});
