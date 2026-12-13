/** Derives an editable Git branch slug from a thread title or draft message
 * (for example `"#128 Search index rebuilds"` → `"128-search-index-rebuilds"`). */
export function suggestBranchName(source: string | undefined, maxLength = 48): string {
  if (!source) return '';
  const firstLine = source.trim().split(/\r?\n/)[0] ?? '';
  const slug = firstLine
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '');
  if (!slug) return '';
  if (slug.length <= maxLength) return slug;
  const cut = slug.slice(0, maxLength);
  const lastDash = cut.lastIndexOf('-');
  return (lastDash >= 12 ? cut.slice(0, lastDash) : cut).replace(/-+$/g, '');
}
