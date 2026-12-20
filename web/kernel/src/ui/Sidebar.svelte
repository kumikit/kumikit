<!-- Orca-inspired left sidebar: Core -> Workspace -> Thread hierarchy with collapsible
     groups, quick single-click `+` thread creation, a flat Active/Recent Threads view,
     quick filter, and docked `sidebar.section` UI plugins (06-client, Sidebar). -->
<script lang="ts">
  import type { Thread } from '@kumikit/protocol';
  import { isComposing } from '@kumikit/ui-sdk';
  import type { Kernel } from '../app.svelte';
  import type { CoreConnection } from '../connections/connection.svelte';
  import { untrack } from 'svelte';
  import ContextMenu, { type ContextMenuItem } from './ContextMenu.svelte';
  import Icon from './Icon.svelte';
  import { moveItems } from './placements';
  import ProviderIcon from './ProviderIcon.svelte';
  import SlotHost from './SlotHost.svelte';

  let { kernel }: { kernel: Kernel } = $props();

  let filterOpen = $state(false);
  let query = $state('');
  let collapsed = $state<Record<string, boolean>>({});
  let archivedOpen = $state(false);
  type SidebarMenu =
    | {
        kind: 'thread';
        x: number;
        y: number;
        connection: string;
        workspace: string;
        threadId: string;
        title: string;
        archived: boolean;
        running: boolean;
        hasWorktree: boolean;
        isChat: boolean;
      }
    | {
        kind: 'workspace';
        x: number;
        y: number;
        connection: string;
        workspace: string;
        workspaceName: string;
        threadCount: number;
        running: boolean;
        isChat: boolean;
      };

  let menu = $state<SidebarMenu | undefined>();

  /** What a thread's menu acts on, as the row knows it. */
  type ThreadTarget = {
    connection: string;
    workspace: string;
    threadId: string;
    title: string;
    status: string;
    hasWorktree: boolean;
    isChat: boolean;
  };

  const isBusy = (s: string) => s === 'running' || s === 'awaiting_approval';

  function openThreadMenu(e: MouseEvent, t: ThreadTarget, fromButton = false): void {
    if (!fromButton) e.preventDefault();
    e.stopPropagation();
    const r = fromButton ? (e.currentTarget as HTMLElement).getBoundingClientRect() : undefined;
    menu = {
      ...t,
      kind: 'thread',
      x: r ? r.left : e.clientX,
      y: r ? r.bottom : e.clientY,
      archived: t.status === 'archived',
      running: isBusy(t.status),
    };
  }

  function openWorkspaceMenu(
    e: MouseEvent,
    connection: string,
    workspace: string,
    workspaceName: string,
    allThreads: { status: string }[],
    isChat: boolean,
  ) {
    e.preventDefault();
    e.stopPropagation();
    menu = {
      kind: 'workspace',
      x: e.clientX,
      y: e.clientY,
      connection,
      workspace,
      workspaceName,
      threadCount: allThreads.length,
      running: allThreads.some((t) => isBusy(t.status)),
      isChat,
    };
  }

  function confirmDeleteThread(m: Extract<SidebarMenu, { kind: 'thread' }>) {
    const noun = m.isChat ? 'chat' : 'task';
    kernel.confirm({
      title: `Delete ${noun} “${m.title}”?`,
      message: m.hasWorktree
        ? 'This permanently deletes this task and its history, and removes its managed worktree folder if no other task uses it.'
        : `This permanently deletes this ${noun} and its message history.`,
      confirmLabel: `Delete ${noun}`,
      tone: 'danger',
      onConfirm: async () => {
        await kernel.deleteThread(m.connection, m.workspace, m.threadId);
      },
    });
  }

  function confirmDeleteWorkspace(m: Extract<SidebarMenu, { kind: 'workspace' }>) {
    const plural = (n: number, s: string) => `${n} ${n === 1 ? s : `${s}s`}`;
    kernel.confirm({
      title: m.isChat ? 'Delete all chats?' : `Delete project “${m.workspaceName}”?`,
      message: m.isChat
        ? m.threadCount > 0
          ? `This permanently deletes all ${plural(m.threadCount, 'chat')} (including archived) on this core.`
          : 'This removes the Chats group from the sidebar until you start a new chat.'
        : m.threadCount > 0
          ? `This permanently deletes “${m.workspaceName}” and all ${plural(m.threadCount, 'task')} (including archived) and any managed worktrees created for them in Kumikit. Your project files on disk will not be touched.`
          : `This removes “${m.workspaceName}” from Kumikit. Your project files on disk will not be touched.`,
      confirmLabel: m.isChat ? 'Delete chats' : 'Delete project',
      tone: 'danger',
      onConfirm: async () => {
        await kernel.deleteWorkspace(m.connection, m.workspace);
      },
    });
  }

  const menuItems = $derived.by((): ContextMenuItem[] => {
    const m = menu;
    if (!m) return [];
    const del = (id: string, onSelect: () => void, disabled = false): ContextMenuItem => ({
      id,
      label: 'Delete',
      icon: 'trash',
      tone: 'danger',
      disabled,
      onSelect,
    });
    if (m.kind === 'workspace') return [del('delete-workspace', () => confirmDeleteWorkspace(m), m.running)];
    if (m.archived) {
      return [
        {
          id: 'unarchive',
          label: 'Unarchive',
          icon: 'archive-restore',
          onSelect: () => void kernel.unarchiveThread(m.connection, m.workspace, m.threadId),
        },
        del('delete', () => confirmDeleteThread(m)),
      ];
    }
    return [
      {
        id: 'rename',
        label: 'Rename',
        icon: 'pencil',
        disabled: m.running,
        onSelect: () =>
          kernel.renameThread({ connection: m.connection, workspace: m.workspace, thread: m.threadId }, m.title),
      },
      {
        id: 'archive',
        label: 'Archive',
        icon: 'archive',
        disabled: m.running,
        onSelect: () => void kernel.archiveThread(m.connection, m.workspace, m.threadId),
      },
      del('delete', () => confirmDeleteThread(m), m.running),
    ];
  });

  // Sidebar sections get the active core's connection. The props change only when that
  // core or workspace does: a new object on every render would remount every section on
  // any change.
  const activeScope = $derived(`${kernel.connection.id}/${kernel.activeWorkspace?.workspace ?? ''}`);
  const sectionProps = $derived.by(() => {
    void activeScope;
    return untrack(() => kernel.workspaceProps());
  });

  let sectionMenu = $state<{ x: number; y: number; key: string } | undefined>();
  const sectionMenuItems = $derived(sectionMenu ? moveItems(kernel, sectionMenu.key) : []);

  const statusText: Record<string, string> = {
    awaiting_approval: 'waiting for approval',
    limited: 'usage limit reached',
  };
  const connText: Record<string, string> = {
    mismatch: 'different version',
    unauthorized: 'needs pairing',
    certificate_changed: 'certificate changed',
  };
  const coreTitle = (c: CoreConnection) => (c.hello ? `Core ${c.hello.core.version} on ${c.hello.core.name}` : c.label);

  const normalizedQuery = $derived(query.trim().toLowerCase());
  const matchesFilter = (text: string) => !normalizedQuery || text.toLowerCase().includes(normalizedQuery);
  const isWorkspaceOpen = (connId: string, wsId: string) => {
    const key = `${connId}/${wsId}`;
    return key in collapsed ? !collapsed[key] : kernel.allTabs.some((t) => t.connection === connId && t.workspace === wsId);
  };
  const toggleCollapsed = (key: string, open: boolean) => (collapsed = { ...collapsed, [key]: open });
  const threadLabel = (t: Thread, isChat: boolean) =>
    t.title ?? `${isChat ? 'Chat' : 'Task'} ${t.created.slice(0, 16).replace('T', ' ')}`;

  const wsSideThreads = (conn: CoreConnection, wsId: string) =>
    Object.values(conn.sideThreads).filter((t) => t.workspace === wsId);

  /** Groups threads into roots and parent->children map (children sorted by created ascending). */
  function groupThreads(list: Thread[], preferTopFirst = false) {
    const ids = new Set(list.map((t) => t.id));
    const children = new Map<string, Thread[]>();
    const roots: Thread[] = [];
    const orphans: Thread[] = [];
    for (const t of list) {
      if (t.parent && t.parent !== t.id && ids.has(t.parent)) {
        const kids = children.get(t.parent);
        if (kids) kids.push(t);
        else children.set(t.parent, [t]);
      } else if (preferTopFirst && t.side) {
        orphans.push(t);
      } else {
        roots.push(t);
      }
    }
    for (const kids of children.values()) {
      kids.sort((a, b) => a.created.localeCompare(b.created) || a.id.localeCompare(b.id));
    }
    if (orphans.length > 0) {
      orphans.sort((a, b) => b.updated.localeCompare(a.updated));
      roots.push(...orphans);
    }
    return { roots, children };
  }

  /** Builds a workspace's active thread tree: top-level threads plus nested spawned/side
   * threads grouped by parent (created ascending so parallel workers don't jump around). */
  function workspaceTree(conn: CoreConnection, wsId: string) {
    const allTop = conn.threads[wsId] ?? [];
    const allSides = wsSideThreads(conn, wsId);
    const active = [...allTop, ...allSides].filter((t) => t.status !== 'archived');
    const { roots, children } = groupThreads(active, true);
    return {
      roots,
      children,
      allThreads: [...allTop, ...allSides],
      totalActive: active.length,
    };
  }

  function branchMatches(
    t: Thread,
    wsName: string,
    isChat: boolean,
    children: Map<string, Thread[]>,
    extra = '',
    seen = new Set<string>(),
  ): boolean {
    if (!normalizedQuery) return true;
    if (seen.has(t.id)) return false;
    seen.add(t.id);
    if (matchesFilter(`${threadLabel(t, isChat)} ${wsName} ${extra}`)) return true;
    for (const child of children.get(t.id) ?? []) {
      if (branchMatches(child, wsName, isChat, children, extra, seen)) return true;
    }
    return false;
  }

  function shortTime(iso: string): string {
    return iso.slice(5, 16).replace('T', ' ');
  }

  function providerOf(conn: CoreConnection, id: string) {
    return conn.providers.find((x) => x.id === id) ?? { name: id.split('/').pop() || id, icon: undefined };
  }

  const statusRank = ['awaiting_approval', 'running', 'limited', 'failed', 'idle'];
  const rankOf = (s: string) => {
    const i = statusRank.indexOf(s);
    return i < 0 ? 9 : i;
  };

  type FlatItem = {
    conn: CoreConnection;
    wsId: string;
    wsName: string;
    isChat: boolean;
    id: string;
    title: string;
    status: string;
    created: string;
    provider: string;
    worktreePath?: string | undefined;
    parentTitle?: string | undefined;
  };

  type TreeCtx = {
    conn: CoreConnection;
    wsId: string;
    wsName: string;
    isChat: boolean;
    currentWs: boolean;
    children: Map<string, Thread[]>;
  };

  type ArchivedRoot = TreeCtx & { thread: Thread };

  /** Active (flat) and archived thread trees across every core and workspace. */
  const flatLists = $derived.by(() => {
    const active: FlatItem[] = [];
    const archRoots: ArchivedRoot[] = [];
    let archivedCount = 0;
    let filteredArchivedCount = 0;
    for (const conn of kernel.connections) {
      for (const ws of conn.workspaces) {
        const isChat = ws.kind === 'chat';
        const combined = [...(conn.threads[ws.id] ?? []), ...wsSideThreads(conn, ws.id)];
        const byId = new Map<string, Thread>(combined.map((t) => [t.id, t]));
        const wsArchived: Thread[] = [];
        for (const t of combined) {
          const title = threadLabel(t, isChat);
          if (t.status === 'archived') {
            wsArchived.push(t);
            archivedCount++;
            if (!normalizedQuery || matchesFilter(`${title} ${ws.name} ${conn.label}`)) filteredArchivedCount++;
            continue;
          }
          const parent = t.parent ? byId.get(t.parent) : undefined;
          const parentTitle = parent ? threadLabel(parent, isChat) : undefined;
          if (!matchesFilter(`${title} ${parentTitle ?? ''} ${ws.name} ${conn.label}`)) continue;
          active.push({
            conn,
            wsId: ws.id,
            wsName: ws.name,
            isChat,
            id: t.id,
            title,
            status: t.status,
            created: t.created,
            provider: t.provider,
            worktreePath: t.worktreePath,
            parentTitle,
          });
        }
        if (wsArchived.length > 0) {
          wsArchived.sort((a, b) => b.updated.localeCompare(a.updated));
          const { roots, children } = groupThreads(wsArchived);
          const currentWs = kernel.activeTab?.connection === conn.id && kernel.activeTab?.workspace === ws.id;
          for (const thread of roots) {
            archRoots.push({ conn, wsId: ws.id, wsName: ws.name, isChat, currentWs, thread, children });
          }
        }
      }
    }
    active.sort((a, b) => rankOf(a.status) - rankOf(b.status) || b.created.localeCompare(a.created));
    archRoots.sort((a, b) => b.thread.updated.localeCompare(a.thread.updated));
    return { active, archRoots, archivedCount, filteredArchivedCount };
  });

  const flatThreads = $derived(flatLists.active);
  const filteredArchivedRoots = $derived(
    flatLists.archRoots.filter((r) => branchMatches(r.thread, r.wsName, r.isChat, r.children, r.conn.label)),
  );
  const showArchivedItems = $derived(
    archivedOpen || (normalizedQuery.length > 0 && filteredArchivedRoots.length > 0),
  );

  function onFilterKey(e: KeyboardEvent) {
    if (!isComposing(e) && e.key === 'Escape') {
      query = '';
      filterOpen = false;
    }
  }
