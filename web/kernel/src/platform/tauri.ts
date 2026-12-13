/** The desktop shell's bridge (ADR 0013). */
import { Channel, invoke } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { open } from '@tauri-apps/plugin-dialog';
import type { PageInfo } from '@kumikit/ui-sdk';

import type {
  AppUpdateApplyResult,
  AppUpdateCheckResult,
  AppUpdateDownloadResult,
  AppUpdateInfo,
  ClientPluginEntry,
  ClientRegistryResult,
  ClientUpdate,
  Incoming,
  PickedAttachment,
  Platform,
  ProfileInfo,
  Removed,
  SshProbeResult,
  SshSyncResult,
  WebviewPageEvent,
  WebviewSnapshot,
  WindowChrome,
} from './index';
import { asConnectError, hashQuery, pickWithInput, safeModeFromUrl } from './index';

/** Invokes a shell command; its `{ code, message }` failures become ConnectErrors. */
async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    throw asConnectError(e);
  }
}

export function tauriPlatform(): Platform {
  const windows = navigator.userAgent.includes('Windows');
  return {
    kind: 'tauri',
    home: 'local',
    async connect(profile, on) {
      const channel = new Channel<Incoming>();
      channel.onmessage = on;
      const connection = await call<string>('bridge_connect', { profile, channel });
      return {
        send: (line) => invoke<void>('bridge_send', { connection, line }),
        close: () => void invoke('bridge_close', { connection }),
        // The shell holds the device token and tunnels to remote cores (ADR 0042).
        proxy: {
          listen: (id, port, ticket) =>
            call<string>('proxy_listen', ticket === undefined ? { connection, id, port } : { connection, id, port, ticket }),
          close: (id) => call<boolean>('proxy_close', { connection, id }).then(() => undefined),
        },
      };
    },
    profiles: {
      editable: true,
      list: () => call<ProfileInfo[]>('profiles_list'),
      probe: (address) => call<string>('profile_probe', { address }),
      pair: (request) => call<ProfileInfo>('profile_pair', { request }),
      addSsh: (request) => call<ProfileInfo>('profile_add_ssh', { request }),
      updateSsh: (request) => call<ProfileInfo>('profile_update_ssh', { request }),
      probeSsh: (request) => call<SshProbeResult>('ssh_probe', { request }),
      syncSsh: (request) => call<SshSyncResult>('ssh_sync', { request }),
      remove: (name) => call<Removed>('profile_remove', { name }),
    },
    pickBytes: (accept) => pickWithInput(accept),
    pickAttachments: (title, defaultPath) =>
      call<PickedAttachment[]>('pick_attachments', defaultPath ? { title, defaultPath } : { title }),
    // The system browser, through the shell, which checks the link again (ADR 0039).
    openExternal: (url) => call<void>('open_external', { url }),
    // Plugins' pages in child webviews (ADR 0042); the shell checks every URL again.
    webviews: {
      async create(plugin, url, bounds, visible, on) {
        const events = new Channel<WebviewPageEvent>();
        events.onmessage = on;
        return call<string>('webview_create', { plugin, url, bounds, visible, events });
      },
      setBounds: (label, bounds) => call<void>('webview_set_bounds', { label, bounds }),
      navigate: (label, url) => call<void>('webview_navigate', { label, url }),
      action: (label, action) => call<void>('webview_action', { label, action }),
      // Page automation (ADR 0051): the scripts are the shell's; only arguments go over.
      inspect: (label) => call<PageInfo>('webview_inspect', { label }),
      click: (label, selector) => call<void>('webview_click', { label, selector }),
      type: (label, selector, text) => call<void>('webview_type', { label, selector, text }),
      pick: (label) => call<void>('webview_pick', { label }),
      pickCancel: (label) => call<void>('webview_pick_cancel', { label }),
      snapshot: (label) => call<WebviewSnapshot>('webview_snapshot', { label }),
    },
    async pickFile(title, extensions) {
      const path = await open({ title, multiple: false, directory: false, filters: [{ name: title, extensions }] });
      return typeof path === 'string' ? path : null;
    },
    async pickFolder(title) {
      const path = await open({ title, multiple: false, directory: true });
      return typeof path === 'string' ? path : null;
    },
    pluginUrl(id, path, hash) {
      const rel = path.replace(/^\/+/, '') + hashQuery(hash);
      return windows ? `http://kumikit-plugin.localhost/${id}/${rel}` : `kumikit-plugin://${id}/${rel}`;
    },
    clientPlugins: {
      list: () => invoke<ClientPluginEntry[]>('client_plugins_list'),
      install: (path, replace) => invoke<ClientPluginEntry>('client_plugins_install', { path, replace: replace ?? false }),
      remove: (id) => invoke<void>('client_plugins_remove', { id }),
    },
    registry: {
      search: (query, refresh) => call<ClientRegistryResult[]>('client_registry_search', { query, refresh }),
      install: (plugin) => call<ClientPluginEntry>('client_plugins_install_registry', { plugin }),
      updates: (refresh) => call<ClientUpdate[]>('client_plugins_updates', { refresh }),
      update: (id, version) => call<ClientPluginEntry>('client_plugins_update', { id, version }),
      registries: () => call<string[]>('client_registries_get'),
      setRegistries: (urls) => call<void>('client_registries_set', { urls }),
      lock: () => call<string>('client_lock'),
    },
    updates: {
      info: () => call<AppUpdateInfo>('app_update_info'),
      check: (channel) => call<AppUpdateCheckResult>('app_update_check', { channel }),
      download: () => call<AppUpdateDownloadResult>('app_update_download'),
      apply: (version, ifIdle, allowDowngrade) =>
        call<AppUpdateApplyResult>('app_update_apply', { request: { version, ifIdle, allowDowngrade } }),
    },
    window: {
      chrome: () => call<WindowChrome>('window_chrome'),
      minimize: () => getCurrentWindow().minimize(),
      toggleMaximize: () => getCurrentWindow().toggleMaximize(),
      close: () => getCurrentWindow().close(),
      startDragging: () => getCurrentWindow().startDragging(),
      startResizeDragging: (direction) => getCurrentWindow().startResizeDragging(direction),
      isMaximized: () => getCurrentWindow().isMaximized(),
      isFullscreen: () => getCurrentWindow().isFullscreen(),
      onStateChange: (cb) => getCurrentWindow().onResized(() => cb()),
    },
    safeMode: safeModeFromUrl(location.href),
  };
}
