/**
 * `@kumikit/ui-sdk` 0.1: what a UI plugin sees (`docs/spec/07-ui-plugins.md`).
 *
 * Framework-agnostic on purpose (ADR 0004): contributions are `mount(el, props) →
 * unmount` and plain data. Nothing here depends on Svelte or any other UI library.
 */
import type {
  Approval,
  Attachment,
  BusMessageEvent,
  EventNotification,
  HandoffMode,
  Methods,
  ModelInfo,
  PermissionMode,
  ProviderInfo,
  ProviderModel,
  QueueEntry,
  QueueHold,
  QueueTrigger,
  Resolution,
  SlashCommand,
  Thread,
  ThreadStatus,
  TurnOutcome,
  TurnPurpose,
} from '@kumikit/protocol';

export type {
  Attachment,
  BusMessageEvent,
  HandoffMode,
  PermissionMode,
  ProviderInfo,
  ProviderModel,
  QueueEntry,
  QueueHold,
  QueueTrigger,
  SlashCommand,
  TurnPurpose,
};

import type { Slot, TokenName } from './generated';

export type { Slot, TokenName, TokenType } from './generated';
export { CONTRAST_PAIRS, SDK_VERSION, SLOTS, TOKENS } from './generated';
export { isComposing, tokenVar } from './helpers';

/** Undoes a registration or a mount. */
export type Dispose = () => void;

/** What `mount` returns: a function that removes what it added, or nothing. */
export type Unmount = Dispose | void;

/** Something the UI kernel mounts into an element it owns. */
export interface Mountable<P> {
  /** Draws into `el`. Must not touch anything outside it. */
  mount(el: HTMLElement, props: P): Unmount;
  /** Optional in-place update for streaming items, avoiding unmount and remount (since 0.1.8). */
  update?(el: HTMLElement, props: P): void;
}

/** Where a thread lives: `<connection>/<workspace>/<thread>` (06-client, Addressing). */
export interface ThreadAddress {
  connection: string;
  workspace: string;
  thread: string;
}

// ---- the folded thread view ----

/** One entry in a turn's transcript, folded from thread events. */
export type TranscriptItem =
  | { kind: 'message'; text: string; done: boolean }
  | { kind: 'reasoning'; text: string }
  | {
      kind: 'tool';
      call: string;
      name: string;
      input: unknown;
      output: string;
      ok?: boolean;
      result?: unknown;
    }
  | { kind: 'file.changed'; path: string; diff?: string }
  | {
      kind: 'approval';
      approval: Approval;
      resolution?: Resolution;
      /** Submitted values when the approval carried a JSON Schema `form` (ADR 0052). */
      values?: Record<string, unknown>;
    }
  | { kind: 'plugin.event'; plugin: string; event: string; data: unknown }
  /** A message the user sent with `thread.steer`, where the agent took it (since 0.1.4). */
  | { kind: 'steer'; text: string }
  /** Bounded conversation history delivered after switching provider (since 0.1.5). */
  | {
      kind: 'handoff';
      from: ProviderModel;
      to: ProviderModel;
      messages: number;
      truncated: boolean;
      rendered: string;
    };

/** The kind strings of transcript items; `plugin.event` items also match
 * `plugin.event:<plugin>/<kind>`. */
export type TranscriptKind = TranscriptItem['kind'];

/** One turn: the user's input and what followed. */
export interface TurnView {
  id: string;
  input: string;
  attachments?: Attachment[];
  started: string;
  ended?: string;
  outcome?: TurnOutcome;
  error?: string;
  /** Provider that ran this turn (since 0.1.5). */
  provider?: string;
  /** Model that ran this turn (since 0.1.5). */
  model?: string;
  /** Purpose of a kernel-initiated turn (since 0.1.5). */
  purpose?: TurnPurpose;
  items: TranscriptItem[];
  usage?: { inputTokens: number; outputTokens: number; cost?: number };
}

/** A provider switch recorded in a thread's log (since 0.1.5). */
export interface ThreadSwitchView {
  seq: number;
  afterTurnId?: string;
  from: ProviderModel;
  to: ProviderModel;
  handoff: HandoffMode;
  summaryFailed?: boolean;
}

/** A thread as the UI kernel folds it from its event log. Plain data; replaced, not
 * mutated, on every change. */
