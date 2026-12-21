/**
 * What the UI kernel needs from where it runs (06-client): the desktop shell, a browser
 * served by a core, or the test relay in front of real cores.
 */

import type { PageInfo, PickedElement } from '@kumikit/ui-sdk';

/** What arrives on a connection, in order (the shell bridge's `Incoming`). */
export type Incoming = { type: 'line'; line: string } | { type: 'closed'; reason: string };

/**
 * Why connecting failed, as the shell's `bridge_connect` reports it: `unauthorized` (the
 * device was revoked), `certificate_changed`, `unreachable`, `unknown_profile`, … The UI
 * stops retrying on the first two.
 */
export class ConnectError extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

/** An open line connection to a core. */
export interface LineConnection {
  send(line: string): Promise<void>;
  close(): void;
  /** Serves a core's port proxy (`proxy.open`) on this machine and returns the URL to
   * load (ADR 0042). Absent where nothing can listen (a browser). */
  proxy?: {
    listen(id: string, port: number, ticket?: string): Promise<string>;
    close(id: string): Promise<void>;
  };
}

/** A rectangle in the app page's CSS pixels. */
export interface WebviewBounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** What a page in a plugin's child webview did (the shell's `WebviewEvent`). */
export type WebviewPageEvent =
  | { kind: 'loading'; url: string }
  | { kind: 'loaded'; url: string }
  | { kind: 'title'; title: string }
  | { kind: 'new_window'; url: string }
  | { kind: 'blocked'; url: string }
  /** The user picked an element (`webview_pick`, ADR 0051). */
  | { kind: 'picked'; element: PickedElement }
  /** A pick ended without an element: cancelled, or the page went away. */
  | { kind: 'pick_ended' };

/** A PNG of a page's viewport at its device size, as the shell takes it. */
export interface WebviewSnapshot {
  /** Base64 of the PNG. */
  data: string;
  width: number;
  height: number;
}

/** Native child webviews over the app page (ADR 0042), desktop only. */
export interface PlatformWebviews {
  /** Opens `url` for `plugin` over `bounds`; resolves with the webview's label. */
  create(
    plugin: string,
    url: string,
    bounds: WebviewBounds,
    visible: boolean,
    on: (e: WebviewPageEvent) => void,
  ): Promise<string>;
  setBounds(label: string, bounds: WebviewBounds): Promise<void>;
  navigate(label: string, url: string): Promise<void>;
  action(label: string, action: 'back' | 'forward' | 'reload' | 'show' | 'hide' | 'close'): Promise<void>;
  // Page automation (ADR 0051): fixed operations compiled into the shell.
  inspect?(label: string): Promise<PageInfo>;
  click?(label: string, selector: string): Promise<void>;
  type?(label: string, selector: string, text: string): Promise<void>;
  /** Starts a pick; the result comes as a `picked` or `pick_ended` event. */
  pick?(label: string): Promise<void>;
  pickCancel?(label: string): Promise<void>;
  snapshot?(label: string): Promise<WebviewSnapshot>;
}

/** A UI plugin or theme as the client plugin store lists it. */
export interface ClientPluginEntry {
  id: string;
  version: string;
  /** Bundled with the app (read-only) or installed by the user. */
  source: 'bundled' | 'installed';
  /** The manifest, as JSON. The UI kernel checks its contents when it loads it. */
  manifest: unknown;
  /** Who signed it, and the registry it came from (10-distribution). */
  publisher?: { key: string; registry?: string };
  /** Installed from a local file or folder: it can be reloaded while it is written. */
  local?: boolean;
  /** SHA-256 of the installed package; it changes with each reinstall. */
  sha256?: string;
}

/** What a UI plugin needs: how its code runs, the hosts it may contact, its core plugins. */
export interface UiNeeds {
  isolation?: string;
  network?: string[];
  requiresCore?: string[];
  /** Shows web pages in child webviews (ADR 0042). */
  webview?: boolean;
  /** Opens ports on a core's machine (ADR 0042). */
  ports?: boolean;
  /** Reads and controls the pages it shows (ADR 0051). */
  automate?: boolean;
  /** The agent tools it serves (ADR 0051). */
  tools?: string[];
  /** Contracts it reads topics from and calls methods on (`[requires] uses`, ADR 0052). */
  uses?: string[];
}

