/**
 * Core updates per connection (02-protocol, Core updates; ADR 0053): any core that lists
 * the `updates` capability checks its own signed release channel (`core.update.check`), and
 * a local or SSH connection installs it (`core.update.apply`). The core then restarts into
 * the new binary and the connection reconnects on its own.
 */
import type { CoreUpdateCheckResult, CoreUpdatePhase, CoreUpdateProgressParams } from '@kumikit/protocol';

import type { CoreConnection } from '../connections/connection.svelte';
import { asConnectError } from '../platform/index';

export type CoreUpdateState =
  | 'idle'
  | 'checking'
  | 'up_to_date'
  | 'available'
  | 'applying'
  | 'restarting'
  | 'updated'
  | 'error';

/** What the progress phases say, for the UI. */
export const PHASE_TEXT: Record<CoreUpdatePhase, string> = {
  downloading: 'Downloading and verifying…',
  installing: 'Installing…',
  restarting: 'Restarting the core…',
  failed: 'The update failed',
};

/** One connection's core update. */
export class CoreUpdate {
  readonly connection: CoreConnection;
  #state = $state<CoreUpdateState>('idle');
  check = $state.raw<CoreUpdateCheckResult | undefined>(undefined);
  error = $state<string | undefined>(undefined);
  /** The version `apply` installed, until the core reconnects running it. */
  #installing = $state<string | undefined>(undefined);

  constructor(connection: CoreConnection) {
    this.connection = connection;
  }

  /** Whether this core updates itself (`updates` in `core.hello`). */
  get supported(): boolean {
    return this.connection.hello?.capabilities.includes('updates') ?? false;
  }

  /** The state, moving to `updated` once the core is back on the installed version. */
  get state(): CoreUpdateState {
    if (
      (this.#state === 'restarting' || this.#state === 'applying') &&
      this.#installing &&
      this.connection.ready &&
      this.connection.hello?.core.version === this.#installing
    ) {
      return 'updated';
    }
    return this.#state;
  }

  /** The latest progress the core sent, while an update runs. */
  get progress(): CoreUpdateProgressParams | undefined {
    return this.connection.updateProgress;
  }

  async checkNow(): Promise<CoreUpdateCheckResult | undefined> {
    if (!this.supported || this.#state === 'checking' || this.#state === 'applying') return undefined;
    this.#state = 'checking';
    this.error = undefined;
    try {
      const res = await this.connection.call('core.update.check', {});
      this.check = res;
      this.#state = res.updateAvailable ? 'available' : 'up_to_date';
      return res;
    } catch (e) {
      this.error = asConnectError(e).message;
      this.#state = 'error';
      return undefined;
    }
  }

  /**
   * Installs the release last checked. The core refuses while agents are working
   * (`ifIdle`), and on connections that cannot replace its binary (`canApply`).
   */
  async apply(): Promise<boolean> {
    const check = this.check;
    if (!check?.updateAvailable || !check.canApply || this.#state === 'applying') return false;
    this.#state = 'applying';
    this.error = undefined;
    this.#installing = check.latestVersion;
    try {
      await this.connection.call('core.update.apply', { version: check.latestVersion, channel: check.channel });
      this.#state = 'restarting';
      return true;
    } catch (e) {
      const err = asConnectError(e);
      this.error = err.message;
      this.#installing = undefined;
      this.#state = err.code === 'conflict' ? 'available' : 'error';
      return false;
    }
  }
}

/** The core updates of every connection, created on first use. */
export class CoreUpdates {
  #byConnection = new Map<CoreConnection, CoreUpdate>();

  for(connection: CoreConnection): CoreUpdate {
    let u = this.#byConnection.get(connection);
    if (!u) {
      u = new CoreUpdate(connection);
      this.#byConnection.set(connection, u);
    }
    return u;
  }
}
