/**
 * The usage data of one connection, shared by every meter and dialog on it: the core's
 * providers, their latest plan limits (from `contract:kumikit.usage@1/limits`), and a
 * counter that moves when a turn adds usage (`usage.recorded`).
 */
import type { EventNotification, InstalledPlugin, ProviderInfo, ProviderLimits } from '@kumikit/protocol';
import type { Connection } from '@kumikit/ui-sdk';

const USAGE_CONTRACT = 'kumikit.usage@1';
const LIMITS_TOPIC = `contract:${USAGE_CONTRACT}/limits`;

function isSnapshot(v: unknown): v is ProviderLimits {
  return typeof v === 'object' && v !== null && typeof (v as { provider?: unknown }).provider === 'string';
}

export class UsageStore {
  providers = $state<ProviderInfo[]>([]);
  limits = $state<Record<string, ProviderLimits>>({});
  /** Moves when a turn on this core adds usage, so open views refetch statistics. */
  version = $state(0);
  /** Providers whose refresh is running. */
  refreshing = $state<Record<string, boolean>>({});
  /** Enabled plugin id providing `kumikit.usage@1/refresh`, discovered from `plugin.list`. */
  #refresher = $state<string | undefined>(undefined);
  /** Enabled plugin ids providing `kumikit.usage@1/read-limits`, discovered from `plugin.list`. */
  #readers = $state<Set<string>>(new Set());
  #loadedPlugins = $state(false);
  readonly connection: Connection;
  #stopLimits: (() => void) | undefined;
  #stopUsage: (() => void) | undefined;
  #loading: Promise<void> | undefined;

  constructor(connection: Connection) {
    this.connection = connection;
  }

  start(): void {
    this.#stopLimits = this.connection.subscribe(LIMITS_TOPIC, 0, (e: EventNotification) => {
      if (e.kind !== 'bus.message') return;
      const raw = e.data.data;
      if (!isSnapshot(raw)) return;
      const snap: ProviderLimits = raw.observed ? raw : e.time ? { ...raw, observed: e.time } : raw;
      this.limits = { ...this.limits, [snap.provider]: newer(snap, this.limits[snap.provider]) };
    });
    this.#stopUsage = this.connection.subscribe('usage', 0, (e: EventNotification) => {
      if (e.kind === 'usage.recorded') {
        this.version += 1;
      } else if (e.kind === 'usage.limits') {
        // C3: remove — fallback for cores/providers emitting only on the legacy `usage` topic.
        this.limits = { ...this.limits, [e.data.provider]: newer(e.data, this.limits[e.data.provider]) };
      }
    });
  }

  stop(): void {
    this.#stopLimits?.();
    this.#stopLimits = undefined;
    this.#stopUsage?.();
    this.#stopUsage = undefined;
  }

  /** Whether `provider` can read its plan limits on demand via `kumikit.usage@1/read-limits`. */
  canReadLimits(provider: ProviderInfo): boolean {
    if (this.#loadedPlugins) {
      if (this.#readers.has(provider.plugin)) return true;
      if (provider.backend && this.#readers.has(provider.backend)) return true;
      return false;
    }
    return provider.readsLimits === true;
  }

  /** Reads the providers and discovers `kumikit.usage@1` providers; concurrent calls share one read. */
  load(): Promise<void> {
    this.#loading ??= (async () => {
      try {
        const [list, plugins] = await Promise.all([
          this.connection.call('provider.list', {}),
          this.connection.call('plugin.list', {}).catch(() => ({ plugins: [] as InstalledPlugin[] })),
        ]);
        this.providers = list.providers;
        const readers = new Set<string>();
        let refresher: string | undefined;
        for (const p of plugins.plugins) {
          if (p.state !== 'enabled') continue;
          const entry = p.contracts?.provides.find((c) => c.id === USAGE_CONTRACT);
          if (!entry) continue;
          if (entry.methods?.includes('read-limits')) readers.add(p.id);
          if (!refresher && entry.methods?.includes('refresh')) refresher = p.id;
        }
        this.#readers = readers;
        this.#refresher = refresher;
        this.#loadedPlugins = plugins.plugins.length > 0;
      } finally {
        this.#loading = undefined;
      }
    })();
    return this.#loading;
  }

  /** Asks the provider to read its plan limits now via `kumikit.usage@1/refresh`. */
  async refresh(provider: string): Promise<void> {
    this.refreshing = { ...this.refreshing, [provider]: true };
    try {
      let got: ProviderLimits;
      if (this.#refresher) {
        got = await this.connection.call<ProviderLimits>(`${this.#refresher}/${USAGE_CONTRACT}/refresh`, {
          provider,
        });
      } else {
        // C3: remove — fallback when talking to an older core without `kumikit.usage`.
        got = await this.connection.call('usage.refresh', { provider });
      }
      this.limits = { ...this.limits, [provider]: newer(got, this.limits[provider]) };
    } finally {
      const { [provider]: _, ...rest } = this.refreshing;
      this.refreshing = rest;
    }
  }
}

/** The later of two snapshots of one provider, by when they were taken. */
export function newer(a: ProviderLimits, b: ProviderLimits | undefined): ProviderLimits {
  if (!b?.observed) return a;
  if (!a.observed) return b;
  return Date.parse(b.observed) > Date.parse(a.observed) ? b : a;
}

const stores = new Map<string, { store: UsageStore; users: number }>();

/** The store of `connection`, started on first use; call the returned function when
 * done with it. */
export function acquire(connection: Connection): [UsageStore, () => void] {
  let entry = stores.get(connection.id);
  if (!entry) {
    const store = new UsageStore(connection);
    store.start();
    entry = { store, users: 0 };
    stores.set(connection.id, entry);
  }
  entry.users += 1;
  const held = entry;
  let released = false;
  return [
    held.store,
    () => {
      if (released) return;
      released = true;
      held.users -= 1;
      if (held.users === 0) {
        held.store.stop();
        stores.delete(connection.id);
      }
    },
  ];
}
