# 0042 — Native browser webviews in the shell and a local port proxy in the core

- **Status:** Accepted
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

## Implementation notes

Found while building it; the spec sections linked below are the source of truth.

- **Tauri's `unstable` feature.** Child webviews (`Window::add_child`) are behind it. No new
  crate comes with it.
- **The capability names the main webview.** Tauri grants a window's capability to every
  webview in that window, so `capabilities/main.json` lists `webviews: ["main"]` instead
  of `windows: ["main"]`. Otherwise a plugin page would get every app command. The
  desktop e2e suite has a page try three of them.
- **Linux.** Tauri packs a window's child webviews into its `gtk::Box` and cannot place
  them, so the shell wraps the app's webview in a `gtk::Overlay` and moves each plugin
  webview into it, placed with margins and a size request.
- **Covered pages.** No platform API takes a webview screenshot across WebKitGTK,
  WKWebView and WebView2. While covered, the element shows the page's title on a plain
  surface instead of a screenshot.
- **The commands.** They are `webview_create` (with an event channel instead of global
  events), `webview_set_bounds`, `webview_navigate` and `webview_action` (`back`,
  `forward`, `reload`, `show`, `hide`, `close`). Downloads are refused, and new windows
  are reported to the plugin and not opened.
- **Grants.** A UI plugin needs `[ui] webview = true` for pages and `[ui] ports = true`
  for ports. Both are shown at install, copied into the registry index, and an update
  that adds one asks again. The "ports grant on the connection" is a per-core setting,
  **Allow port forwarding over remote access** (`allowRemotePorts`), like terminals.
- **The tunnel.** The client does not multiplex TCP over its JSON-RPC connection. For
  each TCP connection the shell opens its own `/proxy` WebSocket to the core and sends
  `proxy.attach` with the device token and the proxy's 256-bit ticket. After that, binary
  frames carry the raw bytes, so HTTP and WebSocket both pass and neither side parses
  them. For a core over SSH, the shell runs `ssh -W 127.0.0.1:<port>` per TCP connection
  instead. For the local core, the URL is the port itself.
- **Only inline plugins.** `ctx.ui.webview` takes an element of the plugin's own DOM.
  Sandboxed panels can't use it in this version; they can still use `openExternal`.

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
