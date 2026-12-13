/**
 * Panel buttons (07-ui-plugins; ADR 0039): a sandboxed plugin's declarative
 * `composer.button` or `statusbar.button` opens a new frame of its panel document in a
 * popover or a dialog, with its own bridge, or one of its views as a tab. A second click
 * closes what the first opened.
 */
import type { Mountable, OverlayHandle, OverlayProps, PanelButton } from '@kumikit/ui-sdk';

import type { Kernel } from '../app.svelte';
import { mountPanel, type PanelOverlayProps } from '../plugins/panel';
import { openOverlay } from './overlay';

/** Where a button was clicked: a composer's thread, or the status bar (the active tab). */
export interface ButtonScope {
  connection: string;
  workspace?: string;
  thread?: string;
  insert?(text: string): void;
}

const open = new Map<string, OverlayHandle>();

/** Whether the button `<plugin>/<id>` has its popover or dialog open. */
export function buttonOpen(key: string): boolean {
  return open.has(key);
}

/** Opens what a panel button opens, or closes it if it is open. Returns the handle of a
 * popover or dialog it opened. */
export function pressPanelButton(
  k: Kernel,
  plugin: string,
  button: PanelButton,
  anchor: HTMLElement,
  scope?: ButtonScope,
): OverlayHandle | undefined {
  const key = `${plugin}/${button.id}`;
  const was = open.get(key);
  if (was) {
    was.close();
    return undefined;
  }
  const opens = button.opens;
  if (opens.in === 'tab') {
    const options: { reuse: boolean; connection?: string; workspace?: string; thread?: string } = { reuse: true };
    if (scope) options.connection = scope.connection;
    if (scope?.workspace !== undefined) options.workspace = scope.workspace;
    if (scope?.thread !== undefined) options.thread = scope.thread;
    void k.attempt(`Cannot open ${button.title}`, async () => k.openPluginView(plugin, opens.view, undefined, options));
    return undefined;
  }
  const panel = k.clientPlugins.panelOf(plugin);
  if (!panel) return undefined;
  const content: Mountable<OverlayProps> = {
    mount(el, { close }) {
      const props: PanelOverlayProps = { close };
      if (scope) {
        props.scope = {
          connection: scope.connection,
          ...(scope.workspace !== undefined ? { workspace: scope.workspace } : {}),
          ...(scope.thread !== undefined ? { thread: scope.thread } : {}),
        };
      }
      if (scope?.insert) props.insert = scope.insert;
      return mountPanel(k, panel, opens.in, { id: button.id, title: button.title }, el, props);
    },
  };
  const handle = openOverlay(
    k.slots,
    opens.in === 'popover'
      ? { kind: 'popover', plugin, content, anchor, label: button.title }
      : { kind: 'dialog', plugin, content, anchor, label: button.title, ...(opens.size ? { size: opens.size } : {}) },
    anchor.ownerDocument,
  );
  open.set(key, handle);
  void handle.closed.then(() => {
    if (open.get(key) === handle) open.delete(key);
  });
  return handle;
}
