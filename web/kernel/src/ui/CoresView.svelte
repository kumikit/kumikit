<!--
  Cores inside the overlay sheet (06-client, Multiple cores): the cores this window knows,
  their state, adding one by address and pairing code (the fingerprint shown for the user
  to compare before the code is sent) or by SSH destination, and removing one.
-->
<script module lang="ts">
  const statusText: Record<string, string> = {
    ready: 'Connected',
    connecting: 'Connecting…',
    reconnecting: 'Reconnecting…',
    mismatch: 'Different version',
    unauthorized: 'Needs pairing',
    certificate_changed: 'Certificate changed',
  };
  const kindText: Record<string, string> = {
    local: 'This computer',
    tls: 'Paired over the network',
    ssh: 'Through SSH',
    wsl: 'Through WSL',
    core: 'The core serving this page',
  };
  const statusTone = (s: string): 'ok' | 'warn' | 'err' => (s === 'ready' ? 'ok' : s === 'connecting' || s === 'reconnecting' ? 'warn' : 'err');
</script>

<script lang="ts">
  import { isComposing } from '@kumikit/ui-sdk';
  import type { Kernel } from '../app.svelte';
  import type { CoreConnection } from '../connections/connection.svelte';
  import { asConnectError, type SshProbeResult } from '../platform/index';
  import { PHASE_TEXT } from '../updates/core-updates.svelte';
  import { trapFocus } from './dialog';

  let { kernel }: { kernel: Kernel } = $props();

  type Mode = 'none' | 'pair' | 'ssh' | 'wsl';
  const profiles = $derived(kernel.platform.profiles);
  const wslSupported = $derived(Boolean(profiles.addWsl));
  let mode = $state<Mode>('none');
  let label = $state('');
  let address = $state('');
  let code = $state('');
  let destination = $state('');
  let distros = $state.raw<string[]>([]);
  let loadingDistros = $state(false);
  let command = $state('');
  let remoteAutoSync = $state(false);
  /** Remote SSH/WSL probe shown when `kumikit` is missing or mismatched during Add. */
  let remoteProbe = $state.raw<SshProbeResult | undefined>(undefined);
  let syncingCore = $state<string | undefined>(undefined);
  /** The fingerprint the core showed, waiting for the user to confirm it. */
  let fingerprint = $state<string | undefined>();
  let busy = $state(false);
  let problem = $state<string | undefined>();
  let removing = $state.raw<CoreConnection | undefined>();

  /** The local core's version: `kumikit remote install` installs the local core's release
   * on SSH hosts (the desktop has a version of its own, ADR 0053). */
  const localCoreVersion = $derived(kernel.connections.find((c) => c.kind === 'local')?.hello?.core.version);

  /** A connection id from a label: lowercase letters, digits and dashes, unique here. */
  function nameFor(text: string): string {
    const base = text.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 28) || 'core';
    const taken = new Set(kernel.connections.map((c) => c.id));
    let name = base === 'local' ? 'local-2' : base;
    for (let i = 2; taken.has(name); i++) name = `${base}-${i}`;
    return name;
  }

  function reset(next: Mode = 'none') {
    mode = next;
    label = address = code = destination = command = '';
    remoteAutoSync = false;
    remoteProbe = fingerprint = problem = undefined;
    loadingDistros = false;
  }

  async function refreshWslDistros() {
    if (!profiles.listWslDistros) return;
    loadingDistros = true;
    problem = undefined;
    try {
      const list = await profiles.listWslDistros();
      distros = list;
      if (!destination.trim() && list[0]) destination = list[0];
    } catch (err) {
      distros = [];
      problem = `Could not list WSL distributions: ${asConnectError(err).message}`;
    }
    loadingDistros = false;
  }

  async function runBusy(fn: () => Promise<void>) {
    if (busy) return;
    busy = true;
    problem = undefined;
    try {
      await fn();
    } catch (err) {
      problem = asConnectError(err).message;
    }
    busy = false;
  }

  const check = (e: Event) => {
    e.preventDefault();
    void runBusy(async () => {
      fingerprint = await profiles.probe(address.trim());
    });
  };

  function finishAdd(info: Awaited<ReturnType<typeof saveRemote>>, msg: string) {
    kernel.addedCore(info);
    kernel.notify(msg, 'success');
    reset();
  }

  const pair = () => {
    if (!fingerprint) return;
    void runBusy(async () => {
      const text = label.trim() || address.trim();
      try {
        const info = await profiles.pair({ name: nameFor(text), label: text, address: address.trim(), fingerprint: fingerprint!, code: code.trim() });
        finishAdd(info, `Paired with ${info.label}`);
      } catch (err) {
        const e = asConnectError(err);
        if (e.code === 'certificate_changed') fingerprint = undefined;
        throw new Error(e.code === 'unauthorized' ? 'Wrong, used or expired code. Run `kumikit pair` again.' : e.message);
      }
    });
  };

  function saveRemote(isWsl: boolean, target: string, cmd?: string) {
    const text = label.trim() || target;
    const base = { name: nameFor(text), label: text, ...(cmd ? { command: cmd } : {}), autoSync: remoteAutoSync };
    return isWsl ? profiles.addWsl!({ ...base, distro: target }) : profiles.addSsh({ ...base, destination: target });
  }

  const addRemote = (e: Event) => {
    e.preventDefault();
    const target = destination.trim();
    const isWsl = mode === 'wsl';
    if (!target || (isWsl && !profiles.addWsl)) return;
    remoteProbe = undefined;
    void runBusy(async () => {
      try {
        const info = await saveRemote(isWsl, target, command.trim() || undefined);
        finishAdd(info, `Added ${info.label}`);
      } catch (err) {
        problem = asConnectError(err).message;
        try {
          const p = isWsl ? await profiles.probeWsl?.({ distro: target }) : await profiles.probeSsh?.({ destination: target });
          if (p?.supported && (p.status === 'missing' || p.status === 'mismatch')) remoteProbe = p;
        } catch {
          // Keep the original connection error.
        }
      }
    });
  };

  const installAndAddRemote = () => {
    const target = destination.trim();
    const isWsl = mode === 'wsl';
    const syncFn = syncFor(mode);
    if (!syncFn || !target || (isWsl && !profiles.addWsl)) return;
    void runBusy(async () => {
      const cmd = command.trim() || undefined;
      const synced = await syncFn({ ...(isWsl ? { distro: target } : { destination: target }), ...(cmd ? { command: cmd } : {}), ifIdle: true });
      const info = await saveRemote(isWsl, target, cmd ?? '$HOME/.local/bin/kumikit bridge --start');
      finishAdd(info, `Installed Kumikit ${synced.installedVersion} on ${info.label}`);
    });
  };

  const syncFor = (kind: string) => (kind === 'wsl' ? profiles.syncWsl : kind === 'ssh' ? profiles.syncSsh : undefined);
  const canAutoSync = (kind: string) => Boolean(kind === 'wsl' ? profiles.updateWsl : kind === 'ssh' ? profiles.updateSsh : undefined);

  function promptSyncRemote(c: CoreConnection) {
    const syncFn = syncFor(c.kind);
    if (!syncFn || syncingCore) return;
    kernel.dialog = {
      kind: 'confirm',
      title: `Install matching Kumikit on ${c.label}?`,
      message: `Downloads Kumikit core v${localCoreVersion ?? 'current'} locally, verifies its signature, installs it into ~/.local/bin/kumikit, and restarts the core when idle.`,
      confirmLabel: 'Download & install',
      tone: 'primary',
      onConfirm: async () => {
        syncingCore = c.id;
        try {
          const res = await syncFn({ profile: c.id, ifIdle: true });
          kernel.notify(`Installed Kumikit ${res.installedVersion} on ${c.label}`, 'success');
          c.reconnectNow();
        } catch (err) {
          kernel.notify(`Sync failed: ${asConnectError(err).message}`, 'danger');
        } finally {
          syncingCore = undefined;
        }
      },
    };
  }

  /** Moves focus into a form when it appears, so keyboard users land on its first field. */
  function focusFirst(node: HTMLElement) {
    node.querySelector<HTMLElement>('[data-autofocus], input, button')?.focus();
  }
