import { type Component, mount, unmount } from 'svelte';

/** Mounts a Svelte 5 component with reactive props so streaming deltas update it in place
 * instead of unmounting and recreating its DOM on every frame. */
export function mountLive<P extends Record<string, unknown>, R>(
  component: Component<P>,
  map: (raw: R) => P,
): {
  mount(el: HTMLElement, raw: R): () => void;
  update(el: HTMLElement, raw: R): void;
} {
  const boxes = new WeakMap<HTMLElement, P>();
  return {
    mount(el, raw) {
      const props = $state(map(raw));
      boxes.set(el, props);
      const c = mount(component, { target: el, props });
      return () => {
        boxes.delete(el);
        void unmount(c);
      };
    },
    update(el, raw) {
      const props = boxes.get(el);
      if (!props) return;
      Object.assign(props, map(raw));
    },
  };
}
