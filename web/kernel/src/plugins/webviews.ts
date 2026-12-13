/** Plugins' web pages in native child webviews (`ctx.ui.webview`, ADR 0042).
 *
 * A child webview is drawn by the system above the app page, so the UI kernel keeps it
 * over its element: it follows the element's position and size, hides when the element
 * is hidden (a background tab, a collapsed sidebar) and hides while a popover, dialog,
 * menu or the palette covers it. While it is hidden for a cover the element shows a
 * placeholder with the page's title instead. */
import type { Dispose, PageSnapshot, PickedElement, WebviewEvent, WebviewHandle, WebviewOptions } from '@kumikit/ui-sdk';

import type { PlatformWebviews, WebviewBounds, WebviewPageEvent, WebviewSnapshot } from '../platform/index';

/** The longest edge of a snapshot an agent or plugin gets, in pixels (ADR 0051). */
export const SNAPSHOT_EDGE = 2048;
/** The largest snapshot, in bytes of PNG. */
export const SNAPSHOT_BYTES = 5 * 1024 * 1024;

/** The size a snapshot is scaled to: its own when it fits, else the long edge at
 * `edge`; and `shrink` more when the PNG at that size would still be too large. */
export function snapshotSize(
  width: number,
  height: number,
  edge: number = SNAPSHOT_EDGE,
  shrink = 1,
): { width: number; height: number } {
  const scale = Math.min(1, edge / Math.max(width, height, 1)) * shrink;
  return { width: Math.max(1, Math.round(width * scale)), height: Math.max(1, Math.round(height * scale)) };
}

/** Bytes of a base64 string, decoded. */
const base64Bytes = (b64: string): number => Math.floor((b64.length * 3) / 4) - (b64.endsWith('==') ? 2 : b64.endsWith('=') ? 1 : 0);

/** Scales a PNG on a canvas; injected so tests need no canvas. */
export type ScalePng = (png: WebviewSnapshot, width: number, height: number) => Promise<WebviewSnapshot>;

/** The browser's canvas: decode, draw smaller, encode. */
export const canvasScale: ScalePng = async (png, width, height) => {
  const bytes = Uint8Array.from(atob(png.data), (c) => c.charCodeAt(0));
  const bitmap = await createImageBitmap(new Blob([bytes], { type: 'image/png' }));
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const g = canvas.getContext('2d');
  if (!g) throw new Error('cannot draw the snapshot');
  g.imageSmoothingQuality = 'high';
  g.drawImage(bitmap, 0, 0, width, height);
  bitmap.close();
  const blob = await new Promise<Blob | null>((r) => canvas.toBlob(r, 'image/png'));
  if (!blob) throw new Error('cannot encode the snapshot');
  const out = new Uint8Array(await blob.arrayBuffer());
  let s = '';
  for (let i = 0; i < out.length; i += 0x8000) s += String.fromCharCode(...out.subarray(i, i + 0x8000));
  return { data: btoa(s), width, height };
};

/** Fits a snapshot within {@link SNAPSHOT_EDGE} and {@link SNAPSHOT_BYTES}. */
export async function fitSnapshot(shot: WebviewSnapshot, scale: ScalePng = canvasScale): Promise<PageSnapshot> {
  let out = shot;
  let shrink = 1;
  for (let i = 0; i < 6; i++) {
    const want = snapshotSize(shot.width, shot.height, SNAPSHOT_EDGE, shrink);
    if (want.width !== out.width || want.height !== out.height) out = await scale(shot, want.width, want.height);
    if (base64Bytes(out.data) <= SNAPSHOT_BYTES) return { data: out.data, mimeType: 'image/png', width: out.width, height: out.height };
    shrink *= 0.7;
  }
  throw new Error('the page snapshot is larger than 5 MiB');
}

/** Why an automation call is refused for a plugin without the grant. */
const NO_AUTOMATE = 'reading and controlling pages needs `automate = true` in the plugin\'s [ui] section';

/** What covers a webview: anything that opens above the page. Plugins can mark their own
 * floating elements with `data-kk-occludes`. */
