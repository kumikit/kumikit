/** Client tools (07-ui-plugins, ADR 0051): agent tools that UI plugins serve.
 *
 * A UI plugin declares its tools in its manifest and serves them with
 * `ctx.tools.handle`. The UI kernel registers the declared tools of its enabled inline
 * plugins on every connection (`tool.client.register`), reports the thread the active
 * tab shows (`client.focus`), and answers the core's `tool.client.call` with the
 * handler's result. The core has checked the input and asked for approvals already. */
import type { ClientTool, ToolClientCallParams, ToolClientResultParams, ToolContent } from '@kumikit/protocol';
import type { Dispose, ToolHandler } from '@kumikit/ui-sdk';

/** What a connection offers this module. */
export interface ToolConnection {
  readonly id: string;
  readonly ready: boolean;
  call(method: 'tool.client.register', params: { tools: ClientTool[] }): Promise<unknown>;
  call(method: 'tool.client.result', params: ToolClientResultParams): Promise<unknown>;
  notify(method: 'client.focus', params: { thread?: string }): void;
}

/** A tool a manifest declares (`[[contributes.tools]]`). */
export interface DeclaredTool {
  name?: unknown;
  title?: unknown;
  description?: unknown;
  input?: unknown;
  effect?: unknown;
}

const NAME = /^[a-z0-9_]{1,32}$/;
const IMAGE_TYPES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'];

/** A manifest's tools with their input schemas, as `tool.client.register` takes them;
 * malformed entries are left out. `schema` reads a file of the plugin's package. */
export async function declaredTools(
  plugin: string,
  tools: readonly DeclaredTool[] | undefined,
  schema: (path: string) => Promise<unknown>,
): Promise<ClientTool[]> {
  const out: ClientTool[] = [];
  for (const t of tools ?? []) {
    if (typeof t.name !== 'string' || !NAME.test(t.name)) continue;
    if (typeof t.description !== 'string' || typeof t.input !== 'string') continue;
    let inputSchema: unknown;
    try {
      inputSchema = await schema(t.input);
    } catch {
      continue;
    }
    if (typeof inputSchema !== 'object' || inputSchema === null || Array.isArray(inputSchema)) continue;
    const tool: ClientTool = {
      plugin,
      name: t.name,
      description: t.description,
      inputSchema,
      effect: t.effect === 'read' ? 'read' : 'write',
    };
    if (typeof t.title === 'string') tool.title = t.title;
    out.push(tool);
  }
  return out;
}

/** A handler's answer as MCP content; throws on anything else. */
export function toContent(value: unknown): ToolContent[] {
  if (typeof value === 'string') return [{ type: 'text', text: value }];
  if (!Array.isArray(value)) throw new Error('the tool returned neither text nor a list of content');
  return value.map((item: unknown) => {
    const i = item as Record<string, unknown> | null;
    if (i?.type === 'text' && typeof i.text === 'string') return { type: 'text', text: i.text };
    if (i?.type === 'image' && typeof i.data === 'string' && typeof i.mimeType === 'string' && IMAGE_TYPES.includes(i.mimeType)) {
      return { type: 'image', data: i.data, mimeType: i.mimeType };
    }
    throw new Error('the tool returned content that is not text or a PNG, JPEG, GIF or WebP image');
  });
}

const same = (a: readonly ClientTool[], b: readonly ClientTool[]): boolean => JSON.stringify(a) === JSON.stringify(b);

export class ClientTools {
  #handlers = new Map<string, ToolHandler>();
  #declared: ClientTool[] = [];
  /** What each connection was last told, so a reconnect re-registers and nothing else repeats. */
  #registered = new Map<string, ClientTool[]>();
  #calls = new Map<string, AbortController>();
  #focus: { connection: string; thread: string } | undefined;

  /** The tools registered on connections now. */
  get declared(): readonly ClientTool[] {
    return this.#declared;
  }

  /** `ctx.tools.handle`: serves `plugin`'s tool `name` until the returned function runs. */
  handle(plugin: string, name: string, handler: ToolHandler): Dispose {
    if (typeof handler !== 'function') throw new TypeError('a tool handler is a function');
    const key = `${plugin}/${name}`;
    this.#handlers.set(key, handler);
    return () => {
      if (this.#handlers.get(key) === handler) this.#handlers.delete(key);
    };
  }

  /** Sets the declared tools of the enabled plugins and registers them where they changed. */
  setDeclared(tools: ClientTool[], connections: readonly ToolConnection[]): void {
    this.#declared = tools;
    for (const c of connections) void this.register(c);
  }

  /** Registers the declared tools on a connection (after it connects, or when they change). */
  async register(c: ToolConnection, force = false): Promise<void> {
    if (!c.ready) return;
    const last = this.#registered.get(c.id);
    if (!force && last && same(last, this.#declared)) return;
    const tools = this.#declared;
    this.#registered.set(c.id, tools);
    try {
      await c.call('tool.client.register', { tools });
    } catch {
      // Lost with the connection; the next connect registers again.
      this.#registered.delete(c.id);
    }
  }

  /** A connection connected (again): the core knows nothing of it yet. */
  connected(c: ToolConnection): void {
    this.#registered.delete(c.id);
    void this.register(c, true);
    if (this.#focus?.connection === c.id) c.notify('client.focus', { thread: this.#focus.thread });
  }

  /** The active tab now shows `thread` (or no thread). */
  focus(thread: { connection: string; thread: string } | undefined, connections: readonly ToolConnection[]): void {
    if (thread?.connection === this.#focus?.connection && thread?.thread === this.#focus?.thread) return;
    this.#focus = thread;
    if (!thread) return;
    const c = connections.find((x) => x.id === thread.connection);
    if (c?.ready) c.notify('client.focus', { thread: thread.thread });
  }

  /** Serves a `tool.client.call` and answers it. */
  async call(c: ToolConnection, params: ToolClientCallParams): Promise<void> {
    const key = `${c.id}/${params.id}`;
    const declared = this.#declared.some((t) => t.plugin === params.plugin && t.name === params.tool);
    const handler = declared ? this.#handlers.get(`${params.plugin}/${params.tool}`) : undefined;
    if (!handler) {
      await c.call('tool.client.result', { id: params.id, error: `\`${params.plugin}\` tool \`${params.tool}\` is not available in this window` }).catch(() => {});
      return;
    }
    const abort = new AbortController();
    this.#calls.set(key, abort);
    let answer: ToolClientResultParams;
    try {
      const value = await handler(params.input, {
        thread: { connection: c.id, workspace: params.workspace, thread: params.thread },
        workspace: params.workspace,
        signal: abort.signal,
      });
      answer = { id: params.id, content: toContent(value) };
    } catch (e) {
      answer = { id: params.id, error: e instanceof Error ? e.message : String(e) };
    } finally {
      this.#calls.delete(key);
    }
    // A cancelled call is forgotten by the core; answering it would only fail.
    if (abort.signal.aborted) return;
    await c.call('tool.client.result', answer).catch(() => {});
  }

  /** The core cancelled a call (its turn ended or it timed out). */
  cancel(c: ToolConnection, id: string): void {
    const key = `${c.id}/${id}`;
    this.#calls.get(key)?.abort(new Error('the call was cancelled'));
    this.#calls.delete(key);
  }

  /** A connection went away: its calls are void. */
  disconnected(c: ToolConnection): void {
    this.#registered.delete(c.id);
    for (const [key, abort] of this.#calls) {
      if (key.startsWith(`${c.id}/`)) {
        abort.abort(new Error('the connection closed'));
        this.#calls.delete(key);
      }
    }
  }
}
