/**
 * A plugin's own SVG icons, drawn in the text color: a CSS mask over `currentColor`, set
 * through one constructed stylesheet (CSP `style-src 'self'`; the image itself loads under
 * `img-src`, from the plugin's URL). Paths are checked by the manifest reader.
 */
const ids = new Map<string, string>();
let sheet: CSSStyleSheet | undefined;

/** The `data-kk-icon` value for an icon URL, adding its rule the first time. */
export function iconId(url: string, doc: Document = document): string {
  const known = ids.get(url);
  if (known) return known;
  const id = `i${ids.size + 1}`;
  ids.set(url, id);
  if (typeof CSSStyleSheet === 'function' && 'adoptedStyleSheets' in doc) {
    if (!sheet) {
      sheet = new CSSStyleSheet();
      doc.adoptedStyleSheets = [...doc.adoptedStyleSheets, sheet];
    }
    const u = url.replace(/["\\\n\r]/g, (c) => encodeURIComponent(c));
    const mask = `url("${u}") center / contain no-repeat`;
    sheet.insertRule(`[data-kk-icon="${id}"] { -webkit-mask: ${mask}; mask: ${mask}; }`, sheet.cssRules.length);
  }
  return id;
}
