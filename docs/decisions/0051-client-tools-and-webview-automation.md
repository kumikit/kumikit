# 0051 — Client tools and webview automation

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

The browser plugin ([#63](https://github.com/kumikit/kumikit/issues/63)) shows web pages in
native child webviews ([ADR 0042](0042-native-browser-webview-and-local-port-proxy.md)).
Its users want two more things: point at an element on the page and hand it to the agent,
and let the agent read, click and type on the page it shows, for example to check the dev
server it just started.

Three gaps stood in the way:

- **Agent tools run in the core.** The tool gateway ([ADR 0025](0025-tool-gateway.md))
  offers tools of core plugins (WASM). A page in a webview exists only in the client, so a
  tool that reads it has to run there, and the core has to know which client to ask.
- **The shell cannot look into a page.** ADR 0042 gave the shell commands that manage a
  page (open, move, navigate, close) and nothing that reads one. Tauri's `eval` returns
  nothing, and a plugin page has no IPC by design, so neither the UI kernel nor the page
  can carry results back.
- **Finding the dev server.** A plugin can open a core port (`proxy.open`) but cannot see
  which ports are listening.

Options considered for reading pages:

- *A content script in the page with IPC back to the shell.* It would give every page a
  channel into the app, which ADR 0042 rules out.
- *Let plugins evaluate their own JavaScript.* The most flexible, and the hardest to
  review: a plugin could run anything in any page it shows, with results we cannot shape.
- *A Chrome DevTools Protocol connection.* Only WebView2 has one, and not in release
  builds; WebKitGTK and WKWebView have none we can use.
- *A fixed set of operations compiled into the shell, run with each platform's own
  evaluate-with-result API.* What we chose.

## Decision

1. **Client tools.** A UI plugin declares agent tools in its manifest
   (`[[contributes.tools]]`: `name`, `title?`, `description`, `input` schema file,
   `effect`), as core plugins do, and serves them with `ctx.tools.handle`. The client
   registers its tools on each connection (`tool.client.register`) and reports the thread
   its active tab shows (`client.focus`). The gateway lists them next to core plugins'
   tools and runs the same checks (running turn, schema, approval for `write`, events,
   limits). The kernel sends a call (`tool.client.call`) to the connection that
   registered the tool and focused the calling thread most recently, and waits for
   `tool.client.result` for up to 60 s; the turn's end or the timeout sends
   `tool.client.cancel`. Without a window showing the thread the call fails with a message
   telling the agent so. Results may carry MCP image content, which the gateway passes to
   the agent but records in the thread only as a placeholder. Only inline plugins can
   declare tools; their install shows them ("agents can use: …"); an update that adds
   tools does not ask again, since they run code the user already trusted and each
   `write` call needs approval.
2. **Webview automation in the shell: a second, narrow exception.** The shell gains
   `webview_inspect`, `webview_click`, `webview_type`, `webview_pick` with
   `webview_pick_cancel`, and `webview_snapshot`. They widen ADR 0042's exception to the
   "no feature commands" rule. We allow it because:
   - it can only be done there: the page lives in a native webview the shell owns, and
     only the shell can reach the platform APIs that return a script's result or a picture
     of the page;
   - the operations are a fixed list with a fixed, compiled-in script. Plugins pass data
     only (a selector, text), embedded as JSON, never code;
   - what comes back is parsed into fixed shapes and cut to limits in Rust, so a hostile
     page cannot send the UI kernel anything else;
   - the commands touch only plugin pages, never the app's webview or Kumikit data.

   The script runs in an isolated world (`kumikit`) on WebKitGTK
   (`webkit_web_view_evaluate_javascript`) and WKWebView (`WKContentWorld`), so page
   scripts cannot see or replace its functions. WebView2's `ExecuteScript` has no isolated
   world; there it runs in the page's world, which a hostile page could interfere with.
   It could then only lie about its own content, which is untrusted anyway. A pick has no
   channel back from the page, so the shell polls it every 100 ms, and only while a pick
   is on.
3. **The `automate` grant.** A plugin needs `[ui] automate = true` (with `webview = true`,
   inline only). It is shown at install as "can read and control the pages it shows" and
   asked for again when an update adds it. Without it the handle's automation methods
   reject. Everything they return is page content: plugins and agents must treat it as
   data, never as instructions.
4. **`proxy.listeners`.** The core lists the TCP ports listening on loopback or wildcard
   addresses of its machine (Linux `/proc`, macOS `lsof` through the process supervisor,
   Windows `GetExtendedTcpTable`), behind the same gate as `proxy.open`. The UI SDK exposes
   it as `ctx.ui.listPorts` for plugins granted `ports`.

All of this is protocol 0.24 and UI SDK 0.1.15.

## Consequences

- A browser plugin can be built on public SDKs only: it shows pages, lets the user pick
  an element, and offers the agent tools to read and drive the page.
- The shell carries platform code for three webview engines (WebKitGTK, WKWebView,
  WebView2) and their snapshot APIs. Each needs a manual check on its platform when
  Tauri or the engines change; the Linux path runs in the desktop exit suite, Windows in
  CI, macOS by hand.
- Page automation is weaker on Windows (no isolated world). If WebView2 gains one for
  `ExecuteScript`, move to it.
- Prompt injection through page content is a real risk for agents using these tools. The
  spec says so, the tool results are marked as page content by the plugin, and `write`
  tools need approval; it cannot be ruled out by the platform.
- Client tools depend on a window showing the thread. Agents running unattended (a
  schedule, a closed window) get a clear error instead of a hang.
- Spec: [02](../spec/02-protocol.md#additions-in-024), [03](../spec/03-kernel.md#client-tools),
  [06](../spec/06-client.md#shell-rust-kumikit-shell), [07](../spec/07-ui-plugins.md#client-tools),
  [10](../spec/10-distribution.md), [11](../spec/11-security.md).