</script>

<nav class="sidebar" aria-label="Workspaces">
  {#snippet provIcon(conn: CoreConnection, id: string)}
    {@const prov = providerOf(conn, id)}
    <ProviderIcon name={prov.name} icon={prov.icon} />
  {/snippet}
  {#snippet moreBtn(target: ThreadTarget)}
    <button
      type="button"
      class="kk-icon-btn row-more"
      aria-label="Thread actions"
      aria-haspopup="menu"
      title="Thread actions"
      onclick={(e) => openThreadMenu(e, target, true)}
    >
      <Icon name="more" size={13} />
    </button>
  {/snippet}
  {#snippet threadNode(ctx: TreeCtx, t: Thread, ancestors: Set<string>, archivedRoot = false)}
    {@const archived = t.status === 'archived'}
    {@const here = ctx.currentWs && kernel.activeThread?.thread === t.id}
    {@const tLabel = threadLabel(t, ctx.isChat)}
    {@const target: ThreadTarget = { connection: ctx.conn.id, workspace: ctx.wsId, threadId: t.id, title: tLabel, status: t.status, hasWorktree: Boolean(t.worktreePath), isChat: ctx.isChat }}
    {@const extra = archived ? ctx.conn.label : ''}
    {@const selfMatches = !normalizedQuery || matchesFilter(`${tLabel} ${ctx.wsName} ${extra}`)}
    {@const rawKids = (ctx.children.get(t.id) ?? []).filter((c) => !ancestors.has(c.id))}
    {@const kids = selfMatches ? rawKids : rawKids.filter((c) => branchMatches(c, ctx.wsName, ctx.isChat, ctx.children, extra))}
    {@const hasKids = kids.length > 0}
    {@const tKey = `t:${ctx.conn.id}/${t.id}`}
    {@const kidsOpen = hasKids && (normalizedQuery ? true : !collapsed[tKey])}
    {@const nextAncestors = hasKids ? new Set([...ancestors, t.id]) : ancestors}
    <li class="row" class:current={here} class:has-children={hasKids} data-thread-id={t.id}>
      <div class="row-line" class:current={here}>
        {#if hasKids}
          <button
            type="button"
            class="disclosure thread-disclosure"
            aria-label={kidsOpen ? `Collapse spawned threads under ${tLabel}` : `Expand spawned threads under ${tLabel}`}
            aria-expanded={kidsOpen}
            onclick={() => toggleCollapsed(tKey, !collapsed[tKey])}
          >
            <Icon name={kidsOpen ? 'chevron-down' : 'chevron-right'} size={11} />
          </button>
        {/if}
        <button
          type="button"
          class="thread"
          class:archived-thread={archived}
          class:current={here}
          data-status={t.status}
          aria-current={here ? 'page' : undefined}
          title={archived ? `${tLabel} · ${ctx.wsName}` : t.worktreePath ? `${tLabel} (Worktree: ${t.worktreePath})` : tLabel}
          onclick={() => kernel.openTab(ctx.conn.id, ctx.wsId, t.id)}
          oncontextmenu={(e) => openThreadMenu(e, target)}
        >
          {@render provIcon(ctx.conn, t.provider)}
          {#if archived && ctx.isChat}
            <span class="chat-mark" aria-hidden="true"><Icon name="message" size={11} /></span>
          {:else if t.worktreePath}
            <span class="wt-mark" aria-hidden="true"><Icon name="worktree" size={11} /></span>
          {/if}
          <span class="title">{tLabel}</span>
          {#if hasKids && !kidsOpen}
            <span class="count" aria-hidden="true">{kids.length}</span>
          {/if}
          {#if archivedRoot}<span class="ws-tag">{ctx.wsName}</span>{/if}
          <span class="kk-sr-only">, {statusText[t.status] ?? t.status}</span>
        </button>
        {@render moreBtn(target)}
      </div>
      {#if hasKids && kidsOpen}
        <ul class="subthreads" aria-label={`Spawned threads under ${tLabel}`}>
          {#each kids as child (child.id)}
            {@render threadNode(ctx, child, nextAncestors)}
          {/each}
        </ul>
      {/if}
    </li>
  {/snippet}
  <div class="bar">
    <div class="views" role="group" aria-label="Sidebar view">
      <button
        type="button"
        class="kk-icon-btn"
        class:active={kernel.leftSidebarView === 'workspaces'}
        aria-label="Workspaces tree"
        aria-pressed={kernel.leftSidebarView === 'workspaces'}
        title="Workspaces and threads tree"
        onclick={() => kernel.setLeftSidebarView('workspaces')}
      >
        <Icon name="folder" size={13} />
      </button>
      <button
        type="button"
        class="kk-icon-btn"
        class:active={kernel.leftSidebarView === 'threads'}
        aria-label="All threads"
        aria-pressed={kernel.leftSidebarView === 'threads'}
        title="Active and recent threads across workspaces"
        onclick={() => kernel.setLeftSidebarView('threads')}
      >
        <Icon name="layers" size={13} />
      </button>
    </div>
    <span class="spacer"></span>
    <button
      type="button"
      class="kk-icon-btn"
      class:active={filterOpen || query.length > 0}
      aria-label="Filter workspaces and threads"
      aria-pressed={filterOpen}
      title="Filter workspaces and threads"
      onclick={() => {
        filterOpen = !filterOpen;
        if (!filterOpen) query = '';
      }}
    >
      <Icon name="search" size={13} />
    </button>
    {#if kernel.platform.profiles.editable}
      <button
        type="button"
        class="kk-icon-btn"
        aria-label="Add a core…"
        title="Add or manage remote cores"
        onclick={() => (kernel.main = { kind: 'cores' })}
      >
        <Icon name="server" size={13} />
      </button>
    {/if}
  </div>

  {#if filterOpen}
    <div class="filter">
      <input
        class="kk-input filter-input"
        type="search"
        placeholder="Filter workspaces or threads…"
        aria-label="Filter workspaces or threads"
        bind:value={query}
        onkeydown={onFilterKey}
      />
    </div>
  {/if}

  <div class="scroll">
    {#if kernel.leftSidebarView === 'threads'}
      <ul class="flat-list">
        {#each flatThreads as item (`${item.conn.id}/${item.wsId}/${item.id}`)}
          {@const here =
            kernel.activeTab?.connection === item.conn.id &&
            kernel.activeTab?.workspace === item.wsId &&
            kernel.activeThread?.thread === item.id}
          {@const target: ThreadTarget = { connection: item.conn.id, workspace: item.wsId, threadId: item.id, title: item.title, status: item.status, hasWorktree: Boolean(item.worktreePath), isChat: item.isChat }}
          <li class="row" class:current={here}>
            <button
              type="button"
              class="thread flat-thread"
              class:current={here}
              data-status={item.status}
              aria-current={here ? 'page' : undefined}
              onclick={() => kernel.openTab(item.conn.id, item.wsId, item.id)}
              oncontextmenu={(e) => openThreadMenu(e, target)}
            >
              {@render provIcon(item.conn, item.provider)}
              <span class="thread-main">
                <span class="title-row">
                  {#if item.isChat}
                    <span class="chat-mark" title="Chat"><Icon name="message" size={11} /></span>
                  {:else if item.worktreePath}
                    <span class="wt-mark" title={`Worktree: ${item.worktreePath}`}><Icon name="worktree" size={11} /></span>
                  {/if}
                  <span class="title">{item.title}</span>
                </span>
                <span class="meta">{item.parentTitle ? `↳ ${item.parentTitle}` : (item.isChat ? 'Chat' : item.wsName)} · {shortTime(item.created)}</span>
              </span>
              <span class="kk-sr-only">, {statusText[item.status] ?? item.status}</span>
            </button>
            {@render moreBtn(target)}
          </li>
        {:else}
          <li class="kk-muted none">No active threads yet.</li>
        {/each}
      </ul>
    {:else}
      {#each kernel.connections as conn (conn.id)}
        {@const orderedWorkspaces = [
          ...conn.workspaces.filter((w) => w.kind === 'chat'),
          ...conn.workspaces.filter((w) => w.kind !== 'chat'),
        ]}
        <section class="core" aria-label={conn.label} data-core={conn.id}>
          <div class="head">
            <span
              class="core-icon"
              class:connected={conn.status === 'ready'}
              data-core-status={conn.status === 'ready' ? 'connected' : 'disconnected'}
              aria-hidden="true"
            >
              <Icon name="server" size={13} />
            </span>
            <span class="name" title={coreTitle(conn)}>{conn.label}</span>
            {#if conn.status !== 'ready'}
              <span class="state {conn.status}" role="status">{connText[conn.status] ?? conn.status}</span>
            {/if}
            <div class="head-actions">
              <button
                type="button"
                class="kk-icon-btn"
                aria-label="New chat"
                title={`New chat on ${conn.label}`}
                onclick={() => void kernel.startNewChat(conn.id)}
                disabled={!conn.ready}
              >
                <Icon name="message-plus" size={13} />
              </button>
              <button
                type="button"
                class="kk-icon-btn"
                aria-label="Open folder…"
                title={`Open project folder on ${conn.label}`}
                onclick={() => kernel.openWorkspaceFolder(conn.id)}
                disabled={!conn.ready}
              >
                <Icon name="folder-plus" size={13} />
              </button>
            </div>
          </div>
          {#each orderedWorkspaces as ws (ws.id)}
            {@const isChat = ws.kind === 'chat'}
            {@const tree = workspaceTree(conn, ws.id)}
            {@const filteredRoots = tree.roots.filter((t) => branchMatches(t, ws.name, isChat, tree.children))}
            {@const showWs = !normalizedQuery || matchesFilter(ws.name) || filteredRoots.length > 0}
            {#if showWs}
              {@const expanded = normalizedQuery ? true : isWorkspaceOpen(conn.id, ws.id)}
              {@const current = kernel.activeTab?.connection === conn.id && kernel.activeTab?.workspace === ws.id}
              <section class="ws-group" aria-label={ws.name}>
                <div
                  class="ws-row"
                  class:current
                  role="group"
                  aria-label={ws.name}
                  oncontextmenu={(e) => openWorkspaceMenu(e, conn.id, ws.id, ws.name, tree.allThreads, isChat)}
                >
                  <button
                    type="button"
                    class="disclosure"
                    aria-label={expanded ? `Collapse ${ws.name}` : `Expand ${ws.name}`}
                    aria-expanded={expanded}
                    onclick={() => toggleCollapsed(`${conn.id}/${ws.id}`, expanded)}
                  >
                    <Icon name={expanded ? 'chevron-down' : 'chevron-right'} size={12} />
                  </button>
                  <button
                    type="button"
                    class="ws"
                    title={isChat ? 'Chats (no project folder required)' : ws.root}
                    onclick={() => kernel.openTab(conn.id, ws.id)}
                  >
                    {#if isChat}
                      <span class="chat-mark" aria-hidden="true"><Icon name="message" size={12} /></span>
                    {/if}
                    <span class="ws-name">{ws.name}</span>
                    {#if tree.totalActive > 0}
                      <span class="count" aria-hidden="true">{tree.totalActive}</span>
                    {/if}
                  </button>
                  <button
                    type="button"
                    class="kk-icon-btn ws-add"
                    aria-label={isChat ? 'New chat' : `New task in ${ws.name}`}
                    title={isChat ? 'New chat' : `New task in ${ws.name}`}
                    disabled={!conn.ready}
                    onclick={() => kernel.startDraftThread({ connection: conn.id, workspace: ws.id })}
                  >
                    <Icon name="plus" size={12} />
                  </button>
                </div>
                {#if expanded}
                  {@const wsCtx: TreeCtx = { conn, wsId: ws.id, wsName: ws.name, isChat, currentWs: current, children: tree.children }}
                  <ul>
                    {#each filteredRoots as t (t.id)}
                      {@render threadNode(wsCtx, t, new Set())}
                    {:else}
                      <li class="kk-muted none">{isChat ? 'No chats yet' : 'No tasks yet'}</li>
                    {/each}
                  </ul>
                {/if}
              </section>
            {/if}
          {:else}
            {#if conn.ready}<p class="kk-muted none">Open a project folder for tasks, or start a new chat.</p>{/if}
          {/each}
        </section>
      {/each}
    {/if}

    {#each kernel.slotsIn('sidebar.section') as entry (entry)}
      {@const key = `${entry.plugin}/${entry.contribution.id}`}
      <section class="plugin-section" aria-label={entry.contribution.title}>
        <div class="plugin-head">
          <h2>{entry.contribution.title}</h2>
          {#if kernel.moveTargets(key).length > 0}
            <button
              type="button"
              class="kk-icon-btn"
              aria-label={`More actions for ${entry.contribution.title}`}
              aria-haspopup="menu"
              title="Move to…"
              onclick={(e) => {
                const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
                sectionMenu = { x: r.left, y: r.bottom, key };
              }}
            >
              <Icon name="more" size={12} />
            </button>
          {/if}
        </div>
        <div class="plugin-body">
          <SlotHost plugin={entry.plugin} contribution={entry.contribution} props={sectionProps} slots={kernel.slots} />
        </div>
      </section>
    {/each}
  </div>

  {#if flatLists.archivedCount > 0}
    <section class="archived-section" aria-label="Archived threads">
      <button
        type="button"
        class="archived-toggle"
        aria-expanded={showArchivedItems}
        onclick={() => (archivedOpen = !archivedOpen)}
      >
        <Icon name={showArchivedItems ? 'chevron-down' : 'chevron-right'} size={12} />
        <Icon name="archive" size={12} />
        <span class="archived-label">Archived</span>
        <span class="count">{flatLists.filteredArchivedCount}</span>
      </button>
      {#if showArchivedItems}
        <ul class="archived-list">
          {#each filteredArchivedRoots as r (`${r.conn.id}/${r.wsId}/${r.thread.id}`)}
            {@render threadNode(r, r.thread, new Set(), true)}
          {:else}
            <li class="kk-muted none">No matching archived threads</li>
          {/each}
        </ul>
      {/if}
    </section>
  {/if}
</nav>

{#if menu}
  <ContextMenu
    x={menu.x}
    y={menu.y}
    label={menu.kind === 'workspace' ? 'Project actions' : 'Thread actions'}
    items={menuItems}
    onClose={() => (menu = undefined)}
  />
{/if}

{#if sectionMenu}
  <ContextMenu
    x={sectionMenu.x}
    y={sectionMenu.y}
    label="Section actions"
    items={sectionMenuItems}
    onClose={() => (sectionMenu = undefined)}
  />
{/if}

<style>
  .sidebar {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
    background: var(--kk-surface-frame, Canvas);
    font-size: var(--kk-font-size-small, small);
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 2px;
    height: 30px;
    padding: 0 6px;
    border-bottom: 1px solid var(--kk-border-subtle, CanvasText);
    flex: none;
  }
  .views {
    display: flex;
    align-items: center;
    gap: 2px;
  }
  .spacer {
    flex: 1;
  }
  .filter {
    padding: 6px 8px 4px;
    flex: none;
  }
  .filter-input {
    padding: 4px 8px;
    font-size: var(--kk-font-size-small, small);
  }
  .scroll {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: 6px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .core {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .core + .core {
    padding-top: 8px;
    border-top: 1px solid var(--kk-border-subtle, CanvasText);
  }
  .head {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 2px 4px;
    color: var(--kk-text-secondary, CanvasText);
  }
  .head-actions {
    display: flex;
    align-items: center;
    gap: 2px;
    flex: none;
  }
  .core-icon {
    display: inline-flex;
    align-items: center;
    color: var(--kk-state-danger, CanvasText);
    flex: none;
  }
  .core-icon.connected {
    color: var(--kk-state-success, Highlight);
  }
  .chat-mark {
    display: inline-flex;
    align-items: center;
    color: var(--kk-text-secondary, CanvasText);
    flex: none;
  }
  .name {
    flex: 1;
    font-weight: var(--kk-font-weight-strong, bold);
    letter-spacing: 0.02em;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .state {
    font-size: var(--kk-font-size-small, small);
    color: var(--kk-state-warning, CanvasText);
  }
  .ws-group {
    display: flex;
    flex-direction: column;
    gap: 1px;
  }
  .ws-row {
    display: flex;
    align-items: center;
    gap: 2px;
    border-radius: var(--kk-radius-small, 0);
  }
  .ws-row:hover {
    background: var(--kk-surface-hover, Canvas);
  }
  .ws-row.current {
    background: var(--kk-surface-selected, Highlight);
  }
  .disclosure {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 20px;
    height: 24px;
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--kk-text-muted, GrayText);
    cursor: pointer;
    flex: none;
  }
  .disclosure:hover {
    color: var(--kk-text-primary, CanvasText);
  }
  .ws {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: 1;
    min-width: 0;
    height: 26px;
    padding: 0 4px 0 0;
    border: 0;
    background: transparent;
    text-align: left;
    font-weight: var(--kk-font-weight-strong, bold);
    color: var(--kk-text-primary, CanvasText);
    cursor: pointer;
  }
  .ws-name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    flex: 1;
  }
  .count {
    color: var(--kk-text-muted, GrayText);
    font-weight: var(--kk-font-weight-normal, normal);
  }
  .ws-add {
    width: 22px;
    min-width: 22px;
    height: 22px;
    opacity: 0;
  }
  .ws-row:hover .ws-add,
  .ws-row:focus-within .ws-add,
  .ws-row.current .ws-add {
    opacity: 1;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0 0 0 14px;
    display: flex;
    flex-direction: column;
    gap: 1px;
  }
  .flat-list {
    padding: 0;
    gap: 2px;
  }
  .thread {
    display: flex;
    align-items: center;
    gap: 7px;
    width: 100%;
    padding: 4px 8px;
    border: 0;
    border-radius: var(--kk-radius-small, 0);
    background: transparent;
    text-align: left;
    color: var(--kk-text-secondary, CanvasText);
    cursor: pointer;
  }
  .thread:hover {
    background: var(--kk-surface-hover, Canvas);
    color: var(--kk-text-primary, CanvasText);
  }
  .thread.current {
    background: var(--kk-surface-selected, Highlight);
    color: var(--kk-text-primary, CanvasText);
  }
  .row {
    display: flex;
    flex-direction: column;
    border-radius: var(--kk-radius-small, 0);
  }
  .flat-list .row {
    flex-direction: row;
    align-items: center;
    gap: 2px;
  }
  .row-line {
    display: flex;
    align-items: center;
    gap: 2px;
    border-radius: var(--kk-radius-small, 0);
  }
  .row-line > .thread,
  .flat-list .row > .thread {
    flex: 1;
    min-width: 0;
    width: auto;
  }
  .thread-disclosure {
    width: 16px;
    height: 22px;
  }
  .subthreads {
    margin: 1px 0 2px 10px;
    padding: 0 0 0 8px;
    border-left: 1px solid var(--kk-border-subtle, CanvasText);
  }
  .row-more {
    width: 22px;
    min-width: 22px;
    height: 22px;
    flex: none;
    opacity: 0;
  }
  .row-line:hover .row-more,
  .row-line:focus-within .row-more,
  .row-line.current .row-more,
  .flat-list .row:hover .row-more,
  .flat-list .row:focus-within .row-more,
  .flat-list .row.current .row-more {
    opacity: 1;
  }
  .flat-thread {
    align-items: flex-start;
    padding: 6px 8px;
  }
  .thread :global(.kk-provider-icon) {
    width: 14px;
    height: 14px;
  }
  .flat-thread :global(.kk-provider-icon) {
    margin-top: 2px;
  }
  .archived-thread :global(.kk-provider-icon) {
    opacity: 0.7;
  }
  .thread[data-status='running'] .title {
    color: var(--kk-state-info, Highlight);
  }
  .thread[data-status='awaiting_approval'] .title,
  .thread[data-status='limited'] .title {
    color: var(--kk-state-warning, Mark);
  }
  .thread[data-status='failed'] .title {
    color: var(--kk-state-danger, CanvasText);
  }
  .thread-main {
    display: flex;
    flex-direction: column;
    min-width: 0;
    flex: 1;
  }
  .title {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .meta {
    color: var(--kk-text-muted, GrayText);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .none {
    padding: 4px 8px;
    margin: 0;
  }
  .plugin-section {
    padding-top: 8px;
    border-top: 1px solid var(--kk-border-subtle, CanvasText);
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .plugin-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 4px;
  }
  .plugin-section h2 {
    margin: 0 4px;
    font-size: var(--kk-font-size-small, small);
    color: var(--kk-text-secondary, CanvasText);
  }
  .plugin-body {
    min-height: 160px;
    display: flex;
    flex-direction: column;
  }
  .title-row {
    display: flex;
    align-items: center;
    gap: 5px;
    min-width: 0;
  }
  .wt-mark {
    display: inline-flex;
    align-items: center;
    color: var(--kk-accent, Highlight);
    flex: none;
  }
  .archived-section {
    flex: none;
    border-top: 1px solid var(--kk-border-subtle, CanvasText);
    padding: 4px 6px 6px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    max-height: 40%;
  }
  .archived-toggle {
    display: flex;
    align-items: center;
    gap: 6px;
    width: 100%;
    height: 26px;
    padding: 0 4px;
    border: 0;
    border-radius: var(--kk-radius-small, 0);
    background: transparent;
    color: var(--kk-text-secondary, CanvasText);
    font-size: var(--kk-font-size-small, small);
    font-weight: var(--kk-font-weight-strong, bold);
    text-align: left;
    cursor: pointer;
  }
  .archived-toggle:hover {
    background: var(--kk-surface-hover, ButtonFace);
    color: var(--kk-text-primary, CanvasText);
  }
  .archived-label {
    flex: 1;
  }
  /* The rows' menu buttons sit at the right edge. A classic scrollbar takes its own gutter
     (`scrollbar-gutter`), but an overlay scrollbar (WebKitGTK, macOS) is drawn on top of the
     content, so the right padding keeps the buttons clear of it. */
  .archived-list {
    padding: 0 12px 0 0;
    overflow: auto;
    scrollbar-gutter: stable;
    max-height: 200px;
  }
  .archived-thread {
    color: var(--kk-text-muted, GrayText);
  }
  .ws-tag {
    margin-left: auto;
    padding: 0 5px;
    border-radius: var(--kk-radius-small, 0);
    background: var(--kk-surface-raised, Canvas);
    color: var(--kk-text-muted, GrayText);
    flex: none;
    max-width: 84px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
