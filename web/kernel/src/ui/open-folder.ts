/** Pure helpers for the remote folder browser (`OpenFolder.svelte`). */
import type { FsDirEntry } from '@kumikit/protocol';

export interface BreadcrumbSegment {
  label: string;
  path: string;
}

/** Splits an absolute POSIX or Windows path into clickable breadcrumb segments. */
export function pathBreadcrumbs(raw: string): BreadcrumbSegment[] {
  const path = raw.trim();
  if (!path) return [];

  // Windows drive path, e.g. `C:\Users\alice` or `C:/Users/alice`
  const winDrive = /^([A-Za-z]:)([\\/]?)(.*)$/.exec(path);
  if (winDrive) {
    const drive = `${winDrive[1]}\\`;
    const rest = (winDrive[3] ?? '').replace(/[\\/]+$/, '');
    const out: BreadcrumbSegment[] = [{ label: drive, path: drive }];
    if (!rest) return out;
    const parts = rest.split(/[\\/]+/).filter(Boolean);
    let acc = drive;
    for (const part of parts) {
      acc = acc.endsWith('\\') ? `${acc}${part}` : `${acc}\\${part}`;
      out.push({ label: part, path: acc });
    }
    return out;
  }

  // POSIX path, e.g. `/home/alice/code`
  if (path.startsWith('/')) {
    const out: BreadcrumbSegment[] = [{ label: '/', path: '/' }];
    const parts = path.split('/').filter(Boolean);
    let acc = '';
    for (const part of parts) {
      acc = `${acc}/${part}`;
      out.push({ label: part, path: acc });
    }
    return out;
  }

  return [{ label: path, path }];
}

/** Case-insensitive substring filter over directory entries. */
export function filterEntries(entries: readonly FsDirEntry[], query: string): FsDirEntry[] {
  const q = query.trim().toLowerCase();
  if (!q) return [...entries];
  return entries.filter((e) => e.name.toLowerCase().includes(q));
}
