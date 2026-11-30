/** Plugins' web pages in native child webviews (`ctx.ui.webview`, ADR 0042).
 *
 * A child webview is drawn by the system above the app page, so the UI kernel keeps it
 * over its element: it follows the element's position and size, hides when the element
 * is hidden (a background tab, a collapsed sidebar) and hides while a popover, dialog,
 * menu or the palette covers it. While it is hidden for a cover the element shows a
 * placeholder with the page's title instead. */
import type { Dispose, WebviewEvent, WebviewHandle, WebviewOptions } from '@kumikit/ui-sdk';

import type { PlatformWebviews, WebviewBounds } from '../platform/index';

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
}

export class PluginWebviews {
  #platform: PlatformWebviews;
  #report: (plugin: string, message: string) => void;
  #all = new Set<Instance>();
  #mutations: MutationObserver | undefined;
  #scheduled = false;
  #onResize = () => this.schedule();

  constructor(platform: PlatformWebviews, report: (plugin: string, message: string) => void) {
    this.#platform = platform;
    this.#report = report;
  }

  /** The number of open pages. */
  get size(): number {
    return this.#all.size;
  }

  open(plugin: string, el: HTMLElement, options: WebviewOptions): WebviewHandle | undefined {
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
    const on = (e: WebviewEvent) => {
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
    const run = (fn: (label: string) => Promise<void>): Promise<void> => {
      if (inst.closed) return Promise.resolve();
      if (inst.label !== undefined) return fn(inst.label);
      return new Promise((resolve, reject) => inst.queued.push((l) => fn(l).then(resolve, reject)));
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
        return run((l) => this.#platform.navigate(l, u));
      },
      back: () => run((l) => this.#platform.action(l, 'back')),
      forward: () => run((l) => this.#platform.action(l, 'forward')),
      reload: () => run((l) => this.#platform.action(l, 'reload')),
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
    };
    return handle;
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