export interface ThreadView {
  address: ThreadAddress;
  /** The thread record, once known. */
  thread?: Thread;
  /** Derived from the log, as the core derives it. */
  status: ThreadStatus;
  /** The last `seq` folded in. */
  seq: number;
  turns: TurnView[];
  /** Provider switches recorded in the log, in order (since 0.1.5). */
  switches?: ThreadSwitchView[];
  pendingApprovals: Approval[];
  /** The texts of `queue`, in order. Kept for plugins written against 0.1.2; read
   * `queue` instead. */
  queued: string[];
  /** Messages waiting for the running turn to end, in order (since 0.1.3). Edit them
   * with the `thread.queue.*` commands. */
  queue: QueueEntry[];
  /** Why the queue waits instead of starting its next message (since 0.1.3). */
  queueHold?: QueueHold;
  /** Queue entry ids that fell back from `thread.steer` (`reason: "not_steered"`; since
   * 0.1.4). */
  notSteered?: string[];
  /** Slash commands reported by the thread's provider (`commands.available`; since 0.1.5). */
  commands?: SlashCommand[];
  /** Active usage/rate limit info when `status === 'limited'` (since 0.1.5). */
  limit?: { resetAt?: string; message: string };
  /** Whether the connection is live (false while reconnecting). */
  live: boolean;
}

// ---- slots ----

/** Props of a `transcript.renderer` mount. Items are replaced, not changed, so a
 * renderer is mounted again only when its item changes. */
export interface RendererProps {
  item: TranscriptItem;
  /** The thread the item belongs to. */
  address: ThreadAddress;
  /** Runs a kernel or plugin command, for example `approval.respond` with
   * `{ approval, decision, values? }`. */
  run(command: string, args?: unknown): Promise<unknown>;
}

/** Props given to mounts that belong to a thread. */
export interface ThreadProps {
  address: ThreadAddress;
  /** The connection the thread is on. */
  connection: Connection;
}

/** The places a contribution may be moved between with **Move to…** (since 0.1.9). */
export type Placement = 'sidebar.section' | 'inspector.tab' | 'view';

/** Every `Placement`, in menu order. */
export const PLACEMENTS: readonly Placement[] = ['sidebar.section', 'inspector.tab', 'view'];

/** The core and workspace a contribution acts for, with or without an open thread
 * (since 0.1.9). `workspace` is absent when the active tab has none. */
export interface WorkspaceProps {
  connection: Connection;
  workspace?: string;
  /** Where the contribution is mounted now. A contribution with `placements` gets the
   * props of that place: `view` and `args` only in a view tab, `address` only in the
   * inspector. */
  placement?: Placement;
}

/** What a contribution to a placeable slot may add: the places it may go. Its `slot` is
 * the default and must be among them (since 0.1.9). */
export interface Placeable {
  placements?: readonly Placement[];
}

/** Props of an `inspector.tab` mount: the active tab's workspace, and its thread if one is
 * open. */
export interface InspectorProps extends WorkspaceProps {
  address?: ThreadAddress;
}

/** Props of a `composer.accessory` mount. */
export interface ComposerProps extends ThreadProps {
  /** Inserts text at the composer's cursor. */
  insert(text: string): void;
}

/** A view tab's status light, like a thread's (since 0.1.9). */
export type ViewStatus = 'idle' | 'running' | 'attention';

/** What a mounted view may change about its own tab (since 0.1.9). */
export interface ViewHandle {
  /** The instance's key; stable for as long as the tab is open, across restarts. */
  readonly key: string;
  /** The tab's title. Saved, so a restored tab shows it before the view mounts. */
  setTitle(title: string): void;
  /** The tab's status light. */
  setStatus(status: ViewStatus): void;
  /** While dirty, closing the tab asks the user first. */
  setDirty(dirty: boolean): void;
  /** Replaces the saved `args` the view is restored from (JSON only). Does not remount. */
  setArgs(args: unknown): void;
  /** While true and focus is inside this view, global Kumikit shortcuts (palette, sidebar,
   * tab switching) are bypassed so the view receives keys such as `Tab` and `Ctrl+…`.
   * Pressing `Ctrl+Shift+Escape` always releases capture back to Kumikit (since 0.1.11). */
  setCaptureKeys(capture: boolean): void;
  /** Closes the tab, without asking even when dirty. */
  close(): void;
}

