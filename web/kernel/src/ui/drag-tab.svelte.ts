/** Pointer-based tab drag-and-drop controller (06-client, Layout and splits). */
import { isComposing } from '@kumikit/ui-sdk';
import type { Kernel } from '../app.svelte';
import { dropZoneFromPoint, type DropZone } from '../layout/layout';

export type DragSource =
  | { kind: 'tab'; paneId: string; key: string }
  | { kind: 'attached'; paneId: string; ownerKey: string; key: string }
  | { kind: 'inspector'; contribution: string };

export type DropTarget =
  | { kind: 'tabbar'; paneId: string; insertIndex: number }
  | { kind: 'pane'; paneId: string; zone: DropZone; subLeaf?: ('thread' | string) | undefined }
  | { kind: 'right-sidebar' };

export interface ActiveDrag {
  source: DragSource;
  title: string;
  target?: DropTarget;
  allowed: boolean;
  reason?: string;
}

export interface TabDragController {
  readonly active: ActiveDrag | undefined;
  begin(e: PointerEvent, source: DragSource, title: string): void;
  cancel(): void;
}

export function createTabDrag(kernel: Kernel): TabDragController {
  let active = $state<ActiveDrag | undefined>(undefined);
  let sheet: CSSStyleSheet | undefined;
  let dwell: ReturnType<typeof setTimeout> | undefined;
  let dwellId = '';
  let off: (() => void) | undefined;

  const clearDwell = () => {
    if (dwell !== undefined) clearTimeout(dwell);
    dwell = undefined;
    dwellId = '';
  };

  const cancel = () => {
    clearDwell();
    active = undefined;
    off?.();
    off = undefined;
  };

  const begin = (e: PointerEvent, source: DragSource, title: string) => {
    if (e.button || e.metaKey || e.ctrlKey || e.altKey || (e.target as HTMLElement | null)?.closest('button.close,button.tab-close,button.attached-close')) return;
    cancel();
    const doc = (e.currentTarget as HTMLElement | null)?.ownerDocument ?? document;
    const win = doc.defaultView;
    if (!win) return;
    const { clientX: sx, clientY: sy, pointerId } = e;
    let started = false;

    const set = (target?: DropTarget) => {
      if (!active) return;
      const res = target ? kernel.canDropTab(source, target) : { ok: false };
      active = { source, title, target, allowed: res.ok, reason: res.reason };
    };

    const hit = (x: number, y: number) => {
      const el = doc.elementFromPoint(x, y) as HTMLElement | null;
      if (el?.closest('[data-drop-right-sidebar]')) return (clearDwell(), set({ kind: 'right-sidebar' }));
      const bar = el?.closest<HTMLElement>('[data-dtb]');
      if (bar) {
        const paneId = bar.dataset.dtb ?? '';
        const over = el?.closest<HTMLElement>('[data-dtk]');
        const overKey = over?.dataset.dtk;
        const overIdx = over ? Number(over.dataset.dti) : -1;
        if (overKey && overIdx >= 0 && overKey !== (source.kind !== 'inspector' ? source.key : '')) {
          const id = `${paneId}:${overKey}`;
          if (dwellId !== id) {
            clearDwell();
            dwellId = id;
            dwell = setTimeout(() => ((dwell = undefined), kernel.selectTab(overIdx, paneId)), 320);
          }
        } else clearDwell();
        let insertIndex = 0;
        for (const item of bar.querySelectorAll<HTMLElement>('[data-dtk]')) {
          const idx = Number(item.dataset.dti ?? '0');
          const r = item.getBoundingClientRect();
          if (x < r.left + r.width / 2) {
            insertIndex = idx;
            break;
          }
          insertIndex = idx + 1;
        }
        return set({ kind: 'tabbar', paneId, insertIndex });
      }
      clearDwell();
      const paneEl = el?.closest<HTMLElement>('[data-dp]');
      if (!paneEl) return set();
      const subEl = el?.closest<HTMLElement>('[data-dsl]');
      const subLeaf = subEl?.dataset.dsl;
      set({ kind: 'pane', paneId: paneEl.dataset.dp ?? '', zone: dropZoneFromPoint((subEl ?? paneEl).getBoundingClientRect(), x, y), subLeaf });
    };

    const onMove = (ev: PointerEvent) => {
      if (ev.pointerId !== pointerId) return;
      if (!started) {
        if ((ev.clientX - sx) ** 2 + (ev.clientY - sy) ** 2 < 36) return;
        started = true;
        doc.documentElement.classList.add('kk-dragging-tab');
        active = { source, title, allowed: true };
      }
      ev.preventDefault();
      if ('adoptedStyleSheets' in doc) {
        if (!sheet) doc.adoptedStyleSheets = [...doc.adoptedStyleSheets, (sheet = new CSSStyleSheet())];
        sheet.replaceSync(`.kk-drag-ghost{transform:translate(${Math.round(ev.clientX + 12)}px,${Math.round(ev.clientY + 12)}px)}`);
      }
      hit(ev.clientX, ev.clientY);
    };
    const onUp = (ev: PointerEvent) => {
      if (started) hit(ev.clientX, ev.clientY);
      const done = active;
      cancel();
      if (done?.target && done.allowed) kernel.executeTabDrop(done.source, done.target);
    };
    const onKey = (ev: KeyboardEvent) => {
      if (!isComposing(ev) && ev.key === 'Escape' && active) {
        ev.preventDefault();
        ev.stopPropagation();
        cancel();
      }
    };
    const bind = (m: 'addEventListener' | 'removeEventListener') => {
      win[m]('pointermove', onMove as EventListener, true);
      win[m]('pointerup', onUp as EventListener, true);
      win[m]('pointercancel', onUp as EventListener, true);
      win[m]('keydown', onKey as EventListener, true);
    };
    bind('addEventListener');
    off = () => {
      bind('removeEventListener');
      doc.documentElement.classList.remove('kk-dragging-tab');
      if (sheet && 'adoptedStyleSheets' in doc) {
        doc.adoptedStyleSheets = doc.adoptedStyleSheets.filter((s) => s !== sheet);
        sheet = undefined;
      }
    };
  };

  return {
    get active() {
      return active;
    },
    begin,
    cancel,
  };
}