/** A UI plugin or theme a registry offers (the shell's `client_registry_search`). */
export interface ClientRegistryResult {
  id: string;
  name: string;
  description?: string;
  kind: string[];
  publisher: string;
  key: string;
  registry: string;
  registryName: string;
  repository?: string;
  version: string;
  ui: UiNeeds;
  starter: boolean;
}

/** An update a registry offers for an installed UI plugin or theme. */
export interface ClientUpdate {
  plugin: string;
  from: string;
  to: string;
  registry: string;
  ui: UiNeeds;
  /** It needs more than the installed version: new hosts, or inline code. */
  widens: boolean;
}

/** A plugin to install from the client's registries. */
export interface ClientRef {
  id: string;
  version?: string;
  sha256?: string;
  registry?: string;
}

/** A connection profile as the shell shows it: no address, no token. */
export interface ProfileInfo {
  /** The connection id in addresses. */
  name: string;
  label: string;
  /** `local` (this computer), `tls` (paired), `ssh`, `wsl` (Windows only), or `core` (the core serving a browser). */
  kind: 'local' | 'tls' | 'ssh' | 'wsl' | 'core';
  /** Present on SSH and WSL profiles: whether matching `kumikit` is synced automatically. */
  autoSync?: boolean;
}

export interface PairRequest {
  name: string;
  label: string;
  /** `host[:port]`, or the URL `kumikit pair` printed. */
  address: string;
  /** The fingerprint the user confirmed. */
  fingerprint: string;
  code: string;
  deviceName?: string;
}

export interface SshRequest {
  name: string;
  label: string;
  destination: string;
  command?: string;
  autoSync?: boolean;
}

export interface SshUpdateRequest {
  name: string;
  autoSync: boolean;
}

export interface SshTargetRequest {
  profile?: string;
  destination?: string;
  command?: string;
  ifIdle?: boolean;
}

export interface WslRequest {
  name: string;
  label: string;
  distro: string;
  command?: string;
  autoSync?: boolean;
}

export interface WslUpdateRequest {
  name: string;
  autoSync: boolean;
}

export interface WslTargetRequest {
  profile?: string;
  distro?: string;
  command?: string;
  ifIdle?: boolean;
}

export interface SshProbeResult {
  os: string;
  arch: string;
  target?: string;
  supported: boolean;
  remoteBinary?: string;
  remoteVersion?: string;
  localVersion: string;
  status: 'match' | 'missing' | 'mismatch' | 'unsupported';
}

export interface SshSyncResult {
  installedVersion: string;
  remoteBinary: string;
  startedCore: boolean;
  updatedCommand?: string;
}

export type AppInstallKind = 'appimage' | 'deb' | 'rpm' | 'macos_app' | 'windows_nsis' | 'unsupported';

/** Release channel: tested `stable` releases or daily `nightly` builds of `main`. */
export type ReleaseChannel = 'stable' | 'nightly';

export interface AppUpdateInfo {
  currentVersion: string;
  target: string;
  installKind: AppInstallKind;
  canAutoInstall: boolean;
  /** The channel this build belongs to, followed unless the user picks another. */
  channel: ReleaseChannel;
  stagedVersion?: string;
}

export interface AppUpdateCheckResult {
  currentVersion: string;
  latestVersion: string;
  updateAvailable: boolean;
  /** The channel that was checked. */
  channel: ReleaseChannel;
  tag: string;
  publishedAt: string;
  notesUrl: string;
  notes?: string;
  installKind: AppInstallKind;
  canAutoInstall: boolean;
  assetAvailable: boolean;
  assetSize?: number;
  /**
   * Present when this build is a nightly and the checked stable release is older: whether
   * the app can move back to it now (it reads the local core's data), and why not.
   */
  downgrade?: AppDowngradeOffer;
}

export interface AppDowngradeOffer {
  allowed: boolean;
  reason?: string;
}

export interface AppUpdateDownloadResult {
  version: string;
  path: string;
  canAutoInstall: boolean;
  readyToInstall: boolean;
}

export interface AppUpdateApplyResult {
  applied: boolean;
  relaunching: boolean;
  message: string;
  packagePath?: string;
}

export interface Removed {
  /** Whether this device was revoked on the core. */
  revoked: boolean;
  /** The device id to revoke there by hand, if not. */
  deviceId?: string;
}