/** Props of what a popover or dialog mounts (since 0.1.9). */
export interface OverlayProps {
  /** Closes the popover or dialog; focus goes back where it was. */
  close(): void;
}

/** An open popover or dialog (since 0.1.9). */
export interface OverlayHandle {
  close(): void;
  /** Settles once it is closed, by `close`, Escape, an outside click or the UI kernel. */
  readonly closed: Promise<void>;
}

/** Options of `ctx.ui.popover` (since 0.1.9). */
export interface PopoverOptions {
  /** The popover's accessible name, for example "Schedule a message". */
  label: string;
  /** Above the anchor (the default) or below; it flips when there is no room. */
  placement?: 'above' | 'below';
}

/** Options of `ctx.ui.dialog` (since 0.1.9). */
export interface DialogOptions {
  /** Shown in the dialog's header, and its accessible name. */
  title: string;
  /** About 400, 600 or 900 pixels wide; `medium` by default. */
  size?: 'small' | 'medium' | 'large';
}

/** Where `ctx.ui.openView` opens a view (since 0.1.9). */
export interface OpenViewOptions {
  /** The active pane (the default), or a new split to its right. */
  pane?: 'active' | 'split';
  /** Focus an open instance of the view with the same `args` instead of opening another. */
  reuse?: boolean;
  /** Open in a reusable preview tab (replacing any open preview tab of the same view in
   * the same workspace) until pinned by opening without `preview` or marking dirty. */
  preview?: boolean;
}

/** Props of a `view` mount. `connection` and `workspace` are the ones the view was opened
 * for; they do not follow the active tab (since 0.1.9; 0.1.8 gave only `args`). */
export interface ViewProps extends WorkspaceProps {
  /** Thread id the view was opened from, if any (since 0.1.14). */
  thread?: string;
  args?: unknown;
  view: ViewHandle;
}

/** What each slot accepts. */
export interface SlotContributions {
  /** Props follow the active tab's core and workspace (the workspace since 0.1.9). */
  'sidebar.section': { id: string; title: string } & Placeable & Mountable<WorkspaceProps>;
  /** Props follow the active tab's core, workspace and thread (`InspectorProps` since
   * 0.1.9; before, `address` and `connection` only). */
  'inspector.tab': { id: string; title: string } & Placeable & Mountable<InspectorProps>;
  'statusbar.item': { id: string } & Mountable<Record<string, never>>;
  'composer.accessory': { id: string } & Mountable<ComposerProps>;
  'thread.header': { id: string } & Mountable<ThreadProps>;
  'thread.view': { id: string } & Mountable<ThreadProps>;
  /** `kind` is a transcript item kind, or `plugin.event:<plugin>/<kind>`. */
  'transcript.renderer': { kind: string } & Mountable<RendererProps>;
  'settings.page': { id: string; title: string; order?: number } & Mountable<
    Record<string, never>
  >;
  /** `palette: false` leaves the view out of the palette's "Open …" entries, for a view
   * that needs `args` to be useful (since 0.1.9). `singleton: true` keeps at most one
   * instance per `(connection, workspace)`. `scope` controls whether the view is bound to
   * its workspace (`'workspace'`) or may attach to any workspace (`'global'`). */
  view: {
    id: string;
    title: string;
    palette?: boolean;
    singleton?: boolean;
    scope?: 'workspace' | 'global';
  } & Placeable &
    Mountable<ViewProps>;
  /** Declared in a sandboxed panel plugin's manifest only (since 0.1.9). */
  'composer.button': PanelButton;
  /** Declared in a sandboxed panel plugin's manifest only (since 0.1.9). */
  'statusbar.button': PanelButton;
  command: CommandSpec;
}

/** What a panel button opens: a new frame of the plugin's panel document in a popover
 * next to the button or in a dialog (its `hello.slot` is `popover` or `dialog`, and
 * `contribution` the button's id), or one of the plugin's views as a tab (since 0.1.9). */
export type PanelButtonOpens =
  | { in: 'popover' }
  | { in: 'dialog'; size?: 'small' | 'medium' | 'large' }
  | { in: 'tab'; view: string };

