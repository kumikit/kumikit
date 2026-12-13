<!-- Active Git branch & worktree picker for ui-chat, built solely on @kumikit/ui-sdk and
     @kumikit/protocol. Shows a distinct worktree icon when the thread runs inside a linked
     Git worktree vs the classic branch icon in the root project folder, and offers the
     full worktree lifecycle (Merge into default, Remove worktree, Recreate / Detach when
     missing, and branch name suggestions). -->
<script lang="ts">
  import type {
    GitBranch,
    Workspace,
    WorkspaceGitInfo,
    WorkspaceGitWorktreeRemoveResult,
    WorkspaceGitWorktreeStatusResult,
  } from '@kumikit/protocol';
  import { isComposing, type Connection } from '@kumikit/ui-sdk';
  import { untrack } from 'svelte';
  import { suggestBranchName } from './branch-slug';

  let {
    connection,
    workspaceId,
    threadId,
    worktreePath,
    suggestedBranch,
    disabled = false,
    onNotify,
    onSelectWorktree,
  }: {
    connection: Connection | undefined;
    workspaceId: string;
    threadId?: string | undefined;
    worktreePath?: string | undefined;
    suggestedBranch?: string | undefined;
    disabled?: boolean;
    onNotify: (message: string, tone?: 'info' | 'success' | 'warning' | 'danger') => void;
    onSelectWorktree: (path: string | undefined) => void;
  } = $props();

  type MergeModal = {
    kind: 'merge';
    branch: string;
    target: string;
    ahead: number;
    running: boolean;
    commit?: string;
    error?: string;
    conflicts?: readonly string[];
  };

  type RemoveModal = {
    kind: 'remove';
    branch?: string;
    dirtyFiles: number;
    ahead: number;
    upstream?: string;
    mergedInto?: string;
    deleteBranch: boolean;
    running: boolean;
    result?: WorkspaceGitWorktreeRemoveResult;
    error?: string;
  };

  let open = $state(false);
  let view = $state<'menu' | 'branches' | 'worktree'>('menu');
  let git = $state.raw<WorkspaceGitInfo | undefined>();
  let wtStatus = $state.raw<WorkspaceGitWorktreeStatusResult | undefined>();
  let workspace = $state.raw<Workspace | undefined>();
  let homeDir = $state<string | undefined>();
  let busy = $state(false);
  let branchQuery = $state('');
  let newBranch = $state('');
  let baseBranch = $state('');
  let modal = $state<MergeModal | RemoveModal | undefined>();
  let root: HTMLElement | undefined = $state();

  let refreshSeq = 0;

  async function refresh() {
    const conn = connection;
    const wsId = workspaceId;
    const wt = worktreePath;
    if (!conn?.ready || !wsId) return;
    const seq = ++refreshSeq;
    const needWorkspace = workspace === undefined;
    try {
      const statusParams: { workspace: string; path?: string } = { workspace: wsId };
      if (wt) statusParams.path = wt;
      const [g, wtRes, wsList] = await Promise.all([
        conn.call('workspace.git.status', statusParams).catch(() =>
          wt ? conn.call('workspace.git.status', { workspace: wsId }).catch(() => undefined) : undefined,
        ),
        wt
          ? conn.call('workspace.git.worktreeStatus', { workspace: wsId, path: wt }).catch(() => undefined)
          : Promise.resolve(undefined),
        needWorkspace ? conn.call('workspace.list', {}).catch(() => undefined) : Promise.resolve(undefined),
      ]);
      if (seq !== refreshSeq) return;
      if (g) git = g;
      wtStatus = wtRes;
      if (wsList) {
        workspace = wsList.workspaces.find((w) => w.id === wsId);
      }
    } catch {
      // Ignore transient errors while reconnecting or on mock test connections.
    }
  }

  $effect(() => {
    void workspaceId;
    void worktreePath;
    void connection?.ready;
    git = undefined;
    wtStatus = undefined;
    workspace = undefined;
    untrack(() => void refresh());
  });

  const isWorktree = $derived(Boolean(git?.isWorktree || worktreePath));
  const isMissingWorktree = $derived(Boolean(worktreePath && wtStatus && !wtStatus.exists));
  const worktreeBranch = $derived(wtStatus?.branch ?? git?.branch);
  const defaultBranch = $derived(git?.defaultBranch);
  const canMerge = $derived(
    Boolean(
      worktreePath &&
        wtStatus?.exists &&
        worktreeBranch &&
        defaultBranch &&
        worktreeBranch !== defaultBranch,
    ),
  );
  const canRemoveWorktree = $derived(Boolean(worktreePath && (!wtStatus || wtStatus.exists)));
  const displayRoot = $derived(worktreePath ?? git?.repoRoot ?? workspace?.root ?? '');
  const shortRoot = $derived.by(() => {
    if (!displayRoot) return '';
    return displayRoot.length > 26 ? `${displayRoot.slice(0, 25)}…` : displayRoot;
  });
  const triggerLabel = $derived(
    workspace?.kind === 'chat'
      ? ''
      : isMissingWorktree
        ? 'Worktree missing'
        : git?.isRepo
          ? (git.branch ?? 'HEAD')
          : worktreePath
            ? (wtStatus?.branch ?? 'worktree')
            : (workspace?.name ?? ''),
  );
  const triggerAria = $derived(
    isMissingWorktree
      ? `Worktree missing${wtStatus?.branch ? `: ${wtStatus.branch}` : ''}`
      : git?.isRepo
        ? isWorktree
          ? `Git worktree: ${triggerLabel}`
          : `Git branch: ${triggerLabel}`
        : `Workspace: ${triggerLabel}`,
  );
  const filteredBranches = $derived.by(() => {
    const list = git?.branches ?? [];
    const q = branchQuery.trim().toLowerCase();
    if (!q) return list;
    return list.filter((b) => b.name.toLowerCase().includes(q));
  });
  const worktreePreview = $derived.by(() => {
    if (!homeDir) return '';
    const base = homeDir.replace(/[\\/]+$/, '');
    const sep = base.includes('\\') && !base.includes('/') ? '\\' : '/';
    const repo = (workspace?.name ?? 'repo').replace(/[^A-Za-z0-9_.-]+/g, '-').replace(/^[-.]+|[-.]+$/g, '') || 'repo';
    const slug = (newBranch.trim() || 'new-branch').replace(/[^A-Za-z0-9_.-]+/g, '-').replace(/^[-.]+|[-.]+$/g, '') || 'worktree';
    return `${base}${sep}worktrees${sep}${repo}${sep}${slug}`;
  });

  function toggleMenu() {
    if (open) {
      open = false;
      view = 'menu';
    } else {
      open = true;
      view = 'menu';
      void refresh();
    }
  }

  function openWorktreeForm() {
    view = 'worktree';
    newBranch = suggestBranchName(suggestedBranch);
    baseBranch = git?.branch ?? git?.defaultBranch ?? git?.branches[0]?.name ?? '';
    if (connection?.ready) {
      connection.call('core.config.get', {}).then(
        (cfg) => {
          homeDir = cfg.homeDir;
        },
        () => {},
      );
    }
  }

  async function openMergeDialog() {
    if (!worktreePath || !defaultBranch || !worktreeBranch) return;
    open = false;
    view = 'menu';
    let st = wtStatus;
    if (connection?.ready) {
      try {
        st = await connection.call('workspace.git.worktreeStatus', { workspace: workspaceId, path: worktreePath });
        wtStatus = st;
      } catch {
        // Keep last observed status if refresh fails.
      }
    }
    modal = {
      kind: 'merge',
      branch: st?.branch ?? worktreeBranch,
      target: defaultBranch,
      ahead: st?.ahead ?? 0,
      running: false,
    };
  }

  async function confirmMerge() {
    if (!modal || modal.kind !== 'merge' || modal.running || !connection?.ready || !worktreePath) return;
    modal = { ...modal, running: true };
    delete modal.error;
    delete modal.conflicts;
    try {
      const res = await connection.call('workspace.git.merge', { workspace: workspaceId, path: worktreePath });
      modal = { ...modal, running: false, commit: res.commit };
      onNotify(`Merged ${modal.branch} into ${modal.target}`, 'success');
      void refresh();
    } catch (e) {
      const errObj = e as { message?: string; conflicts?: readonly string[] };
      const next: MergeModal = {
        ...modal,
        running: false,
        error: errObj?.message ?? String(e),
      };
      if (Array.isArray(errObj?.conflicts) && errObj.conflicts.length > 0) {
        next.conflicts = errObj.conflicts;
      }
      modal = next;
    }
  }

  async function openRemoveDialog() {
    if (!worktreePath) return;
    open = false;
    view = 'menu';
    let st = wtStatus;
    if (connection?.ready) {
      try {
        st = await connection.call('workspace.git.worktreeStatus', { workspace: workspaceId, path: worktreePath });
        wtStatus = st;
      } catch {
        // Keep last observed status if refresh fails.
      }
    }
    const mergedInto = st?.mergedInto;
    const ahead = st?.ahead ?? 0;
    const upstream = st?.upstream;
    // Uncheck "delete branch" by default when there are unmerged or unpushed commits.
    const defaultDeleteBranch = Boolean(mergedInto) && (Boolean(upstream) || ahead === 0);
    const next: RemoveModal = {
      kind: 'remove',
      dirtyFiles: st?.dirtyFiles ?? 0,
      ahead,
      deleteBranch: defaultDeleteBranch,
      running: false,
    };
    const br = st?.branch ?? worktreeBranch;
    if (br) next.branch = br;
    if (upstream) next.upstream = upstream;
    if (mergedInto) next.mergedInto = mergedInto;
    modal = next;
  }

  async function confirmRemove() {
    if (!modal || modal.kind !== 'remove' || modal.running || modal.dirtyFiles > 0 || !connection?.ready || !worktreePath) {
      return;
    }
    modal = { ...modal, running: true };
    delete modal.error;
    try {
      const res = await connection.call('workspace.git.worktreeRemove', {
        workspace: workspaceId,
        path: worktreePath,
        deleteBranch: modal.deleteBranch,
      });
      modal = { ...modal, running: false, result: res };
      onNotify(
        res.branchDeleted
          ? 'Removed worktree and deleted branch'
          : 'Removed worktree',
        'success',
      );
      void refresh();
    } catch (e) {
      modal = {
        ...modal,
        running: false,
        error: e instanceof Error ? e.message : String(e),
      };
    }
  }

  async function recreateWorktree() {
    if (busy || !connection?.ready || !threadId) return;
    busy = true;
    try {
      const res = await connection.call('workspace.git.worktreeRecreate', {
        workspace: workspaceId,
        thread: threadId,
      });
      git = res.git;
      open = false;
      view = 'menu';
      onNotify(`Recreated worktree for ${res.git.branch ?? 'branch'}`, 'success');
      void refresh();
    } catch (e) {
      onNotify(`Cannot recreate worktree: ${e instanceof Error ? e.message : String(e)}`, 'danger');
    } finally {
      busy = false;
    }
  }

  async function detachThread() {
    if (busy || !connection?.ready || !threadId) return;
    busy = true;
    try {
      await connection.call('thread.update', {
        thread: threadId,
        detachWorktree: true,
      });
      open = false;
      view = 'menu';
      wtStatus = undefined;
      onNotify('Detached thread from missing worktree', 'info');
      void refresh();
    } catch (e) {
      onNotify(`Cannot detach thread: ${e instanceof Error ? e.message : String(e)}`, 'danger');
    } finally {
      busy = false;
    }
  }

  async function checkout(branch: string) {
    if (busy || !connection?.ready) return;
    busy = true;
    try {
      const params: { workspace: string; branch: string; path?: string } = {
        workspace: workspaceId,
        branch,
      };
      if (worktreePath) params.path = worktreePath;
      git = await connection.call('workspace.git.checkout', params);
      open = false;
      view = 'menu';
      onNotify(`Switched to ${branch}`, 'success');
    } catch (e) {
      onNotify(`Cannot switch branch: ${e instanceof Error ? e.message : String(e)}`, 'danger');
    } finally {
      busy = false;
    }
  }

  function pickBranch(b: GitBranch) {
    if (b.current) {
      open = false;
      view = 'menu';
      return;
    }
    if (b.worktreePath && b.worktreePath !== displayRoot) {
      open = false;
      view = 'menu';
      if (workspace?.root && b.worktreePath === workspace.root) {
        onSelectWorktree(undefined);
      } else {
        onSelectWorktree(b.worktreePath);
      }
      return;
    }
    void checkout(b.name);
  }

  async function createWorktree() {
    const branch = newBranch.trim();
    if (!branch || busy || !connection?.ready) return;
    busy = true;
    try {
      const params: { workspace: string; branch: string; baseBranch?: string } = {
        workspace: workspaceId,
        branch,
      };
      if (baseBranch) params.baseBranch = baseBranch;
      const res = await connection.call('workspace.git.worktreeCreate', params);
      open = false;
      view = 'menu';
      newBranch = '';
      onSelectWorktree(res.path);
      onNotify(`Created worktree for ${branch}`, 'success');
    } catch (e) {
      onNotify(`Cannot create worktree: ${e instanceof Error ? e.message : String(e)}`, 'danger');
    } finally {
      busy = false;
    }
  }

  async function copyPath() {
    if (!displayRoot) return;
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(displayRoot);
      } else {
        const ta = document.createElement('textarea');
        ta.value = displayRoot;
        ta.style.position = 'fixed';
        ta.style.opacity = '0';
        document.body.appendChild(ta);
        ta.select();
        document.execCommand('copy');
        ta.remove();
      }
      open = false;
      view = 'menu';
      onNotify('Copied project path', 'info');
    } catch {
      onNotify('Cannot copy path to clipboard', 'warning');
    }
  }

  function onWindowPointerDown(e: PointerEvent) {
    if (!open) return;
    if (root && !root.contains(e.target as Node)) {
      open = false;
      view = 'menu';
    }
  }

  function onWindowKeyDown(e: KeyboardEvent) {
    if (isComposing(e)) return;
    if (e.key === 'Escape') {
      if (modal && !modal.running) {
        e.preventDefault();
        modal = undefined;
        return;
      }
      if (open) {
        e.preventDefault();
        if (view !== 'menu') {
          view = 'menu';
        } else {
          open = false;
        }
      }
    }
  }
