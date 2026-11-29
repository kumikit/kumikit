/**
 * Popovers and dialogs for plugins, hosted by the UI kernel (07-ui-plugins; ADR 0039).
 * One popover is open at a time; dialogs may stack. Closing one returns focus to its
 * anchor (popovers) or to what had focus before (dialogs). A plugin's overlays close when
 * it is disabled.
 */
import type { Mountable, OverlayHandle, OverlayProps } from '@kumikit/ui-sdk';
import { flushSync, mount, unmount } from 'svelte';

import type { SlotRegistry } from '../slots/registry.svelte';
import { FOCUSABLE } from './dialog';
import Overlay from './Overlay.svelte';

export interface OverlayRequest {
  kind: 'popover' | 'dialog';
  plugin: string;
  content: Mountable<OverlayProps>;
  label: string;
  anchor?: HTMLElement;
  placement?: 'above' | 'below';
  size?: 'small' | 'medium' | 'large';
}

interface Opened {
  plugin: string;
  kind: 'popover' | 'dialog';
  close(): void;
}

const opened = new Set<Opened>();

/** How many popovers and dialogs are open now. */
export function openOverlayCount(): number {
  return opened.size;
}

/** Opens a popover or dialog; see `PluginContext.ui.popover` and `dialog`. */
export function openOverlay(slots: SlotRegistry, req: OverlayRequest, doc: Document = document): OverlayHandle {
  if (req.kind === 'popover') for (const o of [...opened]) if (o.kind === 'popover') o.close();
  const before = doc.activeElement instanceof HTMLElement ? doc.activeElement : null;
  const host = doc.createElement('div');
  host.className = 'kk-overlay-host';
  doc.body.append(host);
  let resolve: () => void = () => {};
  const closed = new Promise<void>((r) => (resolve = r));
  let done = false;
  let component: ReturnType<typeof mount> | undefined;
  const entry: Opened = {
    plugin: req.plugin,
    kind: req.kind,
    close() {
      if (done) return;
      done = true;
      opened.delete(entry);
      if (component) void unmount(component);
      host.remove();
      const back = req.kind === 'popover' && req.anchor?.isConnected ? req.anchor : before;
      if (back?.isConnected) back.focus();
      resolve();
    },
  };
  opened.add(entry);
  // Closing from the overlay's own handlers waits for them to finish.
  const closeSoon = () => queueMicrotask(() => entry.close());
  const props: Record<string, unknown> = {
    kind: req.kind,
    plugin: req.plugin,
    content: req.content,
    slots,
    label: req.label,
    onclose: closeSoon,
  };
  if (req.anchor) props.anchor = req.anchor;
  if (req.placement === 'below') props.placement = 'below';
  if (req.size === 'small' || req.size === 'large') props.size = req.size;
  component = mount(Overlay, { target: host, props: props as never });
  flushSync();
  if (!done) {
    // Focus the content's first control (or what it marks `data-autofocus`), else the frame.
    const body = host.querySelector<HTMLElement>('.body');
    const first = body?.querySelector<HTMLElement>('[data-autofocus]') ?? body?.querySelector<HTMLElement>(FOCUSABLE);
    (first ?? host.querySelector<HTMLElement>('.kk-overlay'))?.focus();
  }
  return { close: () => entry.close(), closed };
}

/** Closes every popover and dialog of a plugin (it was disabled or failed). */
export function closeOverlaysOf(plugin: string): void {
  for (const o of [...opened]) if (o.plugin === plugin) o.close();
}