/** Live text source for a declarative panel button: either a topic of a core plugin in
 * `requires.core` (`plugin:<plugin>/<name>[/<workspace>]`; since 0.1.10) or a topic of a
 * contract in `requires.uses` (`contract:<contract>/<name>[/<workspace>]`; since 0.1.16).
 * Events whose `data` carries `{ text?: string, tooltip?: string }` update the button. */
export type PanelButtonTopic =
  | {
      /** Core plugin id (must be in the UI plugin's `requires.core`). */
      plugin: string;
      /** Topic name declared by that core plugin. */
      name: string;
      /** `core` (default) or `workspace` (follows the active tab's workspace). */
      scope?: 'core' | 'workspace';
    }
  | {
      /** Contract id (must be in the UI plugin's `requires.uses`). */
      contract: string;
      /** Topic name declared by that contract. */
      name: string;
      /** `core` (default) or `workspace` (follows the active tab's workspace). */
      scope?: 'core' | 'workspace';
    };

/** A declarative `composer.button` or `statusbar.button` of a sandboxed panel plugin
 * (since 0.1.9). */
export interface PanelButton {
  id: string;
  /** The button's accessible name, and the popover's or dialog's title. */
  title: string;
  /** An SVG in the plugin's package, drawn in the text color. */
  icon?: string;
  /** Text next to the icon (status bar buttons). */
  text?: string;
  /** Shown on hover; the title when absent. */
  tooltip?: string;
  /** Live text and tooltip updates from a required core plugin's topic (since 0.1.10). */
  topic?: PanelButtonTopic;
  opens: PanelButtonOpens;
}

/** A palette command. */
export interface CommandSpec {
  id: string;
  title: string;
  /** For example `Mod+K`; `Mod` is Ctrl, or Cmd on macOS. */
  keybinding?: string;
  /** `thread.open`, `connection.ready`; joined with `&&`. */
  when?: string;
}

// ---- declarative UI (level 1) ----

/** JSON Schema for settings: objects of strings, numbers, integers, booleans and
 * enums, one level of nesting, with UI hints (07-ui-plugins, Level 1). */
export interface SettingsSchema {
  type: 'object';
  title?: string;
  properties: Record<string, SettingsProperty>;
  required?: string[];
}

export interface SettingsProperty {
  type: 'string' | 'number' | 'integer' | 'boolean' | 'object';
  title?: string;
  description?: string;
  default?: unknown;
  enum?: (string | number)[];
  minimum?: number;
  maximum?: number;
  /** For `object`: its fields. */
  properties?: Record<string, SettingsProperty>;
  /** `textarea` for long text, `select` or `radio` for enums. */
  'x-widget'?: 'textarea' | 'select' | 'radio';
  /**
   * A secret: never stored with the settings. For a core plugin, the name of the secret
   * (one of its `permissions.secrets`) that the field sets with `secret.set` (0.1.2).
   */
  'x-secret'?: boolean | string;
  /** Sort key; lower first. */
  'x-order'?: number;
}

/** A node of a `tree` view. */
export interface TreeNode {
  id: string;
  label: string;
  detail?: string;
  /** A command run with `{ id }` when the node is chosen. */
  command?: string;
  children?: TreeNode[];
}

/** The fixed vocabulary of declarative views; the UI kernel draws them with the theme. */
export type DeclarativeView =
  | { model: 'list'; items: { id: string; label: string; detail?: string; command?: string }[] }
  | { model: 'tree'; items: TreeNode[] }
  | { model: 'table'; columns: { key: string; title: string }[]; rows: Record<string, string | number | boolean>[] }
  | { model: 'markdown'; text: string }
  | { model: 'key-value'; entries: { key: string; value: string }[] }
  | { model: 'form'; schema: SettingsSchema; values: Record<string, unknown>; submit?: string }
  | { model: 'progress'; label: string; value?: number };

/** What a core plugin's command returns (`command.run`; since 0.1.2): a line the UI
 * kernel shows, and a view it opens. */
export interface CommandResult {
  message?: string;
  view?: DeclarativeView;
}

/** A declarative status bar item. */
export interface StatusItem {
  id: string;
  text: string;
  tooltip?: string;
  command?: string;
}

// ---- the context ----

