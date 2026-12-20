/** The `PluginContext` a UI plugin gets (07-ui-plugins, UI SDK). Everything it registers
 * is recorded in `dispose`, so disabling the plugin removes it. */
import type { ComposerProps, PluginContext, RendererProps, TranscriptItem, Unmount } from '@kumikit/ui-sdk';

import type { Kernel } from '../app.svelte';
import { renderMarkdown } from '../declarative/markdown';
import { variantKey } from '../theme/engine.svelte';
import { mountForm } from '../ui/form-host';
import { openModelPicker } from '../ui/open-model-picker';
import { openOverlay } from '../ui/overlay';
import PluginButton from '../ui/PluginButton.svelte';
import { mount, unmount } from 'svelte';

function fallbackText(item: TranscriptItem): string {
  return item.kind === 'message' || item.kind === 'reasoning' ? item.text : `${item.kind}\n${JSON.stringify(item, null, 2)}`;
}

/** Shown for an item no plugin renders. */
function fallback(el: HTMLElement, item: TranscriptItem): { unmount: Unmount; update: (props: RendererProps) => void } {
  const pre = document.createElement('pre');
  pre.className = 'kk-fallback';
  pre.textContent = fallbackText(item);
  el.append(pre);
  return {
    unmount: () => pre.remove(),
    update: (props) => {
      pre.textContent = fallbackText(props.item);
    },
  };
}

interface MountedItem {
  kind: string;
  plugin?: string;
  update?: (props: RendererProps) => void;
}

const mountedItems = new WeakMap<HTMLElement, MountedItem>();

function itemKind(item: TranscriptItem): string {
  return item.kind === 'plugin.event' ? `plugin.event:${item.plugin}/${item.event}` : item.kind;
}

