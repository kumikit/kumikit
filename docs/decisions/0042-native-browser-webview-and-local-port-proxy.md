# 0042 — Native browser webviews in the shell and a local port proxy in the core

- **Status:** Proposed
- **Date:** 2026-11-29

## Context

A browser plugin should show web pages in the right sidebar or a main tab: documentation,
a PR on github.com, or the dev server an agent just started. Sandboxed panels can't do it.
Their CSP has no `frame-src`, and most public sites refuse to be framed anyway
(`X-Frame-Options`, `frame-ancestors`). Loosening the panel CSP would only help with the
few sites that allow framing.

Two more facts shape the decision:

- [AGENTS.md](../../AGENTS.md) and [ADR 0013](0013-desktop-shell.md) say the shell has no
  feature commands: only the connection bridge and the client plugin store.
- With a remote core, the dev server runs on the core's machine. `http://localhost:5173`
  in the client's webview reaches the client's machine instead.

## Decision

1. **Exception: native child webviews in the desktop shell.** The shell gets one more
   command group, `webview.*`: `create`, `navigate`, `back`, `forward`, `reload`,
   `set_bounds`, `show`/`hide` and `close`, plus events for URL, title, loading state and
   new-window requests. A child webview is a separate Tauri webview placed over the
   plugin's slot rectangle and moved with it. It gets no Kumikit IPC, no preload script, its
   own data store per plugin, and no access to the app's webview. This is an exception to
   the "no feature commands" rule. It is allowed because a browser can't be built from the
   protocol, and because the commands only manage a sandboxed page, not Kumikit data.
2. **Who may use it.** A UI plugin declares `webview = true` in its manifest. The grant is
   shown at install as "can show web pages". The UI SDK exposes
   `ctx.ui.webview(el, options)`, which only works in the desktop app. In the browser
   client it returns `undefined`, and plugins fall back to `openExternal`.
3. **Local port proxy in the core.** A new protocol method `proxy.open { port }` makes the
   core forward a loopback port to the client. Locally it returns the URL as it is. Over a
   remote connection the core tunnels HTTP and WebSocket traffic for that port over the
   connection and the shell serves it on a local port. Only `127.0.0.1` and `::1` ports on
   the core's machine can be opened. It needs a `ports` client grant on the connection, off
   for remote cores until the user enables it, like terminals in
   [ADR 0041](0041-kernel-owned-pty-sessions.md).
4. **Overlays.** Native webviews draw above the HTML UI. The UI kernel hides a plugin's
   webview while a popover, dialog, menu or the command palette covers its rectangle, and
   shows a screenshot placeholder until it closes.

## Consequences

- Real browsing works in the desktop app on all three platforms (WebKitGTK, WKWebView,
  WebView2), with their known differences.
- The shell's command surface grows, so the desktop e2e tests gain a webview suite. It
  checks that a page in a child webview can't call Kumikit IPC or read the app's storage.
- The proxy is new network traffic the user starts per port; the README privacy section
  says so. Nothing is forwarded automatically.
- Later work this enables but doesn't include: an agent tool to screenshot or read the
  page in a plugin's webview.
- Spec: `06-client.md` (shell commands, webviews), `02-protocol.md` (`proxy.*`),
  `11-security.md` (webview isolation, remote ports), and the AGENTS.md shell rule, which
  gains this exception.