/** A connection to one core, limited to what the plugin declared. */
export interface Connection {
  /** The connection's id (`local` in M2). */
  readonly id: string;
  /** Whether it is connected now. */
  readonly ready: boolean;
  /** The protocol version negotiated with this core (for example `"0.14"`), when known (since 0.1.8). */
  readonly protocol?: string | undefined;
  call<M extends keyof Methods>(
    method: M,
    params: Methods[M]['params'],
  ): Promise<Methods[M]['result']>;
  /** Calls a plugin method (`<plugin>/<method>`) or contract method (`<plugin>/<contract>/<method>`; since 0.1.16). */
  call<T = unknown>(
    method: `${string}/${string}`,
    params: Record<string, unknown>,
  ): Promise<T>;
  /** Follows a topic; events arrive after `after`. The UI kernel holds the one wire
   * subscription per topic and fans it out. */
  subscribe(topic: string, after: number, fn: (event: EventNotification) => void): Dispose;
  /** The models of a provider (cached by the UI kernel). */
  models(provider: string): Promise<ModelInfo[]>;
}

/** A plugin's view of the UI kernel. */
export interface PluginContext {
  /** This plugin's id. */
  readonly id: string;
  slots: {
    register<S extends Slot>(slot: S, contribution: SlotContributions[S]): Dispose;
  };
  commands: {
    register(spec: CommandSpec, handler: (args?: unknown) => unknown): Dispose;
    run(id: string, args?: unknown): Promise<unknown>;
  };
  /** The active tab's connection, if any. */
  readonly connection: Connection | undefined;
  threads: {
    /** Calls `fn` with the folded view now and after every change. */
    watch(address: ThreadAddress, fn: (view: ThreadView) => void): Dispose;
  };
  theme: {
    /** Resolved token values of the active theme. */
    readonly tokens: Readonly<Partial<Record<TokenName, string>>>;
    readonly appearance: 'light' | 'dark';
    /** Every theme available on this client (bundled and user-imported). */
    readonly variants: readonly ThemeVariantInfo[];
    /** What the user chose. */
    readonly choice: ThemeChoiceInfo;
    /** Changes the user's choice; omitted fields keep their value. */
    select(choice: Partial<ThemeChoiceInfo>): void;
    /** Prompts for a `.json` theme file on disk, validates it, saves it, and selects it
     * (since 0.1.7). */
    importFromFile?(): Promise<ThemeVariantInfo | undefined>;
    /** Removes a user-imported theme by its key (since 0.1.7). */
    remove?(key: string): void;
    onChange(fn: () => void): Dispose;
  };
  /** Small per-plugin storage on this client (strings only). */
  storage: {
    get(key: string): string | undefined;
    set(key: string, value: string): void;
    delete(key: string): void;
  };
  /** Shows a short message. */
  notify(message: string, tone?: 'info' | 'success' | 'warning' | 'danger'): void;
  /** Route text insertions to mounted thread composers (since 0.1.14). */
  composer?: {
    /** Inserts `text` at the caret of the composer for `options.address` (default: the
     * focused thread's composer) without sending. Resolves `false` when no such composer
     * is open. */
    insert(text: string, options?: ComposerInsertOptions): Promise<boolean>;
    /** Registers a mounted composer for `address` so plugins and panels can insert text
     * into it. Returns a function that unregisters it. */
    register(address: ThreadAddress, handler: ComposerHandler): Dispose;
  };
  ui: {
    /** Renders markdown into `el` with the UI kernel's renderer. Raw HTML is shown as
     * text; links are not followed. */
    markdown(el: HTMLElement, text: string): void;
    /** Mounts the UI kernel's JSON Schema form renderer into `el` (ADR 0052 §7). */
    renderForm?(el: HTMLElement, options: FormMountOptions): FormHandle;
    /** Mounts the registered `transcript.renderer` for an item (from any plugin), or a
     * plain fallback, into `el`. */
    renderItem(el: HTMLElement, props: RendererProps): Unmount;
    /** Updates an item mounted by `renderItem` in place when its renderer supports `update`,
     * returning `true`; returns `false` when the caller should unmount and re-render (since 0.1.8). */
    updateItem?(el: HTMLElement, props: RendererProps): boolean;
    /** Mounts every registered `composer.accessory` contribution into `el` (since 0.1.5). */
    renderAccessories?(el: HTMLElement, props: ComposerProps): Unmount;
    /** Opens the UI kernel's model picker next to `anchor`: search, recent models, the
     * core's providers with their icons, their models and the chosen model's settings.
     * Resolves with the choice when the picker closes, or `undefined` if nothing changed
     * (since 0.1.6). */
    pickModel?(anchor: HTMLElement, request: ModelPickRequest): Promise<ModelPick | undefined>;
    /** Opens one of this plugin's views as a tab, acting for the active tab's core and
     * workspace, and returns the instance's key. Throws if the plugin registered no view
     * with that id (since 0.1.9). */
    openView?(id: string, args?: unknown, options?: OpenViewOptions): string;
    /** Shows `content` in a popover next to `anchor`, hosted by the UI kernel: focus moves
     * in and back to the anchor, Escape and a click outside close it, and opening another
     * popover closes this one (since 0.1.9). */
    popover?(anchor: HTMLElement, content: Mountable<OverlayProps>, options: PopoverOptions): OverlayHandle;
    /** Shows `content` in a modal dialog with a title and a close button, hosted by the UI
     * kernel: focus stays in it and goes back when it closes; Escape and a click on the
     * backdrop close it (since 0.1.9). */
    dialog?(content: Mountable<OverlayProps>, options: DialogOptions): OverlayHandle;
    /** Opens an `https` link (or `http` on `localhost`) outside the app: the system browser
     * in the desktop app, a new tab in the browser client. The first link to each host
     * shows the whole URL and asks. Resolves with whether it was opened (since 0.1.9). */
    openExternal?(url: string): Promise<boolean>;
    /** Shows a web page over `el` in a native child webview that follows the element's
     * position and size (since 0.1.12). Desktop app only, for plugins whose manifest has
     * `webview = true`; returns `undefined` elsewhere (fall back to `openExternal`). The
     * page gets no access to the app, only `http`, `https` and `about:blank` load, and it
     * is hidden (a placeholder shows instead) while a popover, dialog, menu or the
     * palette covers it. It closes when `close` is called or the plugin is disabled. */
    webview?(el: HTMLElement, options: WebviewOptions): WebviewHandle | undefined;
    /** Makes a port on the core's machine loopback reachable from this client and resolves
     * with the URL to load, or `undefined` where that is not possible (since 0.1.12). For
     * plugins whose manifest has `ports = true`. On the local core the URL is the port
     * itself; on a remote core the desktop app tunnels to it, which the user must allow
     * for that core. Rejects with the core's error (for example `permission_denied`). */
    openPort?(port: number, options?: OpenPortOptions): Promise<PortProxy | undefined>;
    /** The TCP ports listening on the core's machine (loopback and wildcard addresses), one
     * per port, lowest first (since 0.1.15). For plugins whose manifest has `ports = true`;
     * a remote core answers only when the user allowed port forwarding for it. Rejects
     * with the core's error (for example `permission_denied`). */
    listPorts?(options?: OpenPortOptions): Promise<PortListener[]>;
  };
  /** Agent tools this plugin serves (since 0.1.15, ADR 0051). */
  tools?: {
    /** Serves the manifest's tool `name` (`[[contributes.tools]]`) for agents of the
     * threads this client shows. The UI kernel has already checked the input against the
     * tool's schema, and for `write` tools the user has approved the call. Resolve with
     * the result (a string is one text item); throw to fail the call with the error's
     * message. `signal` aborts when the agent's turn ends or the call times out (60 s).
     * A declared tool without a handler fails with "not available". Returns a function
     * that stops serving it. Inline plugins only. */
    handle(name: string, handler: ToolHandler): Dispose;
  };
}

