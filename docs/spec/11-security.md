# 11 — Security

## Assets

Source code in workspaces, provider and bot credentials, device tokens, the ability to run
programs as the user, and the conversation history.

## Threats and controls

| Threat | Control |
|---|---|
| A malicious or buggy core plugin reads files or secrets | WASM sandbox; no filesystem except its data directory; `files` and `secrets` permissions checked on every host call; `kumikit:host/files` refuses `..`, absolute paths, drive prefixes and symlinks that resolve outside the acting workspace |
| A plugin performs a destructive action from a UI click unnoticed | Destructive plugin methods call `kumikit:host/confirm`, which asks the calling connection's user via a UI kernel dialog and fails with `cancelled` when no client is attached |
| A plugin exfiltrates data | No network unless `network` lists hosts; the host enforces the list for `wasi:http` |
| A plugin escapes through a spawned program | `spawn` is an explicit, prominently explained permission; only listed executables; cwd limited to workspaces; minimal environment |
| A plugin starts a program other than the one it was granted | Programs are bare names from `permissions.spawn`; only the user sets a path for one (`plugin.programs.set`), and its file name must be the granted program's; the login shell adds directories to search, never names ([ADR 0043](../decisions/0043-login-shell-path-and-program-paths.md)) |
| A remote client browses directories on the core machine | `core.fs.list` requires an authenticated client (which can already call `workspace.open` on any path), returns read-only subdirectory names without file contents, bounds scanned and returned entries, and is not exposed to sandboxed UI panels |
| A remote client runs shell commands through a terminal plugin | `pty` permission is explicit ("can run an interactive shell") and never injects secrets; paired remote connections (TLS/relay) are refused all `pty.*` methods and `pty:<id>` subscriptions until the user enables **Allow terminals over remote access** for that core; sandboxed panels can access only sessions owned by their `requires.core` plugins in the tab's workspace |
| A web page in a plugin's webview reaches the app or its cores | Native child webviews only for UI plugins granted `[ui] webview` ("can show web pages"); the app's capability names the main webview, not the window, so a page cannot call any app command (the desktop e2e suite tries); only `http`/`https` and `about:blank` load, also on the page's own navigation, so it cannot load the app's scheme; its storage is apart from the app's and other plugins'; no downloads, no new windows ([ADR 0042](../decisions/0042-native-browser-webview-and-local-port-proxy.md)) |
| A plugin reads or drives the pages it shows, or a page feeds the agent instructions | Page automation only for inline UI plugins granted `[ui] automate` (needs `webview`; "can read and control the pages it shows", asked again when an update adds it); a fixed, compiled-in script takes only data from the plugin and runs in an isolated world where the platform has one; what the page returns is parsed into fixed shapes and cut to limits, and is documented as untrusted data for plugins and agents; snapshots are scaled to 2048 px and 5 MiB ([ADR 0051](../decisions/0051-client-tools-and-webview-automation.md)) |
| A client's tools act for a thread its user did not open | Client tools run only for threads the connection focused (`client.focus`), only in a running turn; `write` tools need approval like core tools; a call ends with its turn, after 60 s, or when the window closes; a remote client can serve tools only to the threads of the core it is paired with |
| A remote client reaches services listening on the core machine's loopback | `proxy.open` only dials `127.0.0.1`/`::1` on the given port; paired remote connections are refused until the user enables **Allow port forwarding over remote access** for that core; a tunnel needs the device token and a 256-bit ticket bound to the device and proxy, and ends with the connection that opened it; UI plugins need the `[ui] ports` grant; `proxy.listeners` (ports, addresses, process names) has the same gate |
| A plugin exhausts the core | Memory limits, epoch interruption, restart with backoff, per-plugin process accounting |
| A remote core runs code in the user's webview | Core plugins have declarative UI only; UI plugins are installed on the client by the user |
| A UI plugin reads other tabs or the core | Third-party UI plugins run as sandboxed panels: an opaque-origin iframe, a bridge limited to the tab's connection, read-only kernel methods in the tab's workspace and the `requires.core` plugins' methods; inline only when trusted |
| A panel reaches the shell (profiles, tokens, the plugin store) | No shell IPC in the frame; the bridge exposes no shell command |
| A panel sends data out | A CSP per panel: `connect-src` only to the hosts it declares, shown at install |
| A panel navigates, opens popups or hands its bridge to another page | Sandbox without top navigation or popups; a frame that loads a second document is removed and its port closed |
| A theme injects code or CSS | Themes are typed token values only; no raw CSS in v1 |
| Someone on the network connects to a core | Remote access only with `serve --listen`, nothing stored that turns it on; TLS 1.3 with a pinned certificate; the first message must authenticate; pairing code then device token; tokens revocable, closing live connections |
| Guessing a pairing code | 40-bit codes, valid 5 minutes, single use, burnt after 5 wrong tries, one live code at a time |
| Slow or numerous unauthenticated connections | 10 s to authenticate, at most 32 unauthenticated connections |
| A man in the middle at pairing | The user compares the fingerprint `kumikit pair` printed with the one the client shows before the code is sent over that pinned connection |
| A replaced certificate | Clients refuse a changed fingerprint and do not retry; the user re-adds the core. Rotating the core's own certificate (deleting `tls/`) needs every client re-added |
| A stolen device token | Tokens are random 256-bit values; the core stores only hashes; clients keep them in the OS keychain or a 0600 file, never in the webview; revocation is immediate |
| A web page reaches a core (cross-site WebSocket or form) | A browser `Origin` must be the core's own and the web UI must be on; the browser token is an `HttpOnly; Secure; SameSite=Strict` cookie; pairing and sign-out need same-origin JSON requests; `frame-ancestors 'none'` |
| SSH destinations used for injection | Validated, passed after `--`, no shell; `BatchMode` so nothing prompts |
| A trusted inline UI plugin adds or removes core profiles | Trust already grants full access to the app (the trust prompt says so); sandboxed panels get no profile commands |
| Another local user connects to the core | Socket 0600 and peer-credential check; per-user pipe ACL on Windows |
| A tampered or substituted package | SHA-256 in the registry, publisher signature over every file, key pinned across versions; registry packages must be signed |
| A registry entry that misstates permissions | The entry's copy of the manifest must equal the package's (registry CI and install) |
| A second registry takes over a plugin's updates | A plugin updates only from the registry it was installed from |
| A network attacker on registry traffic | HTTPS with the OS's trusted certificates; plain `http` only to loopback; size and time limits |
| A silent or downgrading update | Updates are listed only on request, applied only by the user, never to a lower version; wider permissions need a new grant |
| A lockfile import installs something else | Each entry's SHA-256 is pinned; an import adds no registry |
| A publisher's private key leaks | Key files are 0600 and kept outside work trees; never printed or logged; CI refuses committed private keys |
| The registry is contacted behind the user's back | Only on browse, search, install, lockfile import or an update check; the first-run screen asks first |
| A typo-squatted plugin | Registry CI checks for confusable ids; one key per publisher namespace; install shows publisher, key id, registry and repository |
| Another local process or user reaches the tool gateway | MCP only through the local socket (0600, peer check; pipe ACL on Windows); a per-session 256-bit token kept in memory, passed in the environment, void when the session ends; refused on remote connections |
| A provider gives its agent other plugins' tools without consent | A session gets the gateway only if its plugin was granted `tools`, shown at install |
| A tool acts outside the calling thread's workspace or unnoticed | The tool runs for that thread's workspace (`spawn` checks the cwd); `write` tools need an approval in the turn; every call is a `tool.*` event with its `source` |
| A plugin sends data to an undeclared host or into the LAN | `network` allowlist on every request, `https` only, no automatic redirects, resolved addresses must be public unless the entry is a private literal |
| A token in a request URL reaches a log | Request logs carry only scheme and host; stored secret values are redacted from every log line |
| A plugin acting as a client (a bot, a schedule) goes beyond its grant | `client` operations and `workspaces` checked by the kernel on every call; no `allow_always` from plugins; actions recorded with the plugin |
| Something runs on a schedule unnoticed | `schedules` permission shown at install; every schedule listed with its next run, pausable and removable; threads say which plugin started them |
| A git repository's configuration runs programs through the git plugin | It turns off fsmonitor, hooks, external diff and textconv; clean and smudge filters still run, as for any git command; `spawn` says git runs with the user's access |
| Secrets leak to the UI or logs | Secrets are write-only over the protocol; the logger redacts values of known secrets |

## Rules

- The client never receives a secret value.
- No telemetry and no automatic network requests other than ones the user turned on. Any
  new automatic request is listed in the README's privacy section in the same change.
- Every permission check failure is logged with the plugin id and the operation.
- Security issues are reported privately ([SECURITY.md](../../SECURITY.md)).
