// @vitest-environment jsdom
import type { QueueTrigger } from '@kumikit/protocol';
import type {
  Mountable,
  OverlayHandle,
  OverlayProps,
  PluginContext,
  PopoverOptions,
  RendererProps,
  ThreadView,
} from '@kumikit/ui-sdk';
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, describe, expect, it } from 'vitest';

import Chat from '../src/Chat.svelte';
import QueuePanel from '../src/QueuePanel.svelte';
import SchedulePopover from '../src/SchedulePopover.svelte';
import {
  firstRunForRepeat,
  fromLocalInput,
  presets,
  repeatLabel,
  repeatRule,
  supportsRepeat,
  toLocalInput,
} from '../src/schedule';

const address = { connection: 'local', workspace: 'w', thread: 't' };
const base: ThreadView = { address, status: 'idle', seq: 0, turns: [], pendingApprovals: [], queued: [], queue: [], live: true };

/** A stand-in for the UI kernel's popover: mounts the content into a box on the body and
 * records what was asked. The kernel's own focus, Escape and outside-click handling is
 * tested in web/kernel/tests/overlay.svelte.test.ts. */
interface FakePopover {
  anchor: HTMLElement;
  options: PopoverOptions;
  box: HTMLElement;
  closed: boolean;
}

afterEach(() => {
  for (const el of document.querySelectorAll('[data-popover]')) el.remove();
});

function fakeCtx(view: ThreadView) {
  const ran: [string, unknown][] = [];
  const popovers: FakePopover[] = [];
  const popover = (anchor: HTMLElement, content: Mountable<OverlayProps>, options: PopoverOptions): OverlayHandle => {
    const box = document.createElement('div');
    box.dataset.popover = options.label;
    document.body.append(box);
    let done!: () => void;
    const closed = new Promise<void>((r) => (done = r));
    const p: FakePopover = { anchor, options, box, closed: false };
    popovers.push(p);
    let unmountContent: ReturnType<typeof content.mount>;
    const close = () => {
      if (p.closed) return;
      p.closed = true;
      if (typeof unmountContent === 'function') unmountContent();
      box.remove();
      done();
    };
    unmountContent = content.mount(box, { close });
    return { close, closed };
  };
  const ctx = {
    threads: {
      watch: (_a: unknown, fn: (v: ThreadView) => void) => {
        fn(view);
        return () => {};
      },
    },
    commands: { run: async (c: string, a?: unknown) => void ran.push([c, a]) },
    ui: {
      markdown: (el: HTMLElement, t: string) => (el.textContent = t),
      renderItem: (el: HTMLElement, p: RendererProps) => {
        el.textContent = p.item.kind === 'message' ? p.item.text : p.item.kind;
      },
      popover,
    },
  } as unknown as PluginContext;
  return { ctx, ran, popovers };
}