/** One item of a tool result: MCP text or image content (since 0.1.15). */
export type ToolContent =
  | { type: 'text'; text: string }
  /** `data` is base64; `mimeType` is `image/png`, `image/jpeg`, `image/gif` or
   * `image/webp`, at most 5 MiB. */
  | { type: 'image'; data: string; mimeType: string };

/** Who a tool call is for (since 0.1.15). */
export interface ToolCallContext {
  /** The calling agent's thread. */
  thread: ThreadAddress;
  /** Its workspace's id (also in `thread`). */
  workspace: string;
  /** Aborts when the call is cancelled. */
  signal: AbortSignal;
}

/** Serves one agent tool call (since 0.1.15). */
export type ToolHandler = (input: unknown, context: ToolCallContext) => Promise<string | ToolContent[]> | string | ToolContent[];

/** A TCP port listening on a core's machine (since 0.1.15). */
export interface PortListener {
  port: number;
  /** `127.0.0.1`, `::1`, `0.0.0.0` or `::`. */
  address: string;
  /** The process, when the core can see it. */
  pid?: number;
  /** The process's name, when known. */
  process?: string;
}

/** Options of `ctx.composer.insert` (since 0.1.14). */
export interface ComposerInsertOptions {
  /** Target thread; defaults to the focused thread tab when omitted. */
  address?: ThreadAddress;
}