/** A file the user picked, read in the page. */
export interface PickedFile {
  name: string;
  bytes: Uint8Array;
}

/** Edge or corner direction for custom borderless window resize dragging. */
export type ResizeDirection =
  | 'East'
  | 'North'
  | 'NorthEast'
  | 'NorthWest'
  | 'South'
  | 'SouthEast'
  | 'SouthWest'
  | 'West';

/** Desktop window chrome configuration reported by the shell. */
export interface WindowChrome {
  /** Whether the shell removed OS titlebar decorations (`decorations(false)`). */
  borderless: boolean;
  /** Whether macOS native overlay traffic lights sit inside the top-left of the bar. */
  nativeOverlay: boolean;
  /** Whether a Linux tiling window manager was detected. */
  tiling: boolean;
  /** Whether custom edge resize handles should be shown (undecorated Linux stacking DE). */
  customResize: boolean;
}

/** Native window controls exposed by the desktop shell (absent in browsers/relay). */
export interface WindowControls {
  chrome(): Promise<WindowChrome>;
  minimize(): Promise<void>;
  toggleMaximize(): Promise<void>;
  close(): Promise<void>;
  startDragging(): Promise<void>;
  startResizeDragging(direction: ResizeDirection): Promise<void>;
  isMaximized(): Promise<boolean>;
  isFullscreen(): Promise<boolean>;
  onStateChange(cb: () => void): Promise<() => void>;
}

/** A file picked for attachment via a native OS file dialog rooted at a project directory. */
export interface PickedAttachment {
  name: string;
  mimeType: string;
  data: string;
  size: number;
}

export interface Platform {
  readonly kind: 'tauri' | 'relay' | 'browser';
  /** The profile that always exists: `local` on the desktop, `core` in a browser. */
  readonly home: string;
  /** Opens a connection to a profile's core. Rejects with a {@link ConnectError}. */
  connect(profile: string, on: (m: Incoming) => void): Promise<LineConnection>;
  /** Connection profiles. Rejects with a {@link ConnectError}. */
  profiles: {
    /** Whether cores can be added and removed here (not in a browser). */
    readonly editable: boolean;
    list(): Promise<ProfileInfo[]>;
    /** The certificate fingerprint of the core at an address. */
    probe(address: string): Promise<string>;
    pair(request: PairRequest): Promise<ProfileInfo>;
    addSsh(request: SshRequest): Promise<ProfileInfo>;
    updateSsh?(request: SshUpdateRequest): Promise<ProfileInfo>;
    probeSsh?(request: SshTargetRequest): Promise<SshProbeResult>;
    syncSsh?(request: SshTargetRequest): Promise<SshSyncResult>;
    /** Windows only: direct stdio connections to cores running inside WSL distributions. */
    listWslDistros?(): Promise<string[]>;
    addWsl?(request: WslRequest): Promise<ProfileInfo>;
    updateWsl?(request: WslUpdateRequest): Promise<ProfileInfo>;
    probeWsl?(request: WslTargetRequest): Promise<SshProbeResult>;
    syncWsl?(request: WslTargetRequest): Promise<SshSyncResult>;
    remove(name: string): Promise<Removed>;
  };
  /** A file's contents, picked with a file input (for uploads to a core). */
  pickBytes(accept: string): Promise<PickedFile | null>;
  /** Multi-file native picker rooted at `defaultPath` when supported (desktop shell). */
  pickAttachments?(title: string, defaultPath?: string): Promise<PickedAttachment[]>;
  /** A path on the core's machine, or null if the user cancelled. */
  pickFile(title: string, extensions: string[]): Promise<string | null>;
  pickFolder(title: string): Promise<string | null>;
  /** The URL of a file inside a UI plugin. `hash` (the package's SHA-256) goes into the
   * query (`?h=`), so a reinstalled local plugin is fetched again, not from a cache. */
  pluginUrl(id: string, path: string, hash?: string): string;
  /** Opens a checked `https` (or loopback `http`) link outside the app: the system browser,
   * or a new browser tab. Absent where links cannot be opened. */
  openExternal?(url: string): Promise<void>;
  /** Native child webviews for UI plugins granted `webview` (desktop only). */
  readonly webviews?: PlatformWebviews;
  clientPlugins: {
    list(): Promise<ClientPluginEntry[]>;
    /** A `.kkp` file or a plugin folder; `replace` reinstalls over a local one. */
    install(path: string, replace?: boolean): Promise<ClientPluginEntry>;
    remove(id: string): Promise<void>;
  };
  /** UI plugins and themes from registries, through the shell (absent in a browser).
   * Failures are {@link ConnectError}s with the shell's codes (`unavailable`,
   * `untrusted`, `invalid`, `not_found`, `conflict`). Nothing is fetched until called. */
  readonly registry?: {
    search(query: string, refresh: boolean): Promise<ClientRegistryResult[]>;
    install(plugin: ClientRef): Promise<ClientPluginEntry>;
    updates(refresh: boolean): Promise<ClientUpdate[]>;
    update(id: string, version: string): Promise<ClientPluginEntry>;
    registries(): Promise<string[]>;
    setRegistries(urls: string[]): Promise<void>;
    /** The client lockfile's text. */
    lock(): Promise<string>;
  };
  /** Signed desktop application updates through the shell (absent in a browser). */
  readonly updates?: {
    info(): Promise<AppUpdateInfo>;
    /** Checks `channel` (default: the last one checked, else the build's channel). */
    check(channel?: ReleaseChannel): Promise<AppUpdateCheckResult>;
    download(): Promise<AppUpdateDownloadResult>;
    /** `allowDowngrade`: install the older stable release last checked (a nightly moving back). */
    apply(version: string, allowDowngrade: boolean): Promise<AppUpdateApplyResult>;
  };
  /** Desktop window chrome and native window controls (absent in a browser). */
  readonly window?: WindowControls;
  /** Whether to start without UI plugins (06-client, safe mode). */
  readonly safeMode: boolean;
  /** Only in a browser served by a core: pairing this browser, and signing out. */
  readonly browser?: {
    /** Pairs with a code from `kumikit pair`; the core keeps the token in an HttpOnly cookie. */
    pair(code: string, deviceName: string): Promise<void>;
    /** Revokes this browser's device on the core. */
    signOut(): Promise<void>;
  };
}