describe('schedule helpers', () => {
  it('builds cron rules for each Repeat choice', () => {
    // 2026-11-30 09:15 local time (Monday, getDay() === 1).
    const first = new Date(2026, 10, 30, 9, 15, 0);
    expect(repeatRule('once', first, 'Europe/London')).toBeUndefined();
    expect(repeatRule('hourly', first, 'Europe/London')).toEqual({ cron: '15 * * * *', timeZone: 'Europe/London' });
    expect(repeatRule('daily', first, 'Europe/London')).toEqual({ cron: '15 9 * * *', timeZone: 'Europe/London' });
    expect(repeatRule('weekdays', first, 'Europe/London')).toEqual({ cron: '15 9 * * 1-5', timeZone: 'Europe/London' });
    expect(repeatRule('weekly', first, 'Europe/London')).toEqual({ cron: '15 9 * * 1', timeZone: 'Europe/London' });
    expect(repeatRule('daily', first, undefined)).toEqual({ cron: '15 9 * * *' });
  });

  it('names standard repeat rules and falls back to cron for custom rules', () => {
    expect(repeatLabel({ cron: '5 * * * *' })).toBe('every hour at :05');
    expect(repeatLabel({ cron: '0 9 * * *' })).toBe('every day at 09:00');
    expect(repeatLabel({ cron: '30 9 * * 1-5' })).toBe('every weekday at 09:30');
    expect(repeatLabel({ cron: '0 14 * * 5' })).toBe('every Friday at 14:00');
    expect(repeatLabel({ cron: '*/15 * * * *' })).toBe('repeats `*/15 * * * *`');
  });

  it('includes Tonight 21:00 only before 21:00 and round-trips local inputs', () => {
    const afternoon = new Date(2026, 10, 28, 14, 20, 0);
    expect(presets(afternoon).map((p) => p.label)).toEqual(['In 15 min', 'In 1 h', 'Tonight 21:00', 'Tomorrow 09:00']);

    const late = new Date(2026, 10, 28, 22, 10, 0);
    expect(presets(late).map((p) => p.label)).toEqual(['In 15 min', 'In 1 h', 'Tomorrow 09:00']);

    const formatted = toLocalInput(afternoon);
    expect(formatted).toBe('2026-11-28T14:20');
    expect(fromLocalInput(formatted)?.getTime()).toBe(afternoon.getTime());
    expect(fromLocalInput('not-a-date')).toBeUndefined();
  });

  it('checks protocol support for repeating deferred messages and snaps Weekdays off weekends', () => {
    expect(supportsRepeat(undefined)).toBe(true);
    expect(supportsRepeat('0.13')).toBe(false);
    expect(supportsRepeat('0.14')).toBe(true);
    expect(supportsRepeat('0.15')).toBe(true);
    expect(supportsRepeat('1.0')).toBe(true);

    // Saturday 2026-11-28 09:00 -> Monday 2026-11-30 09:00.
    const sat = new Date(2026, 10, 28, 9, 0, 0);
    expect(toLocalInput(firstRunForRepeat('weekdays', sat))).toBe('2026-11-30T09:00');
    expect(toLocalInput(firstRunForRepeat('daily', sat))).toBe('2026-11-28T09:00');
    // Sunday 2026-11-29 09:00 -> Monday 2026-11-30 09:00.
    const sun = new Date(2026, 10, 29, 9, 0, 0);
    expect(toLocalInput(firstRunForRepeat('weekdays', sun))).toBe('2026-11-30T09:00');
    // Monday stays Monday.
    const mon = new Date(2026, 10, 30, 9, 0, 0);
    expect(toLocalInput(firstRunForRepeat('weekdays', mon))).toBe('2026-11-30T09:00');
  });
});