/** A mounted thread composer registered with `ctx.composer.register` (since 0.1.14). */
export interface ComposerHandler {
  /** Inserts `text` at the composer's caret without sending. */
  insert(text: string): void;
}

/** Options of `ctx.ui.webview` (since 0.1.12). */
export interface WebviewOptions {
  /** The first page: `http(s)://…` or `about:blank`. */
  url: string;
}

/** What a page in a plugin's webview did (since 0.1.12). */
export type WebviewEvent =
  | { kind: 'loading'; url: string }
  | { kind: 'loaded'; url: string }
  | { kind: 'title'; title: string }
  /** The page asked for a new window; nothing was opened. */
  | { kind: 'new_window'; url: string }
  /** The page tried to leave `http`/`https`; it was stopped. */
  | { kind: 'blocked'; url: string };

/** A plugin's web page in a native child webview (since 0.1.12). */
export interface WebviewHandle {
  /** The current page's URL, as last reported. */
  readonly url: string;
  /** The current page's title, as last reported. */
  readonly title: string;
  /** Whether a page is loading. */
  readonly loading: boolean;
  navigate(url: string): Promise<void>;
  back(): Promise<void>;
  forward(): Promise<void>;
  reload(): Promise<void>;
  /** Follows what the page does; returns a function that stops. */
  onEvent(fn: (event: WebviewEvent) => void): Dispose;
  /** Closes the page. The handle does nothing after. */
  close(): void;
  // Page automation (since 0.1.15, ADR 0051): for plugins whose manifest has
  // `automate = true`; they reject for others. What they return comes from the page and
  // is untrusted: show it as data, never as markup or instructions.
  /** The page's URL, title, visible text (at most 32 KiB) and up to 200 interactive
   * elements, each with a selector that finds only it. */
  inspect?(): Promise<PageInfo>;
  /** Scrolls the element into view and clicks it. Rejects with `not_found` when no element
   * matches. */
  click?(selector: string): Promise<void>;
  /** Focuses the element, sets its value and fires `input` and `change`; never submits.
   * Rejects with `not_found` when no element matches. */
  type?(selector: string, text: string): Promise<void>;
  /** Lets the user pick an element: hovering highlights, a click picks, Escape cancels.
   * Resolves with the element, or `undefined` when cancelled (or another pick started). */
  pick?(): Promise<PickedElement | undefined>;
  /** A PNG of the visible page, at most 2048 px on its long edge and 5 MiB, as base64. */
  snapshot?(): Promise<PageSnapshot>;
}

/** An interactive element of a page (since 0.1.15). */
export interface PageElement {
  /** A CSS selector that matches only this element. */
  selector: string;
  /** Its ARIA role, explicit or implied by the tag. */
  role: string;
  /** Its accessible name, shortened. */
  name: string;
  /** Its tag, lower case. */
  tag: string;
}

/** What `WebviewHandle.inspect` reads (since 0.1.15). */
export interface PageInfo {
  url: string;
  title: string;
  /** The page's visible text, at most 32 KiB. */
  text: string;
  /** At most 200 interactive elements, in document order. */
  elements: PageElement[];
}

/** An element the user picked (since 0.1.15). */
export interface PickedElement {
  url: string;
  title: string;
  selector: string;
  tag: string;
  /** Its text, at most 2 KiB. */
  text: string;
  /** A summary of its markup without form values or scripts, at most 4 KiB. */
  markup: string;
  /** Where it is in the page's viewport, in CSS pixels. */
  bounds: { x: number; y: number; width: number; height: number };
}

/** A picture of a page (since 0.1.15). */
export interface PageSnapshot {
  /** Base64 of the PNG. */
  data: string;
  mimeType: 'image/png';
  width: number;
  height: number;
}

