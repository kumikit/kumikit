// test.ui-web: a view with an address field over a native child webview (ADR 0042). Type
// an http(s) URL, or `port:<n>/<path>` to open a port on the core's machine first. The
// `output` shows the last page event, so a test can follow what the page did.
export default {
  activate(ctx) {
    ctx.slots.register('view', {
      id: 'web',
      title: 'Web test',
      mount(el) {
        el.style.cssText = 'display:flex;flex-direction:column;height:100%;min-height:0';
        const form = document.createElement('form');
        const address = Object.assign(document.createElement('input'), { type: 'text' });
        address.setAttribute('aria-label', 'Address');
        const out = document.createElement('output');
        out.setAttribute('aria-label', 'Page');
        out.textContent = 'idle';
        form.append(address, out);
        const page = document.createElement('div');
        page.setAttribute('aria-label', 'Web page');
        page.style.cssText = 'flex:1;min-height:120px';
        el.append(form, page);
        let handle;
        let proxy;
        const show = (url) => {
          if (!ctx.ui.webview) {
            out.textContent = 'no webviews here';
            return;
          }
          if (handle) {
            handle.navigate(url).catch((e) => (out.textContent = `refused: ${e.message}`));
            return;
          }
          handle = ctx.ui.webview(page, { url });
          if (!handle) {
            out.textContent = 'no webview';
            return;
          }
          handle.onEvent((e) => {
            out.textContent = e.kind === 'title' ? `title: ${e.title}` : `${e.kind}: ${e.url}`;
            out.dataset.url = handle.url;
            // Kept apart: WebView2 reports a stopped navigation as a finished load too.
            if (e.kind === 'blocked') out.dataset.blocked = e.url;
          });
        };
        form.addEventListener('submit', (ev) => {
          ev.preventDefault();
          const value = address.value.trim();
          const port = /^port:(\d+)(\/.*)?$/.exec(value);
          if (!port) return show(value);
          ctx.ui.openPort(Number(port[1])).then(
            (p) => {
              if (!p) return void (out.textContent = 'no port proxy here');
              proxy = p;
              show(new URL(port[2] ?? '/', p.url).href);
            },
            (e) => (out.textContent = `port refused: ${e.message}`),
          );
        });
        return () => {
          handle?.close();
          void proxy?.close();
        };
      },
    });
  },
};
