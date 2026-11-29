<script lang="ts">
  import type { PanelContext } from '@kumikit/ui-sdk/panel';
  import { onMount } from 'svelte';

  interface FileEntry {
    path: string;
    name: string;
    kind: string;
    size: number;
  }

  let { ctx }: { ctx: PanelContext } = $props();
  let entries = $state<FileEntry[]>([]);
  let error = $state<string | undefined>();

  async function refresh() {
    try {
      const res = (await ctx.connection.call('yourname.files/list', { path: '' })) as { entries: FileEntry[] };
      entries = res.entries;
      error = undefined;
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
  }

  onMount(() => {
    let stop: (() => void) | undefined;
    void (async () => {
      await refresh();
      const ws = ctx.address?.workspace;
      if (!ws) return;
      await ctx.connection.call('yourname.files/watch', {});
      stop = await ctx.connection.subscribe(`plugin:yourname.files/changes/${ws}`, 0, () => {
        void refresh();
      });
    })();
    return () => stop?.();
  });
</script>

<main class="files">
  {#if error}
    <p class="err">{error}</p>
  {:else if entries.length === 0}
    <p class="muted">No files.</p>
  {:else}
    <ul>
      {#each entries as e (e.path)}
        <li><span class="kind">{e.kind}</span> {e.name}</li>
      {/each}
    </ul>
  {/if}
</main>

<style>
  :global(body) {
    margin: 0;
    background: var(--kk-surface-panel, Canvas);
    color: var(--kk-text-primary, CanvasText);
    font: var(--kk-font-size-body, 13px) var(--kk-font-ui, sans-serif);
  }
  .files {
    padding: 8px;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 4px;
  }
  .kind,
  .muted {
    color: var(--kk-text-muted, GrayText);
    font-size: var(--kk-font-size-small, 12px);
  }
  .err {
    color: var(--kk-state-danger, CanvasText);
  }
</style>