const COVERS = '[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"], [data-kk-occludes]';

/** The app itself on Windows, where WebView2 serves its schemes as `http://<scheme>.localhost`. */
const APP_HOST = /(^|\.)(kumikit-app|kumikit-plugin|ipc|tauri|asset)\.localhost\.?$/i;

/** Only `http(s)` pages with a host that is not the app, or `about:blank`; the shell
 * checks again. */
export function webviewUrl(raw: unknown): string | undefined {
  if (typeof raw !== 'string' || raw.length > 8192) return undefined;
  if (raw === 'about:blank') return raw;
  try {
    const u = new URL(raw);
    const web = (u.protocol === 'https:' || u.protocol === 'http:') && u.hostname !== '';
    return web && !APP_HOST.test(u.hostname) ? u.href : undefined;
  } catch {
    return undefined;
  }
}

const same = (a: WebviewBounds | undefined, b: WebviewBounds): boolean =>
  !!a && a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height;

const overlaps = (a: DOMRect, b: DOMRect): boolean =>
  a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;

interface Instance {
  plugin: string;
  el: HTMLElement;
  label: string | undefined;
  /** Calls made before the shell answered with a label. */
  queued: ((label: string) => Promise<void>)[];
  bounds: WebviewBounds | undefined;
  shown: boolean;
  closed: boolean;
  url: string;
  title: string;
  loading: boolean;
  listeners: Set<(e: WebviewEvent) => void>;
  resize: ResizeObserver | undefined;
  /** The pick waiting for the user, if any. */
  pick: ((el: PickedElement | undefined) => void) | undefined;
}

export class PluginWebviews {
  #platform: PlatformWebviews;
  #report: (plugin: string, message: string) => void;
  #scale: ScalePng;
  #all = new Set<Instance>();
  #mutations: MutationObserver | undefined;
  #scheduled = false;
  #onResize = () => this.schedule();

  constructor(platform: PlatformWebviews, report: (plugin: string, message: string) => void, scale: ScalePng = canvasScale) {
    this.#platform = platform;
    this.#report = report;
    this.#scale = scale;
  }

  /** The number of open pages. */
  get size(): number {
    return this.#all.size;
  }

