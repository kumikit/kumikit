<!-- The programs a core plugin may start (`permissions.spawn`) and where its core finds
     them (03-kernel, Processes; ADR 0043). A program the core cannot find gets a path the
     user types; `plugin.programs.set` checks that the file is named after the program. -->
<script lang="ts">
  import type { PluginProgramsResult, ProgramInfo } from '@kumikit/protocol';
  import { isComposing } from '@kumikit/ui-sdk';
  import type { CoreConnection } from '../connections/connection.svelte';

  let { connection, plugin, notify }: { connection: CoreConnection; plugin: string; notify: (m: string) => void } = $props();

  let result = $state.raw<PluginProgramsResult | undefined>();
  let drafts = $state<Record<string, string>>({});
  let busy = $state(false);
  let failed = $state<string | undefined>();
  const uid = Math.random().toString(36).slice(2, 8);
  const missing = $derived(result?.programs.filter((p) => p.error !== undefined) ?? []);

  const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

  function show(r: PluginProgramsResult) {
    result = r;
    drafts = Object.fromEntries(r.programs.map((p) => [p.name, p.path ?? '']));
  }

  $effect(() => {
    const p = plugin;
    void connection
      .call('plugin.programs', { plugin: p })
      .then(show)
      .catch((e: unknown) => notify(`Cannot read where the programs are: ${message(e)}`));
  });

  async function save(p: ProgramInfo, path: string | undefined) {
    busy = true;
    failed = undefined;
    try {
      const trimmed = path?.trim();
      show(
        await connection.call(
          'plugin.programs.set',
          trimmed ? { plugin, program: p.name, path: trimmed } : { plugin, program: p.name },
        ),
      );
    } catch (e) {
      failed = `${p.name}: ${message(e)}`;
    } finally {
      busy = false;
    }
  }

  function onKey(e: KeyboardEvent, p: ProgramInfo) {
    if (!isComposing(e) && e.key === 'Enter') {
      e.preventDefault();
      void save(p, drafts[p.name]);
    }
  }
</script>

{#if result && result.programs.length > 0}
  {#if missing.length > 0}
    <p class="problem" role="alert">
      {missing.map((p) => `\`${p.name}\``).join(', ')} not found on {connection.label}. Set where {missing.length === 1 ? 'it is' : 'they are'} under Programs.
    </p>
  {/if}
  <details class="more programs" open={missing.length > 0}>
    <summary>Programs</summary>
    <ul class="list" aria-label="Programs">
      {#each result.programs as p (p.name)}
        <li>
          <div class="row">
            <code>{p.name}</code>
            {#if p.resolved}
              <span class="found" title={p.resolved}>{p.path ? 'set to' : 'found at'} {p.resolved}</span>
            {:else}
              <span class="missing">{p.error ?? 'not found'}</span>
            {/if}
          </div>
          <div class="row">
            <label class="path" for="kk-prog-{uid}-{p.name}">Path</label>
            <input
              id="kk-prog-{uid}-{p.name}"
              class="kk-input"
              type="text"
              spellcheck="false"
              autocomplete="off"
              placeholder={`Full path to ${p.name} on ${connection.label}`}
              bind:value={drafts[p.name]}
              onkeydown={(e) => onKey(e, p)}
            />
            <button type="button" class="kk-button" disabled={busy || (drafts[p.name] ?? '').trim() === (p.path ?? '')} onclick={() => save(p, drafts[p.name])}>Save</button>
            {#if p.path}
              <button type="button" class="kk-button" disabled={busy} onclick={() => save(p, undefined)}>Use PATH</button>
            {/if}
          </div>
        </li>
      {/each}
    </ul>
    {#if failed}<p class="problem" role="alert">{failed}</p>{/if}
    <p class="hint">Searched on: <span class="search">{result.searchPath || '(empty PATH)'}</span></p>
  </details>
{/if}

<style>
  .programs summary {
    cursor: pointer;
    font-size: var(--kk-font-size-small, small);
    color: var(--kk-text-secondary, CanvasText);
  }
  .programs[open] summary {
    margin-bottom: 8px;
  }
  .list {
    margin: 0;
    padding: 0;
    list-style: none;
    display: grid;
    gap: 10px;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .row + .row {
    margin-top: 4px;
  }
  .row input {
    flex: 1;
    min-width: 0;
    font-family: var(--kk-font-mono, monospace);
  }
  code {
    font-family: var(--kk-font-mono, monospace);
    font-size: var(--kk-font-size-small, small);
  }
  .found,
  .missing,
  .path,
  .hint {
    font-size: var(--kk-font-size-small, small);
    overflow-wrap: anywhere;
  }
  .found,
  .path,
  .hint {
    color: var(--kk-text-muted, GrayText);
  }
  .missing,
  .problem {
    color: var(--kk-state-danger, CanvasText);
  }
  .problem {
    margin: 0;
    font-size: var(--kk-font-size-small, small);
  }
  .hint {
    margin: 8px 0 0;
  }
  .search {
    font-family: var(--kk-font-mono, monospace);
  }
</style>
