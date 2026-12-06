/**
 * Pasting an image into a composer (issue #47). WebKitGTK, the Linux desktop webview, gives
 * the paste event an empty `clipboardData` for an image; the async Clipboard API still reads
 * it during the paste, so `pastedFiles` falls back to it.
 */
import { describe, expect, it, vi } from 'vitest';

import { pastedFiles, type ClipboardReader } from '../src/ui/attachments';

interface FakeData {
  files?: File[];
  types?: string[];
  text?: string;
}

function paste(data: FakeData | null): ClipboardEvent {
  const files = data?.files ?? [];
  const clipboardData =
    data === null
      ? null
      : {
          items: files.map((f) => ({ kind: 'file', type: f.type, getAsFile: () => f })),
          files,
          types: data.types ?? (files.length > 0 ? ['Files'] : []),
          getData: (t: string) => (t === 'text/plain' ? (data.text ?? '') : ''),
        };
  return { clipboardData } as unknown as ClipboardEvent;
}

function clipboard(items: { types: string[]; blobs: Record<string, Blob> }[]): ClipboardReader & { read: ReturnType<typeof vi.fn> } {
  return {
    read: vi.fn(async () =>
      items.map((i) => ({
        types: i.types,
        getType: async (t: string) => {
          const b = i.blobs[t];
          if (!b) throw new Error('missing');
          return b;
        },
      })),
    ),
  } as unknown as ClipboardReader & { read: ReturnType<typeof vi.fn> };
}

const png = new Blob([new Uint8Array([137, 80, 78, 71])], { type: 'image/png' });

describe('pastedFiles', () => {
  it('takes files from the paste event when the webview provides them', async () => {
    const shot = new File([png], 'image.png', { type: 'image/png' });
    const cb = clipboard([]);
    const files = await pastedFiles(paste({ files: [shot] }), cb);
    expect(files).toEqual([shot]);
    expect(cb.read).not.toHaveBeenCalled();
  });

  it('reads images through the async clipboard when the paste event is empty (WebKitGTK)', async () => {
    const cb = clipboard([{ types: ['text/html', 'image/png'], blobs: { 'image/png': png } }]);
    const files = await pastedFiles(paste({}), cb);
    expect(cb.read).toHaveBeenCalledOnce();
    expect(files).toHaveLength(1);
    expect(files![0]!.type).toBe('image/png');
    expect(files![0]!.size).toBe(4);
    expect(files![0]!.name).toBe('');
  });

  it('leaves plain text to the browser and never reads the clipboard for it', () => {
    const cb = clipboard([]);
    expect(pastedFiles(paste({ types: ['text/plain'], text: 'hello' }), cb)).toBeUndefined();
    expect(cb.read).not.toHaveBeenCalled();
  });

  it('attaches nothing when the clipboard holds no image or cannot be read', async () => {
    const textOnly = clipboard([{ types: ['text/plain'], blobs: { 'text/plain': new Blob(['x']) } }]);
    expect(await pastedFiles(paste({}), textOnly)).toEqual([]);
    const refused = { read: vi.fn(async () => Promise.reject(new DOMException('no', 'NotAllowedError'))) };
    expect(await pastedFiles(paste({}), refused as unknown as ClipboardReader)).toEqual([]);
    const vanished = clipboard([{ types: ['image/png'], blobs: {} }]);
    expect(await pastedFiles(paste({}), vanished)).toEqual([]);
  });

  it('does nothing without an async clipboard', () => {
    expect(pastedFiles(paste({}), undefined)).toBeUndefined();
    expect(pastedFiles(paste(null), undefined)).toBeUndefined();
  });
});
