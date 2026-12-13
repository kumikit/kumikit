// test.ui-web: a view with an address field over a native child webview (ADR 0042). Type
// an http(s) URL, or `port:<n>/<path>` to open a port on the core's machine first. The
// `output` shows the last page event, so a test can follow what the page did.
//
// Page automation (ADR 0051), typed in the same field: `inspect`, `click:<selector>`,
// `type:<selector>=<text>` and `snapshot`. Each result goes into a data attribute of the
// `output` (`data-inspect`, `data-done`, `data-snapshot`), or `data-failed` on an error.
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
            if (e.kind === 'loaded') out.dataset.loaded = e.url;
          });
        };
        const automate = (value) => {
          const run = (what, p) =>
            p.then(
              (r) => (out.dataset[what] = typeof r === 'string' ? r : JSON.stringify(r)),
              (e) => (out.dataset.failed = `${value}: ${e.code ?? ''} ${e.message}`),
            );
          if (!handle) return void (out.dataset.failed = `${value}: no page`);
          if (value === 'inspect') {
            return void run('inspect', handle.inspect().then((i) => ({ title: i.title, text: i.text, elements: i.elements.map((e) => `${e.selector}|${e.role}|${e.name}`) })));
          }
          if (value === 'snapshot') {
            return void run('snapshot', handle.snapshot().then((s) => `${s.mimeType} ${s.width}x${s.height} ${s.data.length}`));
          }
          const click = /^click:(.+)$/.exec(value);
          if (click) return void run('done', handle.click(click[1]).then(() => value));
          const type = /^type:([^=]+)=(.*)$/.exec(value);
          if (type) return void run('done', handle.type(type[1], type[2]).then(() => value));
          return false;
        };
        form.addEventListener('submit', (ev) => {
          ev.preventDefault();
          const value = address.value.trim();
          if (/^(inspect|snapshot|click:|type:)/.test(value)) return void automate(value);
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