</script>

<div class="cores">
  <section class="group" aria-labelledby="kk-connected-cores">
    <div class="head">
      <div class="head-title">
        <h2 id="kk-connected-cores">Connected cores</h2>
        <span class="meta-chip">{kernel.connections.length}</span>
      </div>
    </div>
    <ul class="list" aria-label="Cores">
      {#each kernel.connections as c (c.id)}
        {@const tone = statusTone(c.status)}
        {@const canReconnect = c.status !== 'ready' && c.status !== 'unauthorized'}
        {@const canRemove = profiles.editable && c.id !== kernel.platform.home}
        {@const canSyncRemote = Boolean(syncFor(c.kind)) && (c.status === 'mismatch' || c.status === 'reconnecting')}
        {@const canEditAutoSync = canAutoSync(c.kind)}
        {@const update = kernel.coreUpdates.for(c)}
        <li class="card" data-core={c.id}>
          <div class="card-top">
            <div class="title-col">
              <strong>{c.label}</strong>
              <span class="sub-id">{kindText[c.kind] ?? c.kind}{#if c.hello} · {c.hello.core.name}, Kumikit {c.hello.core.version}{/if}</span>
            </div>
            <span class="badge {tone}">
              <span class="badge-dot {tone}" aria-hidden="true"></span>
              {statusText[c.status] ?? c.status}
            </span>
          </div>
          {#if c.error && c.status !== 'ready'}<p class="problem">{c.error}</p>{/if}
          {#if canEditAutoSync}
            <label class="inline-check">
              <input
                type="checkbox"
                checked={c.autoSync}
                onchange={(e) => void kernel.setCoreAutoSync(c.id, (e.currentTarget as HTMLInputElement).checked)}
              />
              <span>Auto-sync matching Kumikit version</span>
            </label>
          {/if}
          {#if c.ready && update.supported}
            <div class="core-update" role="status" aria-label="Core update of {c.label}">
              {#if update.state === 'checking'}
                <span class="kk-muted">Checking for a core update…</span>
              {:else if update.state === 'up_to_date' && update.check}
                <span class="kk-muted">Kumikit {update.check.currentVersion} is the latest {update.check.channel} release.</span>
              {:else if update.state === 'available' && update.check}
                <span>Core update available: Kumikit {update.check.latestVersion}</span>
                {#if !update.check.canApply && update.check.reason}<span class="kk-muted">{update.check.reason}</span>{/if}
              {:else if update.state === 'applying' || update.state === 'restarting'}
                <span>{update.progress ? PHASE_TEXT[update.progress.phase] : 'Installing…'}</span>
              {:else if update.state === 'updated'}
                <span>Updated to Kumikit {c.hello?.core.version}.</span>
              {/if}
              {#if update.error}<span class="problem">{update.error}</span>{/if}
              <div class="actions start">
                {#if update.state === 'available' && update.check?.canApply}
                  <button type="button" class="kk-button primary" onclick={() => void update.apply()}>
                    Update core to {update.check.latestVersion}
                  </button>
                {:else if update.state !== 'applying' && update.state !== 'restarting'}
                  <button
                    type="button"
                    class="kk-button"
                    disabled={update.state === 'checking'}
                    onclick={() => void update.checkNow()}>Check for core update</button>
                {/if}
              </div>
            </div>
          {/if}
          {#if canReconnect || canSyncRemote || canRemove}
            <div class="actions">
              {#if canSyncRemote}
                <button
                  type="button"
                  class="kk-button primary"
                  disabled={syncingCore === c.id}
                  onclick={() => promptSyncRemote(c)}
                >
                  {syncingCore === c.id ? 'Installing…' : 'Install matching version…'}
                </button>
              {/if}
              {#if canReconnect}
                <button type="button" class="kk-button" onclick={() => c.reconnectNow()}>Reconnect now</button>
              {/if}
              {#if canRemove}
                <button type="button" class="kk-button danger" onclick={() => (removing = c)}>Remove…</button>
              {/if}
            </div>
          {/if}
        </li>
      {/each}
    </ul>
  </section>

  {#if profiles.editable}
    <section class="group" aria-labelledby="kk-add-core">
      <div class="head"><h2 id="kk-add-core">Add a core</h2></div>
      <div class="add-card">
        {#if mode === 'none'}
          <p class="note kk-muted">Run <code>kumikit serve --listen &lt;address&gt;</code> and <code>kumikit pair</code> for a code, or connect through SSH{wslSupported ? ' or WSL' : ''}.</p>
          <div class="actions start">
            <button type="button" class="kk-button primary" onclick={() => reset('pair')}>With a pairing code…</button>
            <button type="button" class="kk-button" onclick={() => reset('ssh')}>Through SSH…</button>
            {#if wslSupported}
              <button type="button" class="kk-button" onclick={() => { reset('wsl'); void refreshWslDistros(); }}>Through WSL…</button>
            {/if}
          </div>
        {:else if mode === 'pair'}
          {#if !fingerprint}
            <form onsubmit={check} aria-label="Pair with a core" use:focusFirst>
              <label>
                <span>Address <span class="kk-muted">(host:port or <code>kumikit pair</code> URL)</span></span>
                <input class="kk-input" bind:value={address} required data-autofocus autocomplete="off" spellcheck="false" />
              </label>
              <label>
                <span>Pairing code</span>
                <input class="kk-input" bind:value={code} required autocomplete="off" spellcheck="false" />
              </label>
              <label>
                <span>Name <span class="kk-muted">(optional)</span></span>
                <input class="kk-input" bind:value={label} placeholder={address} />
              </label>
              {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
              <div class="actions">
                <button type="button" class="kk-button" onclick={() => reset()}>Cancel</button>
                <button type="submit" class="kk-button primary" disabled={busy}>Check the core</button>
              </div>
            </form>
          {:else}
            <div class="confirm" role="group" aria-labelledby="kk-fingerprint-title" use:focusFirst>
              <h3 id="kk-fingerprint-title">Is this the core's fingerprint?</h3>
              <p class="note kk-muted">Compare with what <code>kumikit pair</code> printed. If they differ, cancel.</p>
              <p class="fingerprint" data-fingerprint>{fingerprint}</p>
              {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
              <div class="actions">
                <button type="button" class="kk-button" onclick={() => reset()}>Cancel</button>
                <button type="button" class="kk-button primary" disabled={busy} onclick={pair}>It matches: pair</button>
              </div>
            </div>
          {/if}
        {:else}
          {@const isWsl = mode === 'wsl'}
          <form onsubmit={addRemote} aria-label={isWsl ? 'Add a core through WSL' : 'Add a core through SSH'} use:focusFirst>
            <label>
              <span>{isWsl ? 'WSL distribution' : 'SSH destination'} <span class="kk-muted">{isWsl ? '(direct stdio via wsl.exe)' : '(~/.ssh/config host or user@host)'}</span></span>
              <div class="distro-row">
                {#if isWsl && distros.length > 0}
                  <select class="kk-input" bind:value={destination} required data-autofocus disabled={loadingDistros}>
                    {#each distros as d (d)}<option value={d}>{d}</option>{/each}
                  </select>
                {:else}
                  <input
                    class="kk-input"
                    bind:value={destination}
                    placeholder={isWsl ? 'Ubuntu-24.04' : ''}
                    required
                    data-autofocus
                    autocomplete="off"
                    spellcheck="false"
                  />
                {/if}
                {#if isWsl && profiles.listWslDistros}
                  <button type="button" class="kk-button" disabled={loadingDistros || busy} onclick={() => void refreshWslDistros()}>
                    Refresh
                  </button>
                {/if}
              </div>
            </label>
            <label>
              <span>Remote command <span class="kk-muted">(optional; default <code>kumikit bridge --start</code>)</span></span>
              <input class="kk-input" bind:value={command} autocomplete="off" spellcheck="false" />
            </label>
            <label>
              <span>Name <span class="kk-muted">(optional)</span></span>
              <input class="kk-input" bind:value={label} placeholder={destination} />
            </label>
            <label class="inline-check">
              <input type="checkbox" bind:checked={remoteAutoSync} />
              <span>Automatically keep Kumikit in sync</span>
            </label>
            <p class="note kk-muted">
              {isWsl
                ? 'Connects directly via wsl.exe; no SSH server or keys needed.'
                : 'Runs ssh non-interactively: connect once in a terminal first for passwords or host keys.'}
            </p>
            {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
            {#if remoteProbe}
              <div class="sync-prompt" role="status">
                <p class="note">
                  {remoteProbe.status === 'missing'
                    ? `Kumikit is not installed on ${destination} (${remoteProbe.os} ${remoteProbe.arch}).`
                    : `${destination} has Kumikit ${remoteProbe.remoteVersion ?? 'unknown'} (${remoteProbe.os} ${remoteProbe.arch}); this app is ${remoteProbe.localVersion}.`}
                  Install the verified binary to <code>~/.local/bin/kumikit</code>?
                </p>
                <div class="actions start">
                  <button type="button" class="kk-button primary" disabled={busy} onclick={() => void installAndAddRemote()}>
                    {busy ? 'Installing…' : `Install Kumikit v${remoteProbe.localVersion} & connect`}
                  </button>
                </div>
              </div>
            {/if}
            <div class="actions">
              <button type="button" class="kk-button" onclick={() => reset()}>Cancel</button>
              <button type="submit" class="kk-button primary" disabled={busy}>Add</button>
            </div>
          </form>
        {/if}
      </div>
    </section>
  {/if}
</div>

{#if removing}
  {@const c = removing}
  <div class="scrim" role="presentation" onclick={() => (removing = undefined)}></div>
  <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="kk-remove-core" tabindex="-1" use:trapFocus onkeydown={(e) => { if (!isComposing(e) && e.key === 'Escape') { e.stopPropagation(); removing = undefined; } }}>
    <h2 id="kk-remove-core">Remove {c.label}?</h2>
    <p>This window forgets the core{#if c.kind === 'tls'} and its token, unpairing if reachable{/if}. Running agents are unaffected.</p>
    <div class="actions">
      <button type="button" class="kk-button" data-autofocus onclick={() => (removing = undefined)}>Cancel</button>
      <button type="button" class="kk-button danger" onclick={() => { const id = c.id; removing = undefined; void kernel.removeCore(id); }}>Remove</button>
    </div>
  </div>
{/if}

<style>
  .cores {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: 20px 24px 28px;
    display: flex;
    flex-direction: column;
    gap: 24px;
  }
  .group {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }
  .head-title {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  h2 {
    margin: 0;
    font-size: var(--kk-font-size-large, large);
    color: var(--kk-text-primary, CanvasText);
  }
  h3 {
    margin: 0;
    font-size: var(--kk-font-size-base, medium);
    color: var(--kk-text-primary, CanvasText);
  }
  .meta-chip {
    padding: 1px 8px;
    border: 1px solid var(--kk-border-subtle, CanvasText);
    border-radius: var(--kk-radius-large, 0);
    background: var(--kk-surface-card, Canvas);
    color: var(--kk-text-muted, GrayText);
    font-size: var(--kk-font-size-small, small);
  }
  .note {
    margin: 0;
    font-size: var(--kk-font-size-small, small);
    line-height: var(--kk-line-height-base, normal);
  }
  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(340px, 1fr));
    gap: 10px;
  }
  .card {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 12px 14px;
    border: 1px solid var(--kk-border-subtle, CanvasText);
    border-radius: var(--kk-radius-medium, 0);
    background: var(--kk-surface-card, Canvas);
  }
  .card-top {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 10px;
  }
  .title-col {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .sub-id {
    font-size: var(--kk-font-size-small, small);
    color: var(--kk-text-muted, GrayText);
    overflow-wrap: anywhere;
  }
  .badge {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 1px 8px;
    border: 1px solid var(--kk-border-subtle, CanvasText);
    border-radius: var(--kk-radius-large, 0);
    font-size: var(--kk-font-size-small, small);
    background: var(--kk-surface-raised, Canvas);
    color: var(--kk-text-secondary, CanvasText);
    white-space: nowrap;
    flex: none;
  }
  .badge.ok {
    background: var(--kk-state-success-tint, Canvas);
    color: var(--kk-text-primary, CanvasText);
  }
  .badge.warn {
    background: var(--kk-state-warning-tint, Canvas);
    color: var(--kk-text-primary, CanvasText);
  }
  .badge.err {
    background: var(--kk-state-danger-tint, Canvas);
    color: var(--kk-text-primary, CanvasText);
  }
  .badge-dot {
    width: 6px;
    height: 6px;
    border-radius: var(--kk-radius-large, 0);
    background: var(--kk-text-muted, GrayText);
  }
  .badge-dot.ok {
    background: var(--kk-state-success, Highlight);
  }
  .badge-dot.warn {
    background: var(--kk-state-warning, Highlight);
  }
  .badge-dot.err {
    background: var(--kk-state-danger, Highlight);
  }
  .add-card {
    display: flex;
    flex-direction: column;
    gap: 14px;
    padding: 16px 18px;
    border: 1px solid var(--kk-border-subtle, CanvasText);
    border-radius: var(--kk-radius-medium, 0);
    background: var(--kk-surface-card, Canvas);
  }
  form,
  .confirm {
    display: grid;
    gap: 12px;
    max-width: 560px;
  }
  label {
    display: grid;
    gap: 4px;
    font-size: var(--kk-font-size-small, small);
    color: var(--kk-text-primary, CanvasText);
  }
  .distro-row {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .distro-row .kk-input {
    flex: 1;
    min-width: 0;
  }
  .inline-check {
    display: flex;
    align-items: center;
    gap: 8px;
    cursor: pointer;
    color: var(--kk-text-secondary, CanvasText);
  }
  .core-update {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .sync-prompt {
    display: grid;
    gap: 10px;
    padding: 10px 12px;
    border: 1px solid var(--kk-border-strong, CanvasText);
    border-radius: var(--kk-radius-small, 0);
    background: var(--kk-surface-raised, Canvas);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .card .actions {
    margin-top: auto;
    padding-top: 8px;
    border-top: 1px solid var(--kk-border-subtle, CanvasText);
  }
  .actions.start {
    justify-content: flex-start;
  }
  .fingerprint {
    margin: 0;
    padding: 10px 12px;
    font-family: var(--kk-font-mono, monospace);
    font-size: var(--kk-font-size-small, small);
    background: var(--kk-surface-code, Canvas);
    border: 1px solid var(--kk-border-strong, CanvasText);
    border-radius: var(--kk-radius-small, 0);
    word-spacing: 0.4em;
    overflow-wrap: anywhere;
  }
  .problem {
    margin: 0;
    padding: 6px 10px;
    border-left: 3px solid var(--kk-state-danger, CanvasText);
    border-radius: var(--kk-radius-small, 0);
    background: var(--kk-state-danger-tint, Canvas);
    color: var(--kk-text-primary, CanvasText);
    font-size: var(--kk-font-size-small, small);
  }
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 40;
    background: var(--kk-surface-overlay, Canvas);
    opacity: var(--kk-overlay-opacity, 0.6);
  }
  .dialog {
    position: fixed;
    top: 15vh;
    left: 50%;
    z-index: 41;
    display: grid;
    gap: 12px;
    width: min(440px, 92vw);
    transform: translateX(-50%);
    padding: 18px 20px;
    border: 1px solid var(--kk-border-strong, CanvasText);
    border-radius: var(--kk-radius-large, 0);
    background: var(--kk-surface-raised, Canvas);
    box-shadow: var(--kk-shadow-overlay, none);
  }
  .dialog p {
    margin: 0;
    font-size: var(--kk-font-size-small, small);
    color: var(--kk-text-secondary, CanvasText);
  }
</style>