  /** Opens a page; `automate` is the plugin's `[ui] automate` grant (ADR 0051). */
  open(plugin: string, el: HTMLElement, options: WebviewOptions, automate = false): WebviewHandle | undefined {
    const url = webviewUrl(options?.url);
    if (!url) {
      this.#report(plugin, `only http and https pages can be shown: ${String(options?.url).slice(0, 200)}`);
      return undefined;
    }
    const inst: Instance = {
      plugin,
      el,
      label: undefined,
      queued: [],
      bounds: undefined,
      shown: false,
      closed: false,
      url,
      title: '',
      loading: true,
      listeners: new Set(),
      resize: undefined,
      pick: undefined,
    };
    this.#all.add(inst);
    this.#watch();
    if (typeof ResizeObserver === 'function') {
      inst.resize = new ResizeObserver(() => this.schedule());
      inst.resize.observe(el);
    }
    const { bounds, visible } = this.#measure(inst);
    inst.bounds = bounds;
    inst.shown = visible;
    this.#mark(inst, visible ? 'shown' : 'hidden');
    const on = (e: WebviewPageEvent) => {
      // Pick results go to the waiting `pick()`, not to the plugin's listeners.
      if (e.kind === 'picked' || e.kind === 'pick_ended') {
        const done = inst.pick;
        inst.pick = undefined;
        done?.(e.kind === 'picked' ? e.element : undefined);
        return;
      }
      if (e.kind === 'loading') Object.assign(inst, { url: e.url, loading: true });
      if (e.kind === 'loaded') Object.assign(inst, { url: e.url, loading: false });
      if (e.kind === 'title') {
        inst.title = e.title;
        inst.el.dataset.kkWebviewTitle = e.title;
      }
      for (const fn of inst.listeners) {
        try {
          fn(e);
        } catch (err) {
          this.#report(plugin, err instanceof Error ? err.message : String(err));
        }
      }
    };
    this.#platform.create(plugin, url, bounds, visible, on).then(
      async (label) => {
        if (inst.closed) {
          await this.#platform.action(label, 'close').catch(() => {});
          return;
        }
        inst.label = label;
        for (const q of inst.queued.splice(0)) await q(label).catch(() => {});
        this.schedule();
      },
      (e: unknown) => {
        this.#report(plugin, `cannot show the page: ${e instanceof Error ? e.message : String(e)}`);
        this.#drop(inst);
      },
    );
    const run = <T = void>(fn: (label: string) => Promise<T>): Promise<T> => {
      if (inst.closed) return Promise.reject(new Error('the page is closed'));
      if (inst.label !== undefined) return fn(inst.label);
      return new Promise<T>((resolve, reject) =>
        inst.queued.push((l) =>
          fn(l).then(
            (v) => resolve(v),
            (e: unknown) => reject(e instanceof Error ? e : new Error(String(e))),
          ),
        ),
      );
    };
    const handle: WebviewHandle = {
      get url() {
        return inst.url;
      },
      get title() {
        return inst.title;
      },
      get loading() {
        return inst.loading;
      },
      navigate: (next) => {
        const u = webviewUrl(next);
        if (!u) return Promise.reject(new Error(`only http and https pages can be shown: ${String(next).slice(0, 200)}`));
        return inst.closed ? Promise.resolve() : run((l) => this.#platform.navigate(l, u));
      },
      back: () => (inst.closed ? Promise.resolve() : run((l) => this.#platform.action(l, 'back'))),
      forward: () => (inst.closed ? Promise.resolve() : run((l) => this.#platform.action(l, 'forward'))),
      reload: () => (inst.closed ? Promise.resolve() : run((l) => this.#platform.action(l, 'reload'))),
      onEvent: (fn): Dispose => {
        inst.listeners.add(fn);
        return () => inst.listeners.delete(fn);
      },
      close: () => {
        if (inst.closed) return;
        const label = inst.label;
        this.#drop(inst);
        if (label !== undefined) void this.#platform.action(label, 'close').catch(() => {});
      },
      ...this.#automation(inst, automate, run),
    };
    return handle;
  }

  /** `inspect`, `click`, `type`, `pick` and `snapshot`: they reject without the grant or
   * where the shell cannot automate pages. */
  #automation(
    inst: Instance,
    automate: boolean,
    run: <T>(fn: (label: string) => Promise<T>) => Promise<T>,
  ): Required<Pick<WebviewHandle, 'inspect' | 'click' | 'type' | 'pick' | 'snapshot'>> {
    const p = this.#platform;
    const op = <K extends 'inspect' | 'click' | 'type' | 'pick' | 'pickCancel' | 'snapshot'>(name: K): NonNullable<PlatformWebviews[K]> => {
      if (!automate) throw new Error(NO_AUTOMATE);
      const fn = p[name];
      if (!fn) throw new Error('this app cannot read or control pages');
      return fn.bind(p) as NonNullable<PlatformWebviews[K]>;
    };
    const guard = <T>(f: () => Promise<T>): Promise<T> => {
      try {
        return f();
      } catch (e) {
        return Promise.reject(e instanceof Error ? e : new Error(String(e)));
      }
    };
    const selectorOk = (s: unknown): string => {
      if (typeof s !== 'string' || s.length === 0 || s.length > 1024) throw new Error('a selector is a CSS selector of at most 1024 characters');
      return s;
    };
    return {
      inspect: () => guard(() => {
        const inspect = op('inspect');
        return run((l) => inspect(l));
      }),
      click: (selector) => guard(() => {
        const click = op('click');
        const sel = selectorOk(selector);
        return run((l) => click(l, sel));
      }),
      type: (selector, text) => guard(() => {
        const type = op('type');
        const sel = selectorOk(selector);
        if (typeof text !== 'string' || text.length > 65536) throw new Error('the text must be a string of at most 64 KiB');
        return run((l) => type(l, sel, text));
      }),
      pick: () => guard(() => {
        const pick = op('pick');
        op('pickCancel');
        // A new pick replaces one that is waiting.
        inst.pick?.(undefined);
        return new Promise<PickedElement | undefined>((resolve, reject) => {
          inst.pick = resolve;
          run((l) => pick(l)).catch((e: unknown) => {
            if (inst.pick === resolve) inst.pick = undefined;
            reject(e instanceof Error ? e : new Error(String(e)));
          });
        });
      }),
      snapshot: () => guard(() => {
        const snapshot = op('snapshot');
        return run((l) => snapshot(l)).then((shot) => fitSnapshot(shot, this.#scale));
      }),
    };
  }

  /** Re-measures every page on the next frame. */
  schedule(): void {
    if (this.#scheduled || this.#all.size === 0) return;
    this.#scheduled = true;
    const run = () => {
      this.#scheduled = false;
      this.sync();
    };
    if (typeof requestAnimationFrame === 'function') requestAnimationFrame(run);
    else queueMicrotask(run);
  }

  /** Moves, shows and hides every page to match its element now. */
  sync(): void {
    for (const inst of this.#all) {
      if (inst.label === undefined) continue;
      const label = inst.label;
      const { bounds, visible, covered } = this.#measure(inst);
      if (visible && !same(inst.bounds, bounds)) {
        inst.bounds = bounds;
        void this.#platform.setBounds(label, bounds).catch(() => {});
      }
      if (visible !== inst.shown) {
        inst.shown = visible;
        void this.#platform.action(label, visible ? 'show' : 'hide').catch(() => {});
      }
      this.#mark(inst, visible ? 'shown' : covered ? 'covered' : 'hidden');
    }
  }

  #mark(inst: Instance, state: 'shown' | 'hidden' | 'covered'): void {
    if (inst.el.dataset.kkWebview !== state) inst.el.dataset.kkWebview = state;
  }

  #measure(inst: Instance): { bounds: WebviewBounds; visible: boolean; covered: boolean } {
    const el = inst.el;
    const r = el.getBoundingClientRect();
    const bounds = { x: r.left, y: r.top, width: r.width, height: r.height };
    const there = el.isConnected && r.width > 0 && r.height > 0 && (el.checkVisibility?.() ?? true);
    if (!there) return { bounds, visible: false, covered: false };
    let covered = false;
    for (const c of el.ownerDocument.querySelectorAll<HTMLElement>(COVERS)) {
      // An element around the page (the sidebar it sits in) does not cover it.
      if (c === el || c.contains(el) || el.contains(c)) continue;
      const cr = c.getBoundingClientRect();
      if (cr.width > 0 && cr.height > 0 && overlaps(cr, r)) {
        covered = true;
        break;
      }
    }
    return { bounds, visible: !covered, covered };
  }

  #watch(): void {
    if (this.#mutations || typeof MutationObserver !== 'function') return;
    // Layout changes (a split dragged, a sidebar toggled) and covers opening show up as
    // DOM changes; one observer serves every page and only runs while one is open.
    this.#mutations = new MutationObserver(() => this.schedule());
    this.#mutations.observe(document.body, {
      subtree: true,
      childList: true,
      attributes: true,
      attributeFilter: ['class', 'style', 'hidden', 'open', 'role'],
    });
    addEventListener('resize', this.#onResize);
    // A page in a scrolled container moves with it.
    addEventListener('scroll', this.#onResize, { capture: true, passive: true });
  }

  #drop(inst: Instance): void {
    inst.closed = true;
    inst.pick?.(undefined);
    inst.pick = undefined;
    inst.queued.length = 0;
    inst.listeners.clear();
    inst.resize?.disconnect();
    delete inst.el.dataset.kkWebview;
    delete inst.el.dataset.kkWebviewTitle;
    this.#all.delete(inst);
    if (this.#all.size === 0) {
      this.#mutations?.disconnect();
      this.#mutations = undefined;
      removeEventListener('resize', this.#onResize);
      removeEventListener('scroll', this.#onResize, { capture: true });
    }
  }
}