</script>

<svelte:window onpointerdown={onWindowPointerDown} onkeydown={onWindowKeyDown} />

{#if triggerLabel}
  <div class="branch-wrap" bind:this={root}>
    <button
      type="button"
      class="branch-trigger"
      class:active={open}
      class:is-worktree={isWorktree}
      class:is-missing={isMissingWorktree}
      aria-label={triggerAria}
      aria-haspopup="menu"
      aria-expanded={open}
      title={displayRoot
        ? `${isMissingWorktree ? 'Worktree missing' : isWorktree ? 'Worktree' : 'Project folder'}: ${triggerLabel} · ${displayRoot}`
        : triggerLabel}
      disabled={disabled || !connection?.ready}
      onclick={toggleMenu}
    >
      {#if isWorktree}
        <svg class="wt-ico" width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <rect x="2" y="2.25" width="4.75" height="4.75" rx="1" />
          <rect x="9.25" y="9" width="4.75" height="4.75" rx="1" />
          <path d="M6.75 4.6h2.75a2 2 0 0 1 2 2V9" />
        </svg>
      {:else if git?.isRepo}
        <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <circle cx="5" cy="3.5" r="1.5" />
          <circle cx="5" cy="12.5" r="1.5" />
          <circle cx="11.5" cy="6" r="1.5" />
          <path d="M5 5v6" />
          <path d="M11.5 7.5c0 2-1.2 3-3.5 3H5" />
        </svg>
      {:else}
        <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M2.5 4.25h4l1.5 1.5h5.5v6.75h-11Z" />
        </svg>
      {/if}
      <span class="branch-name">{triggerLabel}</span>
    </button>

    {#if open}
      <div class="branch-menu" role="menu" aria-label="Branch and workspace actions">
        {#if view === 'menu'}
          <div class="menu-head" title={displayRoot}>
            <span class="menu-ico" class:wt-ico={isWorktree} aria-hidden="true">
              <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">
                {#if isWorktree}
                  <rect x="2" y="2.25" width="4.75" height="4.75" rx="1" />
                  <rect x="9.25" y="9" width="4.75" height="4.75" rx="1" />
                  <path d="M6.75 4.6h2.75a2 2 0 0 1 2 2V9" />
                {:else if git?.isRepo}
                  <circle cx="5" cy="3.5" r="1.5" />
                  <circle cx="5" cy="12.5" r="1.5" />
                  <circle cx="11.5" cy="6" r="1.5" />
                  <path d="M5 5v6" />
                  <path d="M11.5 7.5c0 2-1.2 3-3.5 3H5" />
                {:else}
                  <path d="M2.5 4.25h4l1.5 1.5h5.5v6.75h-11Z" />
                {/if}
              </svg>
            </span>
            <div class="head-text">
              <span class="head-title">{isMissingWorktree ? (wtStatus?.branch ?? 'Worktree missing') : triggerLabel}</span>
              <span class="head-sub">{isMissingWorktree ? 'Missing' : isWorktree ? 'Worktree' : 'Local'}{shortRoot ? ` · ${shortRoot}` : ''}</span>
            </div>
            {#if !isMissingWorktree}
              <span class="menu-check" aria-hidden="true">
                <svg width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                  <polyline points="3.2 8.4 6.5 11.7 13 4.8" />
                </svg>
              </span>
            {/if}
          </div>

          {#if isMissingWorktree}
            <p class="missing-note">This thread's worktree folder no longer exists on disk.</p>
            {#if threadId}
              <button
                type="button"
                class="menu-item"
                role="menuitem"
                disabled={busy}
                onclick={() => void recreateWorktree()}
              >
                <span class="item-label">Recreate worktree</span>
              </button>
              <button
                type="button"
                class="menu-item"
                role="menuitem"
                disabled={busy}
                onclick={() => void detachThread()}
              >
                <span class="item-label">Detach thread</span>
              </button>
            {/if}
            <div class="menu-sep" role="separator"></div>
          {:else if git?.isRepo}
            {#if canMerge}
              <button
                type="button"
                class="menu-item"
                role="menuitem"
                disabled={busy}
                onclick={() => void openMergeDialog()}
              >
                <span class="item-label">Merge into {defaultBranch}…</span>
                {#if wtStatus && wtStatus.ahead > 0}
                  <span class="item-meta">+{wtStatus.ahead}</span>
                {/if}
              </button>
            {/if}

            {#if canRemoveWorktree}
              <button
                type="button"
                class="menu-item"
                role="menuitem"
                disabled={busy}
                onclick={() => void openRemoveDialog()}
              >
                <span class="item-label">Remove worktree…</span>
                {#if wtStatus && wtStatus.dirtyFiles > 0}
                  <span class="item-meta">{wtStatus.dirtyFiles} dirty</span>
                {/if}
              </button>
            {/if}

            {#if canMerge || canRemoveWorktree}
              <div class="menu-sep" role="separator"></div>
            {/if}

            {#if !isWorktree && git.defaultBranch && git.branch !== git.defaultBranch}
              <button
                type="button"
                class="menu-item"
                role="menuitem"
                disabled={busy}
                onclick={() => void checkout(git!.defaultBranch!)}
              >
                <span class="menu-ico" aria-hidden="true">
                  <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">
                    <circle cx="5" cy="3.5" r="1.5" />
                    <circle cx="5" cy="12.5" r="1.5" />
                    <circle cx="11.5" cy="6" r="1.5" />
                    <path d="M5 5v6" />
                    <path d="M11.5 7.5c0 2-1.2 3-3.5 3H5" />
                  </svg>
                </span>
                <span class="item-label">Switch to {git.defaultBranch}</span>
              </button>
            {/if}

            <button
              type="button"
              class="menu-item"
              role="menuitem"
              disabled={busy || git.branches.length === 0}
              onclick={() => {
                branchQuery = '';
                view = 'branches';
              }}
            >
              <span class="menu-ico" aria-hidden="true">
                <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">
                  <circle cx="5" cy="3.5" r="1.5" />
                  <circle cx="5" cy="12.5" r="1.5" />
                  <circle cx="11.5" cy="6" r="1.5" />
                  <path d="M5 5v6" />
                  <path d="M11.5 7.5c0 2-1.2 3-3.5 3H5" />
                </svg>
              </span>
              <span class="item-label">Other branch…</span>
              <span class="item-meta">
                {git.branches.length} local {git.branches.length === 1 ? 'branch' : 'branches'}
              </span>
            </button>

            <button
              type="button"
              class="menu-item"
              role="menuitem"
              disabled={busy}
              onclick={openWorktreeForm}
            >
              <span class="menu-ico" aria-hidden="true">
                <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">
                  <rect x="2" y="2.25" width="4.75" height="4.75" rx="1" />
                  <rect x="9.25" y="9" width="4.75" height="4.75" rx="1" />
                  <path d="M6.75 4.6h2.75a2 2 0 0 1 2 2V9" />
                </svg>
              </span>
              <span class="item-label">New thread in a worktree…</span>
            </button>

            <div class="menu-sep" role="separator"></div>
          {/if}

          <button
            type="button"
            class="menu-item"
            role="menuitem"
            disabled={!displayRoot}
            onclick={() => void copyPath()}
          >
            <span class="menu-ico" aria-hidden="true">
              <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">
                <rect x="5.5" y="5.5" width="8" height="8" rx="1.2" />
                <path d="M10.5 5.5V3.7a1.2 1.2 0 0 0-1.2-1.2H3.7a1.2 1.2 0 0 0-1.2 1.2v5.6a1.2 1.2 0 0 0 1.2 1.2h1.8" />
              </svg>
            </span>
            <span class="item-label">Copy project path</span>
          </button>
        {:else if view === 'branches'}
          <div class="sub-head">
            <button type="button" class="back-btn" onclick={() => (view = 'menu')}>← Back</button>
            <span class="sub-title">Local branches</span>
          </div>
          <div class="sub-filter">
            <label class="kk-sr-only" for="kk-chat-branch-filter">Filter branches</label>
            <input
              id="kk-chat-branch-filter"
              type="text"
              class="sub-input"
              placeholder="Filter branches…"
              bind:value={branchQuery}
            />
          </div>
          <div class="branch-list">
            {#if filteredBranches.length === 0}
              <p class="empty-msg">No matching branches.</p>
            {:else}
              {#each filteredBranches as b (b.name)}
                <button
                  type="button"
                  class="menu-item"
                  class:selected={b.current}
                  role="menuitem"
                  disabled={busy}
                  title={b.worktreePath ? `Checked out at ${b.worktreePath}` : `Switch to ${b.name}`}
                  onclick={() => pickBranch(b)}
                >
                  <span class="menu-ico" aria-hidden="true">
                    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">
                      <circle cx="5" cy="3.5" r="1.5" />
                      <circle cx="5" cy="12.5" r="1.5" />
                      <circle cx="11.5" cy="6" r="1.5" />
                      <path d="M5 5v6" />
                      <path d="M11.5 7.5c0 2-1.2 3-3.5 3H5" />
                    </svg>
                  </span>
                  <span class="item-label">{b.name}</span>
                  {#if b.current}
                    <span class="menu-check" aria-hidden="true">✓</span>
                  {:else if b.worktreePath}
                    <span class="item-meta">worktree</span>
                  {/if}
                </button>
              {/each}
            {/if}
          </div>
        {:else}
          <div class="sub-head">
            <button type="button" class="back-btn" onclick={() => (view = 'menu')}>← Back</button>
            <span class="sub-title">New thread in a worktree</span>
          </div>
          <div class="wt-form">
            <label class="wt-field">
              <span>Branch name</span>
              <input
                type="text"
                class="sub-input"
                placeholder="feat/my-change"
                bind:value={newBranch}
                disabled={busy}
                onkeydown={(e) => {
                  if (isComposing(e)) return;
                  if (e.key === 'Enter') {
                    e.preventDefault();
                    void createWorktree();
                  }
                }}
              />
            </label>
            <label class="wt-field">
              <span>From branch</span>
              <select class="sub-input" bind:value={baseBranch} disabled={busy}>
                {#each git?.branches ?? [] as b (b.name)}
                  <option value={b.name}>{b.name}</option>
                {/each}
              </select>
            </label>
            {#if worktreePreview}
              <p class="wt-preview" title={worktreePreview}>{worktreePreview}</p>
            {/if}
            <button
              type="button"
              class="wt-submit"
              disabled={busy || !newBranch.trim()}
              onclick={() => void createWorktree()}
            >
              {busy ? 'Creating…' : 'Create worktree & start thread'}
            </button>
          </div>
        {/if}
      </div>
    {/if}
  </div>
{/if}

{#if modal}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="wt-backdrop"
    onpointerdown={(e) => {
      if (e.target === e.currentTarget && modal && !modal.running) modal = undefined;
    }}
  >
    <div class="wt-dialog" role="dialog" aria-modal="true" aria-labelledby="kk-wt-dialog-title">
      {#if modal.kind === 'merge'}
        <h2 id="kk-wt-dialog-title" class="dlg-title">Merge into {modal.target}</h2>
        {#if modal.commit}
          <p class="dlg-body">
            Merged <code>{modal.branch}</code> into <code>{modal.target}</code> (commit
            <code>{modal.commit.slice(0, 7)}</code>).
          </p>
          <div class="dlg-actions">
            <button type="button" class="dlg-btn" onclick={() => (modal = undefined)}>Close</button>
            <button type="button" class="dlg-btn primary" onclick={() => void openRemoveDialog()}>
              Remove worktree…
            </button>
          </div>
        {:else}
          <p class="dlg-body">
            Create a merge commit (<code>--no-ff</code>) from <code>{modal.branch}</code> ({modal.ahead} {modal.ahead === 1 ? 'commit' : 'commits'} ahead) into <code>{modal.target}</code> in the main checkout.
          </p>
          {#if modal.error}
            <div class="dlg-alert danger" role="alert">
              <p>{modal.error}</p>
              {#if modal.conflicts && modal.conflicts.length > 0}
                <ul class="conflict-list">
                  {#each modal.conflicts as file (file)}
                    <li><code>{file}</code></li>
                  {/each}
                </ul>
              {/if}
            </div>
          {/if}
          <div class="dlg-actions">
            <button type="button" class="dlg-btn" disabled={modal.running} onclick={() => (modal = undefined)}>
              Cancel
            </button>
            <button type="button" class="dlg-btn primary" disabled={modal.running} onclick={() => void confirmMerge()}>
              {modal.running ? 'Merging…' : `Merge into ${modal.target}`}
            </button>
          </div>
        {/if}
      {:else}
        <h2 id="kk-wt-dialog-title" class="dlg-title">Remove worktree</h2>
        {#if modal.result}
          <p class="dlg-body">
            Worktree removed.
            {#if modal.result.branchDeleted}
              Branch <code>{modal.branch}</code> was deleted.
            {:else if modal.result.branchKeptReason}
              Branch kept: {modal.result.branchKeptReason}.
            {:else if modal.branch}
              Branch <code>{modal.branch}</code> was kept.
            {/if}
          </p>
          <div class="dlg-actions">
            <button type="button" class="dlg-btn primary" onclick={() => (modal = undefined)}>Done</button>
          </div>
        {:else}
          {#if modal.dirtyFiles > 0}
            <div class="dlg-alert danger" role="alert">
              {modal.dirtyFiles} uncommitted {modal.dirtyFiles === 1 ? 'change' : 'changes'} in this
              worktree. Commit or discard changes before removing it.
            </div>
          {/if}
          {#if !modal.mergedInto && modal.ahead > 0}
            <div class="dlg-alert warning">
              {modal.ahead} unmerged {modal.ahead === 1 ? 'commit' : 'commits'} on
              <code>{modal.branch ?? 'HEAD'}</code>.
            </div>
          {/if}
          {#if !modal.upstream && modal.ahead > 0}
            <div class="dlg-alert warning">
              Unpushed commits: this branch has no upstream tracking branch.
            </div>
          {/if}
          {#if modal.branch}
            <label class="dlg-check">
              <input type="checkbox" bind:checked={modal.deleteBranch} disabled={modal.running || modal.dirtyFiles > 0} />
              <span>Delete branch <code>{modal.branch}</code> (only if merged)</span>
            </label>
          {/if}
          {#if modal.error}
            <div class="dlg-alert danger" role="alert">{modal.error}</div>
          {/if}
          <div class="dlg-actions">
            <button type="button" class="dlg-btn" disabled={modal.running} onclick={() => (modal = undefined)}>
              Cancel
            </button>
            <button
              type="button"
              class="dlg-btn danger"
              disabled={modal.running || modal.dirtyFiles > 0}
              onclick={() => void confirmRemove()}
            >
              {modal.running ? 'Removing…' : 'Remove worktree'}
            </button>
          </div>
        {/if}
      {/if}
    </div>
  </div>
{/if}

<style>
  .branch-wrap {
    position: relative;
    display: inline-flex;
    align-items: center;
    min-width: 0;
  }
  .branch-trigger {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 24px;
    max-width: 220px;
    padding: 0 7px;
    border: 1px solid transparent;
    border-radius: var(--kk-radius-small, 0);
    background: transparent;
    color: var(--kk-text-secondary, CanvasText);
    font-size: var(--kk-font-size-small, small);
    cursor: pointer;
    transition: background var(--kk-motion-duration-short, 0ms) var(--kk-motion-ease-out, ease-out);
  }
  .branch-trigger.is-worktree {
    border-color: var(--kk-border-subtle, ButtonBorder);
    background: var(--kk-surface-raised, ButtonFace);
    color: var(--kk-text-primary, CanvasText);
  }
  .branch-trigger.is-missing {
    border-color: var(--kk-state-warning, CanvasText);
    background: var(--kk-state-warning-tint, ButtonFace);
    color: var(--kk-state-warning, CanvasText);
  }
  .wt-ico {
    color: var(--kk-accent, Highlight);
  }
  .branch-trigger.is-missing .wt-ico {
    color: var(--kk-state-warning, CanvasText);
  }
  .branch-trigger:hover:not(:disabled),
  .branch-trigger.active {
    background: var(--kk-surface-hover, ButtonFace);
    border-color: var(--kk-border-subtle, ButtonBorder);
    color: var(--kk-text-primary, CanvasText);
  }
  .branch-trigger:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .branch-name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .branch-menu {
    position: absolute;
    right: 0;
    bottom: calc(100% + 6px);
    z-index: 35;
    width: 292px;
    padding: 4px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    border: 1px solid var(--kk-border-subtle, CanvasText);
    border-radius: var(--kk-radius-large, 0);
    background: var(--kk-surface-raised, Canvas);
    box-shadow: var(--kk-shadow-popover, none);
  }
  .menu-head {
    display: grid;
    grid-template-columns: 18px 1fr 14px;
    align-items: center;
    gap: 8px;
    padding: 7px 10px;
    font-size: var(--kk-font-size-small, small);
  }
  .head-text {
    display: flex;
    align-items: baseline;
    gap: 6px;
    min-width: 0;
  }
  .head-title {
    font-weight: var(--kk-font-weight-strong, bold);
    color: var(--kk-text-primary, CanvasText);
    white-space: nowrap;
  }
  .head-sub {
    color: var(--kk-text-muted, GrayText);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .missing-note {
    margin: 0;
    padding: 4px 10px 6px;
    font-size: var(--kk-font-size-small, small);
    color: var(--kk-state-warning, CanvasText);
  }
  .menu-item {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    padding: 7px 10px;
    border: 1px solid transparent;
    border-radius: var(--kk-radius-medium, 0);
    background: transparent;
    color: var(--kk-text-primary, CanvasText);
    font-size: var(--kk-font-size-small, small);
    text-align: left;
    cursor: pointer;
  }
  .menu-item:hover:not(:disabled) {
    background: var(--kk-surface-hover, ButtonFace);
  }
  .menu-item.selected {
    background: var(--kk-surface-selected, Highlight);
    border-color: var(--kk-border-subtle, ButtonBorder);
  }
  .menu-item:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .menu-ico,
  .menu-check {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 16px;
    flex: none;
    color: var(--kk-text-secondary, CanvasText);
  }
  .menu-ico.wt-ico {
    color: var(--kk-accent, Highlight);
  }
  .item-label {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .item-meta {
    color: var(--kk-text-muted, GrayText);
    white-space: nowrap;
    flex: none;
  }
  .menu-sep {
    height: 1px;
    margin: 3px 6px;
    background: var(--kk-border-subtle, CanvasText);
  }
  .sub-head {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 6px;
    border-bottom: 1px solid var(--kk-border-subtle, CanvasText);
  }
  .back-btn {
    padding: 3px 6px;
    border: 0;
    border-radius: var(--kk-radius-small, 0);
    background: transparent;
    color: var(--kk-text-secondary, CanvasText);
    font-size: var(--kk-font-size-small, small);
    cursor: pointer;
  }
  .back-btn:hover {
    background: var(--kk-surface-hover, ButtonFace);
    color: var(--kk-text-primary, CanvasText);
  }
  .sub-title {
    font-size: var(--kk-font-size-small, small);
    font-weight: var(--kk-font-weight-strong, bold);
    color: var(--kk-text-primary, CanvasText);
  }
  .sub-filter {
    padding: 6px 6px 2px;
  }
  .sub-input {
    width: 100%;
    padding: 6px 8px;
    border: 1px solid var(--kk-border-subtle, FieldText);
    border-radius: var(--kk-radius-small, 0);
    background: var(--kk-surface-input, Field);
    color: var(--kk-text-primary, FieldText);
    font-size: var(--kk-font-size-small, small);
  }
  .sub-input:focus {
    outline: none;
    border-color: var(--kk-border-strong, Highlight);
  }
  .branch-list {
    max-height: 210px;
    overflow: auto;
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding-top: 2px;
  }
  .empty-msg {
    margin: 0;
    padding: 10px;
    font-size: var(--kk-font-size-small, small);
    color: var(--kk-text-muted, GrayText);
    text-align: center;
  }
  .wt-form {
    display: grid;
    gap: 8px;
    padding: 8px 6px 6px;
  }
  .wt-field {
    display: grid;
    gap: 4px;
    font-size: var(--kk-font-size-small, small);
    color: var(--kk-text-secondary, CanvasText);
  }
  .wt-preview {
    margin: 0;
    font-family: var(--kk-font-mono, monospace);
    font-size: var(--kk-font-size-small, small);
    color: var(--kk-text-muted, GrayText);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .wt-submit {
    padding: 7px 10px;
    border: 0;
    border-radius: var(--kk-radius-medium, 0);
    background: var(--kk-accent, Highlight);
    color: var(--kk-text-on-accent, HighlightText);
    font-size: var(--kk-font-size-small, small);
    font-weight: var(--kk-font-weight-strong, bold);
    cursor: pointer;
  }
  .wt-submit:hover:not(:disabled) {
    background: var(--kk-accent-hover, Highlight);
  }
  .wt-submit:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .wt-backdrop {
    position: fixed;
    inset: 0;
    z-index: 60;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
    background: var(--kk-surface-overlay, Canvas);
  }
  .wt-dialog {
    width: min(440px, 100%);
    padding: 18px;
    display: grid;
    gap: 12px;
    border: 1px solid var(--kk-border-strong, CanvasText);
    border-radius: var(--kk-radius-large, 0);
    background: var(--kk-surface-raised, Canvas);
    box-shadow: var(--kk-shadow-overlay, none);
    color: var(--kk-text-primary, CanvasText);
  }
  .dlg-title {
    margin: 0;
    font-size: var(--kk-font-size-large, large);
    font-weight: var(--kk-font-weight-strong, bold);
  }
  .dlg-body {
    margin: 0;
    font-size: var(--kk-font-size-base, medium);
    line-height: var(--kk-line-height-base, 1.45);
    color: var(--kk-text-secondary, CanvasText);
  }
  .dlg-alert {
    padding: 8px 10px;
    border-radius: var(--kk-radius-medium, 0);
    font-size: var(--kk-font-size-small, small);
    line-height: var(--kk-line-height-base, 1.45);
  }
  .dlg-alert p {
    margin: 0;
  }
  .dlg-alert.danger {
    background: var(--kk-state-danger-tint, ButtonFace);
    color: var(--kk-state-danger, CanvasText);
    border: 1px solid var(--kk-state-danger, CanvasText);
  }
  .dlg-alert.warning {
    background: var(--kk-state-warning-tint, ButtonFace);
    color: var(--kk-state-warning, CanvasText);
    border: 1px solid var(--kk-state-warning, CanvasText);
  }
  .conflict-list {
    margin: 6px 0 0;
    padding-left: 18px;
    font-family: var(--kk-font-mono, monospace);
  }
  .dlg-check {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: var(--kk-font-size-small, small);
    color: var(--kk-text-primary, CanvasText);
    cursor: pointer;
  }
  .dlg-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .dlg-btn {
    padding: 6px 12px;
    border: 1px solid var(--kk-border-subtle, ButtonBorder);
    border-radius: var(--kk-radius-medium, 0);
    background: var(--kk-surface-panel, ButtonFace);
    color: var(--kk-text-primary, ButtonText);
    font-size: var(--kk-font-size-small, small);
    cursor: pointer;
  }
  .dlg-btn.primary {
    border-color: transparent;
    background: var(--kk-accent, Highlight);
    color: var(--kk-text-on-accent, HighlightText);
    font-weight: var(--kk-font-weight-strong, bold);
  }
  .dlg-btn.danger {
    border-color: transparent;
    background: var(--kk-state-danger, Highlight);
    color: var(--kk-text-on-accent, HighlightText);
    font-weight: var(--kk-font-weight-strong, bold);
  }
  .dlg-btn:disabled {
    opacity: 0.45;
    cursor: default;
  }
</style>
