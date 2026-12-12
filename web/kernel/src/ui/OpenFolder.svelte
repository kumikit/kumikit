<!-- Opening a project folder on a remote core or in the browser client: browses the
core's filesystem with `core.fs.list` and also accepts a typed path (falling back to the
typed path alone on older cores). -->
<script lang="ts">
  import type { FsDirEntry } from '@kumikit/protocol';
  import { isComposing } from '@kumikit/ui-sdk';
  import { untrack } from 'svelte';
  import type { Kernel } from '../app.svelte';
  import { RpcError } from '../rpc/client';
  import { trapFocus } from './dialog';
  import Icon from './Icon.svelte';
  import { filterEntries, pathBreadcrumbs } from './open-folder';

  let { kernel, connection }: { kernel: Kernel; connection: string } = $props();
  const conn = $derived(kernel.connectionFor(connection));

  let typedPath = $state('');
  let currentDir = $state('');
  let parentDir = $state<string | undefined>(undefined);
  let homeDir = $state<string | undefined>(undefined);
  let entries = $state<FsDirEntry[]>([]);
  let truncated = $state(false);
  let showHidden = $state(false);
  let filter = $state('');
  let loading = $state(false);
  let browseError = $state<string | undefined>(undefined);
  let browseSupported = $state(true);

  let listEl = $state<HTMLUListElement | undefined>(undefined);
  let filterEl = $state<HTMLInputElement | undefined>(undefined);
  let seq = 0;

  const targetPath = $derived(typedPath.trim() || currentDir);
  const breadcrumbs = $derived(pathBreadcrumbs(currentDir));
  const filteredEntries = $derived(filterEntries(entries, filter));

  async function load(
    dir: string | undefined,
    opts?: { fallbackHome?: boolean; clearFilter?: boolean; clearTypedOnSuccess?: boolean; hidden?: boolean },
  ): Promise<void> {
    const active = conn;
    if (!active) return;
    const id = ++seq;
    const hidden = opts?.hidden ?? showHidden;
    loading = true;
    browseError = undefined;
    try {
      const res = await active.listDirectories(dir, hidden);
      if (id !== seq) return;
      currentDir = res.path;
      parentDir = res.parent;
      if (res.home) homeDir = res.home;
      entries = res.entries;
      truncated = res.truncated;
      active.lastBrowsedDir = res.path;
      if (opts?.clearFilter !== false) filter = '';
      if (opts?.clearTypedOnSuccess) typedPath = '';
    } catch (e) {
      if (id !== seq) return;
      if (e instanceof RpcError && (e.code === 'method_not_found' || e.code === 'unsupported')) {
        browseSupported = false;
        browseError = undefined;
        return;
      }
      if (opts?.fallbackHome && dir) {
        await load(undefined, { fallbackHome: false, clearFilter: opts.clearFilter, hidden });
        return;
      }
      browseError = e instanceof Error ? e.message : String(e);
    } finally {
      if (id === seq) loading = false;
    }
  }

  $effect(() => {
    const active = conn;
    if (!active) return;
    untrack(() => {
      void load(active.lastBrowsedDir, { fallbackHome: true });
    });
  });

  function close() {
    kernel.dialog = undefined;
  }

  async function open(e: Event) {
    e.preventDefault();
    const p = targetPath;
    // Read the props before closing: the dialog unmounts with it.
    const [k, c] = [kernel, connection];
    if (!p) return;
    close();
    await k.openWorkspaceFolder(c, p);
  }

  function browseTyped() {
    const p = typedPath.trim();
    if (!p || loading) return;
    void load(p, { clearTypedOnSuccess: true });
  }

  function toggleHidden() {
    showHidden = !showHidden;
    void load(currentDir || undefined, { clearFilter: false, hidden: showHidden });
  }

  function focusRow(index: number) {
    const buttons = listEl?.querySelectorAll<HTMLButtonElement>('button[data-entry]');
    if (!buttons || buttons.length === 0) return;
    const clamped = Math.max(0, Math.min(index, buttons.length - 1));
    buttons[clamped]?.focus();
  }

  function onDialogKey(e: KeyboardEvent) {
    if (!isComposing(e) && e.key === 'Escape') close();
  }

  function onPathKey(e: KeyboardEvent) {
    if (isComposing(e) && e.key === 'Enter') e.preventDefault();
  }

  function onFilterKey(e: KeyboardEvent) {
    if (isComposing(e)) return;
    if (e.key === 'Escape' && filter) {
      e.stopPropagation();
      filter = '';
      return;
    }
    if (e.key === 'Enter') {
      e.preventDefault();
      if (filteredEntries.length === 1) {
        void load(filteredEntries[0]!.path);
      }
      return;
    }
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      focusRow(0);
    }
  }

  function onRowKey(e: KeyboardEvent, index: number) {
    if (isComposing(e)) return;
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      focusRow(index + 1);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      if (index === 0) filterEl?.focus();
      else focusRow(index - 1);
    } else if (e.key === 'Home') {
      e.preventDefault();
      focusRow(0);
    } else if (e.key === 'End') {
      e.preventDefault();
      focusRow(filteredEntries.length - 1);
    } else if (e.key === 'Backspace' && parentDir && !loading) {
      e.preventDefault();
      void load(parentDir);
    }
  }
