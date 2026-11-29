/**
 * Where plugins contribute (07-ui-plugins, Slots). A contribution that throws is shown
 * as an error placeholder; after 3 failures in a session its plugin is disabled.
 */
import { PLACEMENTS, type Placement, type Slot, type SlotContributions } from '@kumikit/ui-sdk';

/** Failures in one session after which a plugin is disabled. */
export const MAX_FAILURES = 3;

export interface Entry<S extends Slot = Slot> {
  plugin: string;
  /** The slot it was registered in: its default place. */
  slot: S;
  contribution: SlotContributions[S];
}

/** `<plugin>/<id>`: how placements and inspector tabs name a contribution. */
export function entryKey(e: Entry): string {
  const id = (e.contribution as { id?: unknown }).id;
  return `${e.plugin}/${typeof id === 'string' ? id : ''}`;
}

/** The places a contribution may go: its `placements` that are placeable slots, always
 * starting with its default slot. Empty when it cannot move. */
export function placementsOf(e: Entry): Placement[] {
  if (!(PLACEMENTS as readonly Slot[]).includes(e.slot)) return [];
  const raw = (e.contribution as { placements?: unknown }).placements;
  if (!Array.isArray(raw)) return [];
  const list = PLACEMENTS.filter((p) => raw.includes(p));
  if (!list.includes(e.slot as Placement)) return [];
  const rest = list.filter((p) => p !== e.slot);
  return rest.length > 0 ? [e.slot as Placement, ...rest] : [];
}

export class SlotRegistry {
  entries = $state.raw<Entry[]>([]);
  failures = $state.raw<Record<string, number>>({});

  /** `chosen(key)` is where the user moved a contribution, if anywhere. */
  constructor(
    private readonly onDisable: (plugin: string, reason: string) => void = () => {},
    private readonly chosen: (key: string) => Slot | undefined = () => undefined,
  ) {}

  /** Where a contribution is now: the user's choice among its placements, else its slot. */
  placeOf(e: Entry): Slot {
    const places = placementsOf(e);
    if (places.length === 0) return e.slot;
    const c = this.chosen(entryKey(e));
    return c !== undefined && (places as Slot[]).includes(c) ? c : e.slot;
  }

  register<S extends Slot>(plugin: string, slot: S, contribution: SlotContributions[S]): () => void {
    const entry = { plugin, slot, contribution } as Entry;
    this.entries = [...this.entries, entry];
    return () => {
      this.entries = this.entries.filter((e) => e !== entry);
    };
  }

  /** Contributions placed in a slot now, in registration order (a moved contribution is
   * listed where it was moved to, with its contribution as registered). */
  in<S extends Slot>(slot: S): Entry<S>[] {
    return this.entries.filter((e) => this.placeOf(e) === slot) as Entry<S>[];
  }

  /** The `transcript.renderer` for an item kind, among the plugins `allow` lets through:
   * an exact match first, then the `plugin.event` fallback for plugin kinds. */
  renderer(kind: string, allow: (plugin: string) => boolean = () => true): Entry<'transcript.renderer'> | undefined {
    const all = this.in('transcript.renderer').filter((e) => allow(e.plugin));
    return (
      all.find((e) => e.contribution.kind === kind) ??
      (kind.startsWith('plugin.event:') ? all.find((e) => e.contribution.kind === 'plugin.event') : undefined)
    );
  }

  removePlugin(plugin: string): void {
    this.entries = this.entries.filter((e) => e.plugin !== plugin);
  }

  /** Records a failure; returns whether the plugin was disabled because of it. */
  fail(plugin: string, error: unknown): boolean {
    const n = (this.failures[plugin] ?? 0) + 1;
    this.failures = { ...this.failures, [plugin]: n };
    console.warn(`kumikit: plugin ${plugin} failed`, error);
    if (n >= MAX_FAILURES) {
      this.removePlugin(plugin);
      this.onDisable(plugin, String(error instanceof Error ? error.message : error));
      return true;
    }
    return false;
  }
}
