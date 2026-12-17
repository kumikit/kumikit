/**
 * kumikit.ui-chat: the chat view of a thread and renderers for every kernel item kind.
 * Built with the public UI SDK only.
 */
import type { Mountable, Plugin, PluginContext, RendererProps, TranscriptItem } from '@kumikit/ui-sdk';
import { type Component, mount, unmount } from 'svelte';

import Approval from './Approval.svelte';
import Chat from './Chat.svelte';
import FileChange from './FileChange.svelte';
import Handoff from './Handoff.svelte';
import Message from './Message.svelte';
import PluginEvent from './PluginEvent.svelte';
import ThinkingBox from './ThinkingBox.svelte';
import SideThread from './SideThread.svelte';
import Steer from './Steer.svelte';
import Tool from './Tool.svelte';
import { mountLive } from './live.svelte';
import { linkStyles } from './style';

type Of<K extends TranscriptItem['kind']> = Extract<TranscriptItem, { kind: K }>;

function show<P extends Record<string, unknown>>(component: Component<P>, el: HTMLElement, props: P): () => void {
  const c = mount(component, { target: el, props });
  return () => void unmount(c);
}

function renderers(ctx: PluginContext): [string, Mountable<RendererProps>][] {
  return [
    ['message', mountLive(Message, (p: RendererProps) => ({ ctx, text: (p.item as Of<'message'>).text, done: (p.item as Of<'message'>).done }))],
    ['reasoning', mountLive(ThinkingBox, (p: RendererProps) => ({ text: (p.item as Of<'reasoning'>).text }))],
    ['tool', mountLive(Tool, (p: RendererProps) => ({ item: p.item as Of<'tool'> }))],
    [
      'file.changed',
      mountLive(FileChange, (p: RendererProps) => {
        const i = p.item as Of<'file.changed'>;
        return i.diff === undefined ? { path: i.path } : { path: i.path, diff: i.diff };
      }),
    ],
    ['approval', mountLive(Approval, (p: RendererProps) => ({ ctx, item: p.item as Of<'approval'>, run: p.run }))],
    [
      'plugin.event',
      mountLive(PluginEvent, (p: RendererProps) => {
        const i = p.item as Of<'plugin.event'>;
        return { plugin: i.plugin, event: i.event, data: i.data };
      }),
    ],
    ['steer', mountLive(Steer, (p: RendererProps) => ({ text: (p.item as Of<'steer'>).text }))],
    ['handoff', mountLive(Handoff, (p: RendererProps) => ({ item: p.item as Of<'handoff'> }))],
  ];
}

let unlink: (() => void) | undefined;

export default {
  activate(ctx) {
    unlink = linkStyles();
    ctx.slots.register('thread.view', {
      id: 'chat',
      mount: (el, props) => show(Chat, el, { ctx, address: props.address, connection: props.connection }),
    });
    ctx.slots.register('inspector.tab', {
      id: 'side',
      title: 'Side thread',
      mount: (el, props) =>
        show(SideThread, el, {
          ctx,
          ...(props.address ? { address: props.address } : {}),
          ...(props.connection ? { connection: props.connection } : {}),
        }),
    });
    for (const [kind, renderer] of renderers(ctx)) {
      ctx.slots.register('transcript.renderer', { kind, ...renderer });
    }
  },
  deactivate() {
    // The UI kernel undoes the registrations; the stylesheet is ours to remove.
    unlink?.();
    unlink = undefined;
  },
} satisfies Plugin;