</script>

<div class="scrim" role="presentation" onclick={close}></div>
<div
  class="dialog"
  role="dialog"
  aria-modal="true"
  aria-labelledby="kk-open-title"
  tabindex="-1"
  onkeydown={onDialogKey}
  use:trapFocus
>
  <form onsubmit={open}>
    <h2 id="kk-open-title">Open a project folder on {conn?.label ?? connection}</h2>

    <div class="path-row">
      <label class="path-field">
        <span class="path-label">Path on {conn?.hello?.core.name ?? 'that machine'}</span>
        <input
          id="kk-open-path"
          class="kk-input"
          bind:value={typedPath}
          required={!browseSupported || !currentDir}
          data-autofocus
          autocomplete="off"
          spellcheck="false"
          placeholder={currentDir || '/home/you/project'}
          onkeydown={onPathKey}
        />
      </label>
      {#if browseSupported}
        <button
          type="button"
          class="kk-button"
          disabled={!typedPath.trim() || loading}
          onclick={browseTyped}
          title="Browse this path on the core"
        >Go</button>
      {/if}
    </div>

    {#if browseSupported}
      <section class="browser" aria-label="Browse folders">
        <div class="nav-bar">
          <button
            type="button"
            class="kk-icon-btn"
            disabled={!homeDir || currentDir === homeDir || loading}
            onclick={() => homeDir && void load(homeDir)}
            aria-label="Home folder"
            title="Home folder"
          >
            <Icon name="home" size={14} />
          </button>
          <button
            type="button"
            class="kk-icon-btn"
            disabled={!parentDir || loading}
            onclick={() => parentDir && void load(parentDir)}
            aria-label="Parent folder"
            title="Parent folder"
          >
            <Icon name="arrow-up" size={14} />
          </button>
          <nav class="breadcrumbs" aria-label="Current folder">
            {#if breadcrumbs.length === 0}
              <span class="kk-muted crumb-empty">{loading ? 'Loading…' : '—'}</span>
            {:else}
              {#each breadcrumbs as seg, i (seg.path)}
                {#if i > 0 && !breadcrumbs[i - 1]?.label.endsWith('/') && !breadcrumbs[i - 1]?.label.endsWith('\\')}
                  <span class="sep" aria-hidden="true">/</span>
                {/if}
                <button
                  type="button"
                  class="crumb"
                  class:current={i === breadcrumbs.length - 1}
                  disabled={loading}
                  aria-current={i === breadcrumbs.length - 1 ? 'location' : undefined}
                  onclick={() => void load(seg.path)}
                >{seg.label}</button>
              {/each}
            {/if}
          </nav>
        </div>

        <div class="filter-bar">
          <div class="filter-wrap">
            <Icon name="search" size={13} />
            <input
              bind:this={filterEl}
              class="filter-input"
              type="text"
              bind:value={filter}
              placeholder="Filter folders…"
              aria-label="Filter folders"
              autocomplete="off"
              spellcheck="false"
              onkeydown={onFilterKey}
            />
          </div>
          <label class="hidden-toggle">
            <input type="checkbox" checked={showHidden} onchange={toggleHidden} />
            <span>Hidden</span>
          </label>
        </div>

        <div class="list-wrap">
          {#if browseError}
            <div class="state-box" role="alert">
              <p class="error-text">{browseError}</p>
              <div class="state-actions">
                <button
                  type="button"
                  class="kk-button"
                  onclick={() => void load(currentDir || undefined)}
                >Retry</button>
                {#if homeDir && currentDir !== homeDir}
                  <button
                    type="button"
                    class="kk-button"
                    onclick={() => homeDir && void load(homeDir)}
                  >Go to home</button>
                {/if}
              </div>
            </div>
          {:else if loading && entries.length === 0 && !currentDir}
            <p class="state-msg kk-muted">Loading folders…</p>
          {:else if filteredEntries.length === 0}
            <p class="state-msg kk-muted">
              {entries.length === 0 ? 'No subfolders' : 'No matching folders'}
            </p>
          {:else}
            <ul bind:this={listEl} class="entries" aria-label="Subfolders">
              {#each filteredEntries as entry, i (entry.path)}
                <li>
                  <button
                    type="button"
                    class="entry"
                    data-entry
                    title={entry.path}
                    disabled={loading}
                    onclick={() => void load(entry.path)}
                    onkeydown={(e) => onRowKey(e, i)}
                  >
                    <Icon name="folder" size={14} />
                    <span class="entry-name">{entry.name}</span>
                    {#if entry.isGit}
                      <span class="git-badge">git</span>
                    {/if}
                  </button>
                </li>
              {/each}
            </ul>
            {#if truncated}
              <p class="truncated kk-muted">
                Showing the first {entries.length} folders — type a path above to open another.
              </p>
            {/if}
          {/if}
        </div>
      </section>
    {/if}

    <div class="footer">
      <span class="target kk-muted" title={targetPath || undefined}>
        {#if targetPath}
          <code>{targetPath}</code>
        {/if}
      </span>
      <div class="actions">
        <button type="button" class="kk-button" onclick={close}>Cancel</button>
        <button type="submit" class="kk-button primary" disabled={!targetPath}>Open</button>
      </div>
    </div>
  </form>
</div>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 61;
    background: var(--kk-surface-overlay, Canvas);
    opacity: var(--kk-overlay-opacity, 0.6);
  }
  .dialog {
    position: fixed;
    top: 8vh;
    left: 50%;
    z-index: 62;
    width: min(560px, 92vw);
    max-height: min(540px, 82vh);
    display: flex;
    flex-direction: column;
    transform: translateX(-50%);
    padding: 16px;
    border: 1px solid var(--kk-border-strong, CanvasText);
    border-radius: var(--kk-radius-large, 0);
    background: var(--kk-surface-raised, Canvas);
    box-shadow: var(--kk-shadow-overlay, none);
  }
  form {
    display: flex;
    flex-direction: column;
    gap: 12px;
    min-height: 0;
  }
  h2 {
    margin: 0;
    font-size: var(--kk-font-size-large, large);
  }
  .path-row {
    display: flex;
    gap: 6px;
    align-items: flex-end;
  }
  .path-field {
    display: grid;
    gap: 4px;
    flex: 1;
    min-width: 0;
  }
  .path-label {
    font-size: var(--kk-font-size-small, small);
    color: var(--kk-text-secondary, CanvasText);
  }
  .browser {
    display: flex;
    flex-direction: column;
    border: 1px solid var(--kk-border-subtle, ButtonBorder);
    border-radius: var(--kk-radius-medium, 0);
    background: var(--kk-surface-panel, Canvas);
    overflow: hidden;
    min-height: 0;
  }
  .nav-bar {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 6px 8px;
    border-bottom: 1px solid var(--kk-border-subtle, ButtonBorder);
    background: var(--kk-surface-card, Canvas);
  }
  .breadcrumbs {
    display: flex;
    align-items: center;
    gap: 2px;
    flex: 1;
    min-width: 0;
    overflow-x: auto;
    white-space: nowrap;
    font-size: var(--kk-font-size-small, small);
  }
  .crumb {
    padding: 2px 5px;
    border: 0;
    border-radius: var(--kk-radius-small, 0);
    background: transparent;
    color: var(--kk-text-secondary, CanvasText);
    cursor: pointer;
    flex: none;
  }
  .crumb:hover:not(:disabled) {
    background: var(--kk-surface-hover, ButtonFace);
    color: var(--kk-text-primary, CanvasText);
  }
  .crumb.current {
    color: var(--kk-text-primary, CanvasText);
    font-weight: 600;
  }
  .sep,
  .crumb-empty {
    color: var(--kk-text-muted, GrayText);
    user-select: none;
  }
  .filter-bar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 8px;
    border-bottom: 1px solid var(--kk-border-subtle, ButtonBorder);
  }
  .filter-wrap {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: 1;
    min-width: 0;
    padding: 3px 6px;
    border: 1px solid var(--kk-border-subtle, ButtonBorder);
    border-radius: var(--kk-radius-small, 0);
    background: var(--kk-surface-input, Field);
    color: var(--kk-text-muted, GrayText);
  }
  .filter-input {
    width: 100%;
    border: 0;
    padding: 0;
    background: transparent;
    color: var(--kk-text-primary, FieldText);
    font-size: var(--kk-font-size-small, small);
    outline: none;
  }
  .filter-wrap:focus-within {
    outline: 2px solid var(--kk-focus, Highlight);
    outline-offset: 1px;
  }
  .hidden-toggle {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: var(--kk-font-size-small, small);
    color: var(--kk-text-secondary, CanvasText);
    cursor: pointer;
    flex: none;
    user-select: none;
  }
  .list-wrap {
    height: min(220px, 34vh);
    overflow-y: auto;
  }
  .entries {
    list-style: none;
    margin: 0;
    padding: 4px;
    display: grid;
    gap: 1px;
  }
  .entry {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    padding: 5px 8px;
    border: 0;
    border-radius: var(--kk-radius-small, 0);
    background: transparent;
    color: var(--kk-text-primary, CanvasText);
    text-align: left;
    cursor: pointer;
  }
  .entry:hover:not(:disabled),
  .entry:focus-visible {
    background: var(--kk-surface-hover, ButtonFace);
  }
  .entry:disabled {
    opacity: 0.6;
    cursor: default;
  }
  .entry-name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .git-badge {
    flex: none;
    padding: 0 5px;
    border: 1px solid var(--kk-border-subtle, ButtonBorder);
    border-radius: var(--kk-radius-small, 0);
    background: var(--kk-surface-card, ButtonFace);
    color: var(--kk-text-muted, GrayText);
    font-family: var(--kk-font-mono, ui-monospace, monospace);
    font-size: var(--kk-font-size-small, small);
  }
  .state-msg {
    margin: 0;
    padding: 24px 12px;
    text-align: center;
    font-size: var(--kk-font-size-small, small);
  }
  .state-box {
    display: grid;
    gap: 8px;
    place-items: center;
    padding: 20px 12px;
    text-align: center;
  }
  .error-text {
    margin: 0;
    color: var(--kk-state-danger, CanvasText);
    font-size: var(--kk-font-size-small, small);
  }
  .state-actions {
    display: flex;
    gap: 8px;
  }
  .truncated {
    margin: 0;
    padding: 6px 10px;
    border-top: 1px solid var(--kk-border-subtle, ButtonBorder);
    font-size: var(--kk-font-size-small, small);
  }
  .footer {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }
  .target {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    flex: none;
  }
</style>