/** Reads a file the user picks with a standard file input: the page gets only the file
 * chosen, through the browser's own picker, and no native command is involved. */
export function pickWithInput(accept: string, doc: Document = document): Promise<PickedFile | null> {
  return new Promise((resolve) => {
    const input = doc.createElement('input');
    input.type = 'file';
    input.accept = accept;
    input.hidden = true;
    input.setAttribute('data-kk-picker', '');
    const done = (file: PickedFile | null) => {
      input.remove();
      resolve(file);
    };
    input.addEventListener('change', () => {
      const f = input.files?.[0];
      if (!f) return done(null);
      void f.arrayBuffer().then(
        (b) => done({ name: f.name, bytes: new Uint8Array(b) }),
        () => done(null),
      );
    });
    input.addEventListener('cancel', () => done(null));
    doc.body.append(input);
    input.click();
  });
}

/** Base64 of bytes, in chunks so large packages do not overflow the call stack. */
export function toBase64(bytes: Uint8Array): string {
  let s = '';
  for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(s);
}

/** Turns what a shell command or the relay rejected with into a {@link ConnectError}. */
export function asConnectError(e: unknown): ConnectError {
  if (e instanceof ConnectError) return e;
  if (typeof e === 'object' && e !== null && 'code' in e && 'message' in e) {
    return new ConnectError(String((e as { code: unknown }).code), String((e as { message: unknown }).message));
  }
  return new ConnectError('internal', e instanceof Error ? e.message : String(e));
}

declare const __KK_PLATFORM__: 'tauri' | 'relay' | 'browser';

/** The adapter this bundle was built for. */
export async function loadPlatform(): Promise<Platform> {
  if (__KK_PLATFORM__ === 'relay') {
    const m = await import('./relay');
    return m.relayPlatform();
  }
  if (__KK_PLATFORM__ === 'browser') {
    const m = await import('./browser');
    return m.browserPlatform();
  }
  const m = await import('./tauri');
  return m.tauriPlatform();
}

/** `?safe` in the start URL. */
export function safeModeFromUrl(url: string): boolean {
  return new URL(url).searchParams.has('safe');
}

/** `?h=<hash>` for {@link Platform.pluginUrl}, or nothing without a hash. */
export function hashQuery(hash: string | undefined): string {
  return hash ? `?h=${encodeURIComponent(hash)}` : '';
}
