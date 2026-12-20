<!-- Minimal 16px stroke SVG icons (`currentColor`). Purely decorative; callers provide
     accessible labels and tooltips. -->
<script module lang="ts">
  export type IconName =
    | 'sidebar-left'
    | 'sidebar-right'
    | 'split-h'
    | 'split-v'
    | 'folder-plus'
    | 'folder'
    | 'plus'
    | 'message'
    | 'message-plus'
    | 'chevron-right'
    | 'chevron-down'
    | 'settings'
    | 'plugins'
    | 'server'
    | 'command'
    | 'sun'
    | 'moon'
    | 'x'
    | 'stop'
    | 'layers'
    | 'search'
    | 'arrow-left'
    | 'arrow-up'
    | 'home'
    | 'panel'
    | 'archive'
    | 'archive-restore'
    | 'trash'
    | 'pencil'
    | 'more'
    | 'worktree'
    | 'win-minimize'
    | 'win-maximize'
    | 'win-restore';

  const BOX = 'M3.5 2.25h9A1.75 1.75 0 0 1 14.25 4v8A1.75 1.75 0 0 1 12.5 13.75h-9A1.75 1.75 0 0 1 1.75 12V4A1.75 1.75 0 0 1 3.5 2.25Z';
  const FOLDER = 'M1.75 4.25A1.25 1.25 0 0 1 3 3h2.8l1.3 1.5H13A1.25 1.25 0 0 1 14.25 5.75v6A1.25 1.25 0 0 1 13 13H3a1.25 1.25 0 0 1-1.25-1.25Z';
  const MSG = 'M2.25 3.75A1.5 1.5 0 0 1 3.75 2.25h8.5a1.5 1.5 0 0 1 1.5 1.5v6.5a1.5 1.5 0 0 1-1.5 1.5H6.25L3 14v-2.25H3.75a1.5 1.5 0 0 1-1.5-1.5Z';
  const ARCHIVE_BOX = 'M2.9 2.75h10.2a.9.9 0 0 1 .9.9v1.2a.9.9 0 0 1-.9.9H2.9a.9.9 0 0 1-.9-.9v-1.2a.9.9 0 0 1 .9-.9ZM3.25 5.75v6.5a1.25 1.25 0 0 0 1.25 1.25h7a1.25 1.25 0 0 0 1.25-1.25v-6.5';

  const PATHS: Partial<Record<IconName, string>> = {
    'sidebar-left': `${BOX}M6 2.25v11.5`,
    'sidebar-right': `${BOX}M10 2.25v11.5`,
    'split-h': `${BOX}M8 2.25v11.5`,
    'split-v': `${BOX}M1.75 8h12.5`,
    'folder-plus': `${FOLDER}M8 7v3.5M6.25 8.75h3.5`,
    folder: FOLDER,
    plus: 'M8 3v10M3 8h10',
    message: MSG,
    'message-plus': `${MSG}M8 5v4M6 7h4`,
    'chevron-right': 'M6 4l4 4-4 4',
    'chevron-down': 'M4 6l4 4 4-4',
    settings: 'M2.5 4.5h1.6M6.9 4.5h6.6M6.9 4.5a1.4 1.4 0 1 1-2.8 0 1.4 1.4 0 0 1 2.8 0ZM2.5 8h6.6M11.9 8h1.6M11.9 8a1.4 1.4 0 1 1-2.8 0 1.4 1.4 0 0 1 2.8 0ZM2.5 11.5h2.6M7.9 11.5h5.6M7.9 11.5a1.4 1.4 0 1 1-2.8 0 1.4 1.4 0 0 1 2.8 0Z',
    more: 'M3.5 8h.01M8 8h.01M12.5 8h.01',
    plugins: 'M5.5 2.5h5v2.25a1.25 1.25 0 1 1 0 2.5V9.5h2.25a1.25 1.25 0 1 1 0 2.5v1.5h-7.25v-2.25a1.25 1.25 0 1 0 0-2.5V2.5Z',
    server: 'M3 2.5h10a1 1 0 0 1 1 1v2.25a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1V3.5a1 1 0 0 1 1-1ZM3 9.25h10a1 1 0 0 1 1 1v2.25a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1V10.25a1 1 0 0 1 1-1ZM4.5 4.6h.05M4.5 11.35h.05',
    command: 'M5.5 5.5v5M10.5 5.5v5M5.5 5.5h5M5.5 10.5h5M5.5 5.5a1.75 1.75 0 1 1 0-3.5 1.75 1.75 0 0 1 0 3.5ZM10.5 5.5a1.75 1.75 0 1 0 0-3.5 1.75 1.75 0 0 0 0 3.5ZM5.5 10.5a1.75 1.75 0 1 0 0 3.5 1.75 1.75 0 0 0 0-3.5ZM10.5 10.5a1.75 1.75 0 1 1 0 3.5 1.75 1.75 0 0 1 0-3.5Z',
    sun: 'M10.75 8a2.75 2.75 0 1 1-5.5 0 2.75 2.75 0 0 1 5.5 0ZM8 1.5V3M8 13v1.5M1.5 8H3M13 8h1.5M3.4 3.4l1.1 1.1M11.5 11.5l1.1 1.1M12.6 3.4l-1.1 1.1M4.5 11.5l-1.1 1.1',
    moon: 'M12.75 9.75A5 5 0 0 1 6.25 3.25a5.25 5.25 0 1 0 6.5 6.5Z',
    x: 'M4 4l8 8M12 4l-8 8',
    stop: 'M5 4h6a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1Z',
    layers: 'M8 2l6 3.5L8 9 2 5.5 8 2ZM2 8.5L8 12l6-3.5M2 11.25L8 14.5l6-3.25',
    search: 'M11.25 7a4.25 4.25 0 1 1-8.5 0 4.25 4.25 0 0 1 8.5 0ZM10.25 10.25l3.5 3.5',
    'arrow-left': 'M12.5 8h-9M7.5 4l-4 4 4 4',
    'arrow-up': 'M8 12.5v-9M4 7.5l4-4 4 4',
    home: 'M2.5 7.5 8 2.75l5.5 4.75M4 6.5v6.25a.75.75 0 0 0 .75.75h6.5a.75.75 0 0 0 .75-.75V6.5',
    panel: 'M3.5 2.5h9A1.5 1.5 0 0 1 14 4v8a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 2 12V4a1.5 1.5 0 0 1 1.5-1.5ZM2 6h12',
    archive: `${ARCHIVE_BOX}M6.25 8.75h3.5`,
    'archive-restore': `${ARCHIVE_BOX}M6 9.75l2-2 2 2M8 7.75v3.75`,
    trash: 'M2.75 4.25h10.5M6 4.25V3a1 1 0 0 1 1-1h2a1 1 0 0 1 1 1v1.25M4 4.25l.6 8.3a1.2 1.2 0 0 0 1.2 1.2h4.4a1.2 1.2 0 0 0 1.2-1.2l.6-8.3',
    worktree: 'M3 2.25h2.75a1 1 0 0 1 1 1V6a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1V3.25a1 1 0 0 1 1-1ZM10.25 9H13a1 1 0 0 1 1 1v2.75a1 1 0 0 1-1 1h-2.75a1 1 0 0 1-1-1V10a1 1 0 0 1 1-1ZM6.75 4.6H9.5a2 2 0 0 1 2 2V9',
    'win-minimize': 'M3 8.5h10',
    'win-maximize': 'M4.25 3.25h7.5a1 1 0 0 1 1 1v7.5a1 1 0 0 1-1 1h-7.5a1 1 0 0 1-1-1v-7.5a1 1 0 0 1 1-1Z',
    pencil: 'M10.6 2.9a1.5 1.5 0 0 1 2.1 2.1L5.3 12.4 2.5 13.2l.8-2.8Z',
    'win-restore': 'M3.65 5h5.95a.9.9 0 0 1 .9.9v5.95a.9.9 0 0 1-.9.9H3.65a.9.9 0 0 1-.9-.9V5.9a.9.9 0 0 1 .9-.9ZM5.5 5V3.75a.75.75 0 0 1 .75-.75h6a.75.75 0 0 1 .75.75v6a.75.75 0 0 1-.75.75H10.5',
  };
</script>

<script lang="ts">
  let { name, size = 14 }: { name: IconName; size?: number } = $props();
</script>

<svg
  width={size}
  height={size}
  viewBox="0 0 16 16"
  fill={name === 'stop' ? 'currentColor' : 'none'}
  stroke={name === 'stop' ? 'none' : 'currentColor'}
  stroke-width="1.4"
  stroke-linecap="round"
  stroke-linejoin="round"
  aria-hidden="true"
>
  <path d={PATHS[name]} />
</svg>

<style>
  svg {
    display: block;
    flex: none;
  }
</style>