/** Options of `ctx.ui.openPort` (since 0.1.12). */
export interface OpenPortOptions {
  /** The core whose machine has the port; defaults to the active tab's. */
  connection?: string;
}

/** A port on a core's machine, reachable from this client (since 0.1.12). */
export interface PortProxy {
  /** The URL to load, for example `http://127.0.0.1:53817/`. */
  readonly url: string;
  /** Stops the proxy. */
  close(): Promise<void>;
}

/** What `ctx.ui.pickModel` starts from (since 0.1.6). */
export interface ModelPickRequest {
  /** The connection whose providers to offer. */
  connection: string;
  /** The current provider, model and settings, if any. */
  provider?: string;
  model?: string;
  options?: Readonly<Record<string, string>>;
}

/** A choice made in the model picker (since 0.1.6). */
export interface ModelPick {
  provider: string;
  model: string;
  /** Chosen settings by option id; a missing id means the model's default. */
  options: Record<string, string>;
}

/** A theme as plugins see it. */
export interface ThemeVariantInfo {
  /** Unique theme id (for example `tokyo-night` or `custom:my-theme`). */
  key: string;
  name: string;
  appearance: 'light' | 'dark';
  /** Whether the theme is bundled with Kumikit or added from a file by the user (since 0.1.7). */
  source?: 'bundled' | 'custom';
  /** Resolved palette tokens for rendering a preview thumbnail (since 0.1.7). */
  preview?: Readonly<Partial<Record<TokenName, string>>>;
}

/** The user's theme choice. */
export interface ThemeChoiceInfo {
  /** A variant key, or null to follow `appearance` with the default theme. */
  variant: string | null;
  appearance: 'system' | 'light' | 'dark';
  /** Turn motion off even if the system does not ask to. */
  reduceMotion: boolean;
}

/** A choice option in an ADR 0052 §7 form field. */
export interface FormChoiceOption {
  const: string;
  description?: string;
}

/** One field schema in an ADR 0052 §7 form. */
export type FormFieldSchema =
  | {
      type: 'string';
      title?: string;
      description?: string;
      default?: string;
      maxLength?: number;
      oneOf?: undefined;
    }
  | {
      type: 'string';
      oneOf: FormChoiceOption[];
      title?: string;
      description?: string;
      default?: string;
      'x-other'?: boolean;
    }
  | {
      type: 'array';
      uniqueItems: true;
      items: { oneOf: FormChoiceOption[] };
      title?: string;
      description?: string;
      default?: string[];
      'x-other'?: boolean;
    }
  | {
      type: 'boolean';
      title?: string;
      description?: string;
      default?: boolean;
    };

/** An ADR 0052 §7 JSON Schema form. */
export interface FormSchema {
  type: 'object';
  description?: string;
  properties: Record<string, FormFieldSchema>;
  required?: string[];
}

/** One submitted value in a form. */
export type FormValue = string | string[] | boolean;

/** Submitted values of a form, keyed by property name. */
export type FormValues = Record<string, FormValue>;

/** Options for `ctx.ui.renderForm`. */
export interface FormMountOptions {
  schema: FormSchema;
  /** Unique prefix for radio input `name` attributes. */
  idPrefix?: string;
  /** Label for the submit button (defaults to `Submit`). */
  submitLabel?: string;
  /** Optional cancel / decline button label. */
  cancelLabel?: string;
  /** Visual tone for the cancel button (`danger` for approval Decline). */
  cancelTone?: 'danger' | 'default';
  /** Hide built-in submit/cancel buttons (when hosted in a dialog with its own footer). */
  hideActions?: boolean;
  /** Called whenever the user edits a field with the current values and validity. */
  onChange?: (values: FormValues, valid: boolean) => void;
  /** Called when the form is submitted with valid values. */
  onSubmit?: (values: FormValues) => void;
  /** Called when the cancel / decline button is clicked. */
  onCancel?: () => void;
}

/** Handle returned by `ctx.ui.renderForm`. */
export interface FormHandle {
  getValues(): FormValues;
  isValid(): boolean;
  unmount(): void;
}

/** A UI plugin module's default export. */
export interface Plugin {
  activate(ctx: PluginContext): void | Promise<void>;
  deactivate?(): void | Promise<void>;
}
