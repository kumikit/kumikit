<!-- One view tab (ADR 0039): the plugin's `view` contribution mounted with the tab's own
     args, core, workspace and handle. The props are built once per mount, so the view's
     own `setArgs` and `setTitle` calls do not remount it. -->
<script lang="ts">
  import { untrack } from 'svelte';

  import type { Kernel } from '../app.svelte';
  import type { ViewTab } from '../settings/settings.svelte';
  import SlotHost from './SlotHost.svelte';

  let { kernel, tab }: { kernel: Kernel; tab: ViewTab } = $props();

  const key = $derived(tab.key);
  const conn = $derived(kernel.connectionFor(tab.connection));
  const entry = $derived(kernel.viewEntry(tab));
  const title = $derived(kernel.viewTitle(tab));
  // Depends on the instance and the contribution only; the tab's args are read untracked,
  // so a remount after the plugin comes back gets the latest saved args.
  const viewProps = $derived.by(() => {
    void key;
    void entry;
    return untrack(() => kernel.viewProps(tab));
  });
</script>

{#if !conn}
  <div class="kk-empty">
    <p>This core was removed from this window.</p>
    <p><button type="button" class="kk-button" onclick={() => kernel.closeView(key)}>Close the tab</button></p>
  </div>
{:else if entry}
  <section class="view" aria-label={title} data-view={`${tab.plugin}/${tab.view}`} data-view-key={key}>
    {#key entry}
      <SlotHost plugin={entry.plugin} contribution={entry.contribution} props={viewProps} slots={kernel.slots} label={title} />
    {/key}
  </section>
{:else if !kernel.clientPlugins.loaded}
  <div class="kk-empty" role="status"><p>Loading {title}…</p></div>
{:else}
  <div class="kk-empty">
    <p>{title} is not available here: the UI plugin {tab.plugin} is not enabled, or {conn.label} does not have the core plugins it needs.</p>
    <p><button type="button" class="kk-button" onclick={() => kernel.closeView(key)}>Close the tab</button></p>
  </div>
{/if}

<style>
  .view {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-width: 0;
    min-height: 0;
    overflow: auto;
  }
</style>