describe('SchedulePopover', () => {
  const fixedNow = () => new Date(2026, 10, 28, 10, 0, 0);

  it('defaults to a continuation prompt when draft is empty and emits a repeating at trigger', () => {
    const scheduled: [string, QueueTrigger][] = [];
    let closed = 0;
    const target = document.createElement('div');
    const c = mount(SchedulePopover, {
      target,
      props: {
        draft: '',
        now: fixedNow,
        onschedule: (text, trigger) => scheduled.push([text, trigger]),
        onclose: () => (closed += 1),
      },
    });
    flushSync();

    const textarea = target.querySelector<HTMLTextAreaElement>('textarea')!;
    expect(textarea.value).toBe('Continue where you left off.');

    // Click Tomorrow 09:00 preset and choose Weekdays repeat.
    const tomorrowBtn = [...target.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Tomorrow 09:00')!;
    tomorrowBtn.click();
    const repeatSel = target.querySelector<HTMLSelectElement>('select')!;
    repeatSel.value = 'weekdays';
    repeatSel.dispatchEvent(new Event('change', { bubbles: true }));
    flushSync();

    const submitBtn = [...target.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Schedule')!;
    submitBtn.click();
    flushSync();

    expect(closed).toBe(0);
    expect(scheduled).toHaveLength(1);
    expect(scheduled[0]![0]).toBe('Continue where you left off.');
    const trigger = scheduled[0]![1];
    expect(trigger.kind).toBe('at');
    if (trigger.kind === 'at') {
      expect(trigger.repeat?.cron).toBe('0 9 * * 1-5');
    }
    unmount(c);
  });

  it('validates past time, empty message, and command triggers under More options', () => {
    const scheduled: [string, QueueTrigger][] = [];
    const target = document.createElement('div');
    const c = mount(SchedulePopover, {
      target,
      props: {
        draft: 'check CI',
        now: fixedNow,
        onschedule: (text, trigger) => scheduled.push([text, trigger]),
        onclose: () => {},
      },
    });
    flushSync();

    const submitBtn = () => [...target.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Schedule')!;
    const dtInput = target.querySelector<HTMLInputElement>('input[type="datetime-local"]')!;
    dtInput.value = '2026-11-28T09:00';
    dtInput.dispatchEvent(new Event('input', { bubbles: true }));
    submitBtn().click();
    flushSync();
    expect(target.querySelector('[role="alert"]')?.textContent).toBe('Choose a time in the future.');
    expect(scheduled).toHaveLength(0);

    // Reveal command triggers.
    const moreBtn = [...target.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'More options…')!;
    moreBtn.click();
    flushSync();
    const selects = target.querySelectorAll<HTMLSelectElement>('select');
    const kindSel = selects[selects.length - 1]!;
    kindSel.value = 'after_command';
    kindSel.dispatchEvent(new Event('change', { bubbles: true }));
    flushSync();

    submitBtn().click();
    flushSync();
    expect(target.querySelector('[role="alert"]')?.textContent).toBe('Enter the command to wait for.');

    const cmdInput = target.querySelector<HTMLInputElement>('input[type="text"]')!;
    cmdInput.value = 'cargo test --workspace';
    cmdInput.dispatchEvent(new Event('input', { bubbles: true }));
    submitBtn().click();
    flushSync();

    expect(scheduled).toEqual([
      ['check CI', { kind: 'after_command', argv: ['cargo', 'test', '--workspace'], timeoutS: 600 }],
    ]);
    unmount(c);
  });

  it('closes on Escape unless IME composition is active', () => {
    let closed = 0;
    const target = document.createElement('div');
    const c = mount(SchedulePopover, {
      target,
      props: { draft: 'hi', now: fixedNow, onschedule: () => {}, onclose: () => (closed += 1) },
    });
    flushSync();

    const dialog = target.querySelector<HTMLElement>('.schedule')!;
    dialog.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', isComposing: true, bubbles: true, cancelable: true }));
    expect(closed).toBe(0);
    dialog.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
    expect(closed).toBe(1);
    unmount(c);
  });
});

describe('Chat scheduling and QueuePanel repeat display', () => {
  it('opens the UI kernel popover from the clock button, toggles it, and schedules the draft', async () => {
    const { ctx, ran, popovers } = fakeCtx(base);
    const target = document.createElement('div');
    document.body.appendChild(target);
    const c = mount(Chat, { target, props: { ctx, address } });
    flushSync();

    const composer = target.querySelector<HTMLTextAreaElement>('textarea')!;
    composer.value = 'run nightly checks';
    composer.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();

    const clock = target.querySelector<HTMLButtonElement>('button[aria-label="Schedule"]')!;
    clock.click();
    flushSync();
    expect(popovers).toHaveLength(1);
    expect(popovers[0]!.anchor).toBe(clock);
    expect(popovers[0]!.options).toEqual({ label: 'Schedule a message' });
    expect(clock.getAttribute('aria-expanded')).toBe('true');
    // The draft is in the popover's message box.
    expect(popovers[0]!.box.querySelector('textarea')!.value).toBe('run nightly checks');

    // The clock button toggles it closed.
    clock.click();
    await Promise.resolve();
    flushSync();
    expect(popovers[0]!.closed).toBe(true);
    expect(clock.getAttribute('aria-expanded')).toBe('false');

    // Escape inside the content closes it through the kernel's close.
    clock.click();
    flushSync();
    popovers[1]!.box
      .querySelector<HTMLElement>('.schedule')!
      .dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
    expect(popovers[1]!.closed).toBe(true);
    await Promise.resolve();
    flushSync();

    // Schedule the draft: clears the composer, sends thread.defer, closes the popover.
    clock.click();
    flushSync();
    const box = popovers[2]!.box;
    const scheduleBtn = [...box.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Schedule')!;
    scheduleBtn.click();
    flushSync();

    expect(popovers[2]!.closed).toBe(true);
    expect(composer.value).toBe('');
    expect(ran).toHaveLength(1);
    expect(ran[0]![0]).toBe('thread.defer');
    expect((ran[0]![1] as { text: string; trigger: QueueTrigger }).text).toBe('run nightly checks');
    expect((ran[0]![1] as { text: string; trigger: QueueTrigger }).trigger.kind).toBe('at');

    unmount(c);
    target.remove();
  });

  it('shows the repeat rule in QueuePanel for a repeating deferred entry', () => {
    const target = document.createElement('div');
    const future = new Date(Date.now() + 60 * 60_000).toISOString();
    const c = mount(QueuePanel, {
      target,
      props: {
        queue: [
          {
            id: 'q1',
            turn: 'u1',
            input: { text: 'morning standup summary' },
            trigger: { kind: 'at', time: future, repeat: { cron: '0 9 * * 1-5', timeZone: 'UTC' } },
          },
        ],
        busy: false,
        run: async () => {},
      },
    });
    flushSync();

    const chip = target.querySelector('.trigger-chip');
    expect(chip?.textContent?.trim()).toContain('every weekday at 09:00');
    unmount(c);
  });

  it('snaps Tomorrow 09:00 on a Friday to Monday when Repeat is Weekdays', () => {
    // Friday 2026-11-27 10:00 local time.
    const friday = () => new Date(2026, 10, 27, 10, 0, 0);
    const scheduled: [string, QueueTrigger][] = [];
    const target = document.createElement('div');
    const c = mount(SchedulePopover, {
      target,
      props: {
        draft: 'standup',
        now: friday,
        onschedule: (text, trigger) => scheduled.push([text, trigger]),
        onclose: () => {},
      },
    });
    flushSync();

    // Pick Tomorrow 09:00 (Saturday 2026-11-28), then choose Weekdays -> snaps to Monday 2026-11-30.
    const tomorrowBtn = [...target.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Tomorrow 09:00')!;
    tomorrowBtn.click();
    flushSync();
    const dtInput = target.querySelector<HTMLInputElement>('input[type="datetime-local"]')!;
    expect(dtInput.value).toBe('2026-11-28T09:00');

    const repeatSel = target.querySelector<HTMLSelectElement>('select')!;
    repeatSel.value = 'weekdays';
    repeatSel.dispatchEvent(new Event('change', { bubbles: true }));
    flushSync();
    expect(dtInput.value).toBe('2026-11-30T09:00');

    const submitBtn = [...target.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Schedule')!;
    submitBtn.click();
    flushSync();

    expect(scheduled).toHaveLength(1);
    const trigger = scheduled[0]![1];
    expect(trigger.kind).toBe('at');
    if (trigger.kind === 'at') {
      expect(new Date(trigger.time).getDay()).toBe(1);
      expect(trigger.repeat?.cron).toBe('0 9 * * 1-5');
    }
    unmount(c);
  });

  it('hides Repeat when the connected core speaks protocol < 0.14', () => {
    const { ctx } = fakeCtx(base);
    const oldConn = {
      id: 'old',
      ready: true,
      protocol: '0.13',
      call: async () => ({}),
      subscribe: () => () => {},
      models: async () => [],
    } as unknown as import('@kumikit/ui-sdk').Connection;
    const target = document.createElement('div');
    const c = mount(Chat, { target, props: { ctx, address, connection: oldConn } });
    flushSync();

    target.querySelector<HTMLButtonElement>('button[aria-label="Schedule"]')!.click();
    flushSync();
    const dialog = document.querySelector<HTMLElement>('[data-popover="Schedule a message"]')!;
    expect(dialog.querySelector('select')).toBeNull();
    unmount(c);
  });

  it('schedules an attachment-only draft with its attachments and clears the composer', async () => {
    const { ctx, ran } = fakeCtx(base);
    const origRun = ctx.commands.run;
    ctx.commands.run = async (cmd: string, args?: unknown) => {
      if (cmd === 'attachment.pick') {
        return [{ name: 'notes.txt', mimeType: 'text/plain', data: 'aGVsbG8=', size: 5 }];
      }
      return origRun(cmd, args);
    };
    const target = document.createElement('div');
    document.body.appendChild(target);
    const c = mount(Chat, { target, props: { ctx, address } });
    flushSync();

    // Attach a file with empty composer text.
    target.querySelector<HTMLButtonElement>('button[aria-label="Attach file"]')!.click();
    await new Promise((r) => setTimeout(r, 0));
    flushSync();
    expect(target.querySelector('.att-card')?.textContent).toContain('notes.txt');

    // Open Schedule popover: message defaults to empty (not "Continue where you left off.") and notes attachment.
    target.querySelector<HTMLButtonElement>('button[aria-label="Schedule"]')!.click();
    flushSync();
    const dialog = document.querySelector<HTMLElement>('[data-popover="Schedule a message"]')!;
    expect(dialog.querySelector<HTMLTextAreaElement>('textarea')!.value).toBe('');
    expect(dialog.textContent).toContain('Includes 1 attachment from the composer.');

    const scheduleBtn = [...dialog.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Schedule')!;
    scheduleBtn.click();
    flushSync();

    expect(target.querySelector('.att-card')).toBeNull();
    expect(ran).toHaveLength(1);
    expect(ran[0]![0]).toBe('thread.defer');
    const args = ran[0]![1] as { text: string; attachments?: { name: string }[] };
    expect(args.text).toBe('');
    expect(args.attachments?.map((a) => a.name)).toEqual(['notes.txt']);

    unmount(c);
    target.remove();
  });
});