export function createContext(k: Kernel, id: string, dispose: (() => void)[]): PluginContext {
  const keep = (d: () => void) => {
    dispose.push(d);
    return d;
  };
  const storage = () => k.settings.value.pluginStorage[id] ?? {};
  const setStorage = (next: Record<string, string>) =>
    k.settings.update({ pluginStorage: { ...k.settings.value.pluginStorage, [id]: next } });
  return {
    id,
    slots: {
      register: (slot, contribution) => {
        // Panel buttons open a frame of a panel document, which inline plugins do not have.
        if (slot === 'composer.button' || slot === 'statusbar.button') {
          throw new Error(`${slot} is declared in a sandboxed panel plugin's manifest`);
        }
        return keep(k.slots.register(id, slot, contribution));
      },
    },
    commands: {
      register: (spec, handler) => keep(k.commands.register(spec, handler, id)),
      run: (cmd, args) => k.commands.run(cmd, args),
    },
    // The active tab's core (07-ui-plugins, UI SDK).
    get connection() {
      return k.connection.ready || k.connection.hello ? k.pluginConnection() : undefined;
    },
    threads: {
      watch: (address, fn) => keep(k.threads.watch(address, fn)),
    },
    theme: {
      get tokens() {
        return k.theme.tokens;
      },
      get appearance() {
        return k.theme.appearance;
      },
      get variants() {
        return k.theme.variants.map((v) => ({
          key: variantKey(v),
          name: v.name,
          appearance: v.appearance,
          source: v.source,
          preview: k.theme.previewTokens(v),
        }));
      },
      get choice() {
        const s = k.settings.value;
        return { variant: s.themeVariant ?? null, appearance: s.appearance, reduceMotion: s.reduceMotion };
      },
      select(choice) {
        const s = k.settings.value;
        const variant = choice.variant === undefined ? s.themeVariant : (choice.variant ?? undefined);
        const next: Partial<typeof s> = { appearance: choice.appearance ?? s.appearance, reduceMotion: choice.reduceMotion ?? s.reduceMotion };
        k.settings.update(variant === undefined ? { ...next, themeVariant: undefined } : { ...next, themeVariant: variant });
        k.applyTheme();
      },
      importFromFile: () => k.importThemeFromFile(),
      remove: (key) => k.removeCustomTheme(key),
      onChange: (fn) => keep(k.theme.onChange(fn)),
    },
    storage: {
      get: (key) => storage()[key],
      set: (key, value) => setStorage({ ...storage(), [key]: String(value) }),
      delete: (key) => {
        const { [key]: _gone, ...rest } = storage();
        setStorage(rest);
      },
    },
    notify: (message, tone) => k.notify(message, tone),
    composer: {
      insert: async (text, options) => k.insertIntoComposer(text, options?.address),
      register: (address, handler) => keep(k.registerComposer(address, handler)),
    },
    tools: {
      // Agent tools this plugin declared (ADR 0051); a disabled plugin stops serving them.
      handle: (name, handler) => keep(k.clientTools.handle(id, name, handler)),
    },
    ui: {
      markdown: (el, text) => renderMarkdown(el, text),
      renderForm: (el, options) => mountForm(el, options),
      renderItem(el: HTMLElement, props: RendererProps): Unmount {
        const kind = itemKind(props.item);
        // Renderers whose plugin's requires.core this thread's core does not meet are skipped.
        const entry = k.rendererFor(kind, props.address.connection);
        if (!entry) {
          const fb = fallback(el, props.item);
          mountedItems.set(el, { kind, update: fb.update });
          return () => {
            mountedItems.delete(el);
            if (typeof fb.unmount === 'function') fb.unmount();
          };
        }
        try {
          const disposeItem = entry.contribution.mount(el, props);
          const updater = entry.contribution.update;
          mountedItems.set(
            el,
            updater
              ? { kind, plugin: entry.plugin, update: (next) => updater(el, next) }
              : { kind, plugin: entry.plugin },
          );
          return () => {
            mountedItems.delete(el);
            if (typeof disposeItem === 'function') disposeItem();
          };
        } catch (e) {
          k.slots.fail(entry.plugin, e);
          el.replaceChildren();
          const fb = fallback(el, props.item);
          mountedItems.set(el, { kind, update: fb.update });
          return () => {
            mountedItems.delete(el);
            if (typeof fb.unmount === 'function') fb.unmount();
          };
        }
      },
      updateItem(el: HTMLElement, props: RendererProps): boolean {
        const mounted = mountedItems.get(el);
        const kind = itemKind(props.item);
        if (!mounted || mounted.kind !== kind || !mounted.update) return false;
        try {
          mounted.update(props);
          return true;
        } catch (e) {
          if (mounted.plugin) k.slots.fail(mounted.plugin, e);
          mountedItems.delete(el);
          return false;
        }
      },
      pickModel: (anchor, request) => openModelPicker(k, anchor, request),
      openView: (view, args, options) => {
        const o: { pane?: 'active' | 'split'; reuse?: boolean; preview?: boolean } = {};
        if (options?.pane) o.pane = options.pane;
        if (options?.reuse) o.reuse = true;
        if (options?.preview) o.preview = true;
        return k.openPluginView(id, view, args, o);
      },
      openExternal: (url) => k.openExternal(id, url),
      webview: (el, options) => {
        const handle = k.openWebview(id, el, options);
        // A disabled plugin's pages close with it.
        if (handle) keep(() => handle.close());
        return handle;
      },
      openPort: async (port, options) => {
        const proxy = await k.openPort(id, port, options?.connection);
        if (proxy) keep(() => void proxy.close());
        return proxy;
      },
      listPorts: (options) => k.listPorts(id, options?.connection),
      popover: (anchor, content, options) =>
        openOverlay(k.slots, {
          kind: 'popover',
          plugin: id,
          content,
          anchor,
          label: String(options?.label ?? ''),
          ...(options?.placement === 'below' ? { placement: 'below' as const } : {}),
        }, anchor.ownerDocument),
      dialog: (content, options) =>
        openOverlay(k.slots, {
          kind: 'dialog',
          plugin: id,
          content,
          label: String(options?.title ?? ''),
          ...(options?.size ? { size: options.size } : {}),
        }),
      renderAccessories(el: HTMLElement, props: ComposerProps): Unmount {
        const cleanups: (() => void)[] = [];
        for (const entry of k.slotsIn('composer.accessory')) {
          const wrap = el.ownerDocument.createElement('span');
          wrap.className = 'kk-composer-accessory';
          el.append(wrap);
          try {
            const disposeAcc = entry.contribution.mount(wrap, props);
            cleanups.push(() => {
              if (typeof disposeAcc === 'function') disposeAcc();
              wrap.remove();
            });
          } catch (e) {
            k.slots.fail(entry.plugin, e);
            wrap.remove();
          }
        }
        // Sandboxed plugins' declarative composer buttons, for this composer's thread.
        for (const entry of k.slotsIn('composer.button', props.address.connection)) {
          const wrap = el.ownerDocument.createElement('span');
          wrap.className = 'kk-composer-accessory';
          el.append(wrap);
          const c = mount(PluginButton, {
            target: wrap,
            props: {
              kernel: k,
              plugin: entry.plugin,
              button: entry.contribution,
              variant: 'composer',
              scope: {
                connection: props.address.connection,
                workspace: props.address.workspace,
                thread: props.address.thread,
                insert: (t: string) => props.insert(t),
              },
            },
          });
          cleanups.push(() => {
            void unmount(c);
            wrap.remove();
          });
        }
        return () => {
          for (const fn of cleanups) fn();
        };
      },
    },
  };
}
