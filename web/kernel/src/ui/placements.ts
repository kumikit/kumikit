/** **Move to…** menu items for a contribution with placements (06-client; ADR 0039). */
import type { Placement } from '@kumikit/ui-sdk';

import type { Kernel } from '../app.svelte';
import type { ContextMenuItem } from './ContextMenu.svelte';

const LABEL: Record<Placement, string> = {
  'sidebar.section': 'Move to the left sidebar',
  'inspector.tab': 'Move to the right sidebar',
  view: 'Move to a main tab',
};

/** One item per other place the contribution `<plugin>/<id>` may go; none if it cannot move. */
export function moveItems(kernel: Kernel, key: string): ContextMenuItem[] {
  return kernel.moveTargets(key).map((to) => ({
    id: `move-${to}`,
    label: LABEL[to],
    icon: to === 'view' ? 'split-h' : to === 'inspector.tab' ? 'sidebar-right' : 'sidebar-left',
    onSelect: () => kernel.moveContribution(key, to),
  }));
}
