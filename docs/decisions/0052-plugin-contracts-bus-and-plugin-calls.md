# 0052 — Plugin contracts, bus and plugin calls

- **Status:** Accepted
- **Date:** 2026-12-16

## Context

Most plugin features so far needed changes in four layers: a new WIT package, kernel
tables or checks, a protocol bump with regenerated TypeScript, and a UI SDK bump. The
`wit/` directory has 17 package versions. An audit of what they hold:

| Feature | Should it need the core? |
|---|---|
| `host@0.3`–`0.5` (files, pty, search), outgoing HTTP | **Yes.** These are OS primitives. |
| `turn@0.1` (steering), `models@0.1` (model settings) | **Yes.** They change the turn and the thread record ([ADR 0006](0006-kernel-owns-domain-model.md)). |
| `threads@0.1`/`0.2`, `host/client`, `turn/client` | **No.** They copy protocol methods into WIT, one by one. |
| `usage@0.1` limits and probe, `session@0.1` commands | **No.** The kernel only stores a snapshot and forwards it. |
| `ask@0.1`, `confirm` | **Partly.** The approval lifecycle is the kernel's; the form's shape is not. |

Adding WIT never broke a plugin, because every extra package is linked into every world.
The cost is that domain logic lands in the kernel: plan limits are a kernel table
(`provider_limits`), two protocol methods and a topic, although the kernel only stores and
forwards them. A plugin that wants another plugin's data has no way to ask for it, and a
UI plugin can only read what a core plugin it names publishes.

What we need instead are generic ways to **store, route and render data the kernel does
not understand**, so that a new feature is a plugin, not a core change.

Kumikit has no users yet. Early publishers accept breaking changes
([ADR 0020](0020-interface-freeze-after-m5.md)), and every first-party plugin is ours. A
clean replacement costs less now than it will ever cost again.

## Decision

### 1. No backward compatibility before 1.0

- Before 1.0, a plugin interface (WIT, protocol, manifest, UI SDK) is **replaced**, and
  the old one is **deleted** in the same release. There is no deprecation period.
- `wit/PUBLISHED` still forbids editing a published version in place. A replacement is a
  new version; the old directory is deleted, not changed.
- Removing anything from the protocol or WIT still needs an ADR. One ADR can cover a whole
  replacement, as this one does.
- While a replacement is in progress, small adapters may keep old imports working so that
  every merge to `main` stays releasable ([ADR 0044](0044-release-channels.md)). The
  adapters are deleted with the old interface.

From 1.0 the spec's rule applies again: the host supports the previous major version for
at least one kernel major release.

### 2. Contracts

A **contract** is a named, versioned JSON description of topics and methods that plugins
agree on. The kernel names no contract; it only routes and stores what plugins declare.

- **Id.** `<publisher>.<name>@<major>`, for example `kumikit.usage@1`. `publisher` and
  `name` follow the plugin id rules (`[a-z0-9][a-z0-9-]*`), `major` is a positive integer
  without leading zeros, and the whole id is at most 64 bytes.
- **Who defines a contract.** The publisher part is a namespace:
  - `kumikit.*` contracts are defined only in this repository, in `contracts/`, and ship
    with the SDKs (the Rust crates carry copies, as they do for WIT).
  - Any other contract is defined by a plugin of the same publisher, which ships the file
    in its package (`contracts/<id>.json`). `local.*` contracts are for one computer, like
    `local.*` plugins.
  - Any plugin may **provide** or **use** any contract, whoever defined it.
- **File.** One JSON file per contract:

  ```json
  {
    "id": "kumikit.usage@1",
    "title": "Plan limits",
    "description": "Account plan limits that agent providers report, and reading them on demand.",
    "topics": {
      "limits": { "scope": "core", "data": { "$ref": "#/$defs/snapshot" } }
    },
    "methods": {
      "read-limits": { "params": { "type": "object" }, "result": { "$ref": "#/$defs/limits" } },
      "refresh": { "params": { "$ref": "#/$defs/refresh" }, "result": { "$ref": "#/$defs/snapshot" } }
    },
    "$defs": { "…": {} }
  }
  ```

  Topic and method names follow `[a-z][a-z0-9-]*`. A topic's `scope` is `core` or
  `workspace`. Schemas are JSON Schema 2020-12.
- **Versions.** Adding an optional field, a topic or a method keeps the major version.
  Anything else is a new major version and a new id (`kumikit.usage@2`). A plugin may
  provide both while subscribers move.
- **Checking.** `kumikit plugin check` checks manifests against the contracts they name,
  and the SDK helpers serialize with the schema's types. At runtime the core checks only
  that payloads are JSON and within the size caps. It never validates them against a
  schema, so contract schemas cost nothing in the core.

The first two contracts, both in C2:

- `kumikit.usage@1`: the `limits` topic (a provider's plan limits snapshot, retained per
  provider), the `read-limits` method (served by providers that can read limits on
  demand) and the `refresh` method (served by the bundled `kumikit.usage` plugin).
- `kumikit.agent-commands@1`: the `commands` topic, workspace-scoped, with the slash
  commands a thread's agent offers, retained per thread.

### 3. Manifest

```toml
api = "^0.6"

[contributes]
# What this plugin provides: topics it publishes and methods it serves.
contracts = [{ id = "kumikit.usage@1", topics = ["limits"], methods = ["read-limits"] }]

[permissions]
# Contracts whose topics it reads and whose methods it calls.
uses = ["kumikit.usage@1"]
# Topics it is told about; `activate = false` delivers only while it is loaded anyway.
subscribe = [
  { topic = "contract:kumikit.usage@1/limits" },
  { topic = "kernel:turn.finished", activate = false },
]
workspaces = "linked"
```

- `contributes.contracts` lists what the plugin provides. Each topic and method must exist
  in the contract. Providing is not a permission, but install lists it ("provides Plan
  limits").
- `permissions.uses` lists contracts the plugin reads and calls. It allows `bus.current`
  on the contract's topics, `plugins.providers-of` and `plugins.call` for its methods.
- `permissions.subscribe` lists topics whose events are delivered to the plugin's
  `subscriber.on-event`:
  - a `contract:` topic needs its contract in `uses`;
  - a `plugin:` topic of another plugin needs nothing more;
  - a `kernel:` topic needs `workspaces` other than `none`, because every kernel topic is
    workspace-scoped (`kumikit plugin check` refuses it otherwise).

  Each entry is an activation trigger unless it says `activate = false`.
- **Install wording**, in the same plain style as the other permissions:

  | Entry | Shown as |
  |---|---|
  | `uses = ["kumikit.usage@1"]` | can read and use Plan limits (`kumikit.usage@1`) from other plugins |
  | `subscribe` a `contract:` topic | is told about Plan limits: limits (`contract:kumikit.usage@1/limits`) |
  | `subscribe` a `plugin:` topic | is told about `changes` from Git (`kumikit.git`) |
  | `subscribe` `kernel:thread.created` | is told when threads are created in your linked workspaces (or: in all workspaces) |
  | `subscribe` `kernel:turn.finished` | is told when agent turns finish in … |
  | `subscribe` `kernel:usage` | is told how many tokens agent turns use in … |
  | an entry that activates | adds "and may start to handle it" |
  | `contributes.contracts` | provides Plan limits (`kumikit.usage@1`) |

  The title comes from the contract file; without one, the id alone is shown.
- An update that adds to `uses` or `subscribe` widens the grant and asks again, like
  other permissions ([10](../spec/10-distribution.md#updates)). A change to
  `contributes.contracts` does not.
- `runtime.worlds` is dropped for 0.6 components: the host reads the world from the
  component's exports (a component that exports `provider` is a provider).

### 4. The bus

One topic namespace replaces plugin topics ([ADR 0040](0040-core-capabilities-for-ui-facing-plugins.md))
and the kernel's limits table.

- **Topic strings.**

  | Topic | Who publishes | Example |
  |---|---|---|
  | `plugin:<plugin id>/<name>` | only that plugin, for topics in its `contributes.topics` | `plugin:kumikit.git/changes` |
  | `contract:<contract id>/<name>` | plugins that list the topic in `contributes.contracts` | `contract:kumikit.usage@1/limits` |
  | `kernel:<name>` | only the kernel | `kernel:turn.finished` |

  The scope is not part of the topic: plugins pass it beside the topic. Clients add it as
  a suffix for workspace-scoped topics (`contract:kumikit.agent-commands@1/commands/<workspace>`),
  as they do today for plugin topics.
- **Messages.** A message is `{ topic, scope?, kind, key?, data }`. `kind` is a short
  name (`[a-z][a-z0-9._-]*`, at most 64 bytes) and `data` is JSON, at most 1 MiB (the
  topic payload cap of ADR 0040). The host stamps the **publisher** (the plugin id) and
  the time; a plugin cannot set them.
- **Retained values.** A message with a `key` is also stored: it replaces the value under
  `(topic, scope, key)`. The host prefixes the key with the publisher
  (`<publisher>/<key>`), so one plugin never overwrites another's value. A message with a
  key and `data` `null` removes the value.
  - Retained values are always persisted, in the core database.
  - Caps: 1 MiB per value; 256 values and 4 MiB in total per publishing plugin. Over a
    cap, `publish` fails with `limit` and nothing is stored.
  - A plugin reads them with `bus.current(topic, scope)`. A client gets them first when
    it subscribes, marked `retained`, then live messages.
  - They are deleted when their plugin is uninstalled, and a workspace's values when the
    workspace is deleted. A disabled plugin's values stay but are not served.
- **`kernel:` topics.** All are workspace-scoped (the thread's workspace). None is
  retained. Their payloads use the protocol's types:

  | Topic | Sent when | `data` |
  |---|---|---|
  | `kernel:thread.created` | a thread is created (including side threads and forks) | `{ thread }` (a `Thread`) |
  | `kernel:turn.finished` | `turn.ended` is appended | `{ thread, turn, outcome, error? }` |
  | `kernel:usage` | a `usage` event updates a turn's usage record | `{ thread, turn, provider, model, inputTokens, outputTokens, cachedInputTokens?, cost?, models? }` (the turn's total so far) |

  More kernel topics are a protocol minor change. They are for plugins; clients keep the
  `thread:`, `workspace:` and `usage` topics.
- **Delivery.**
  - Asynchronous and at most once. Publishing never blocks: it returns once the message
    is queued (and stored, when retained).
  - Each subscriber (a plugin or a client subscription) has a bounded queue of 256
    messages. When it is full, the oldest message is dropped and the drop is logged with
    the plugin id or connection.
  - Order is kept per publisher and topic. There is no order across publishers or topics.
  - A plugin gets messages through `subscriber.on-event`, one at a time on its control
    instance, like other calls. An error it returns is logged; the message is not sent
    again.
  - A plugin's subscriptions come from its manifest, so the routing table is built from
    manifests without instantiating anything ([lazy by default](../spec/00-overview.md)).
    A subscription that activates wakes the plugin for each message. One with
    `activate = false` is skipped while the plugin has no loaded instance.
  - A plugin that starts late reads retained state with `bus.current`; retained values
    are not pushed to it on activation.
- **Workspace scoping.** A workspace-scoped message reaches a plugin only if its
  `permissions.workspaces` allows that workspace, and a connection only if it may see the
  workspace. A panel sees only its tab's workspace.
- **Clients** subscribe with `events.subscribe { topic, after: 0 }` to `plugin:` and
  `contract:` topics. Every message arrives as one event kind, `bus.message`, with `data:
  { publisher, kind, key?, data, retained? }`. Like today's plugin topics there is no log:
  `after` must be 0 and `seq` counts within the subscription. This replaces the
  `plugin.topic` kind.

### 5. Plugin calls

- `plugins.providers-of(contract)` lists the enabled plugins that provide the contract,
  each with the topics and methods it provides. It needs the contract in `uses`.
- `plugins.call(target, contract, method, params)` calls a method the target provides and
  returns its JSON result. It needs the contract in `uses`, and the target must list the
  method in its `contributes.contracts` (`not-found` otherwise). `target` is either:
  - a plugin id; or
  - a qualified provider id (`kumikit.agent-claude/claude`). The host routes the call as
    plan-limit reads are routed today ([ADR 0035](0035-usage-statistics-and-plan-limits.md)):
    to the declaring plugin's component if it provides the method, otherwise to the
    provider's backend if that does, with the declaring plugin's grants, in a short-lived
    instance like a `list-models` probe. The callee gets the provider in its call context.
- The callee's `rpc.handle` receives `<contract id>/<method>` (`kumikit.usage@1/read-limits`).
- **Caller.** The host stamps the caller in the callee's `call-context`: the kernel, a
  client, or a plugin id. A plugin cannot claim another identity.
- **Re-entry guard.** Each control instance runs one call at a time, so a call into a
  plugin that is already in the call chain would wait for itself. It fails at once with
  `conflict`. A chain is at most 4 calls deep; a deeper call fails with `limit`.
- **Time.** The callee runs under its own limits (`limits.call-timeout-s` of guest time).
  The whole call, waiting in the callee's queue included, has a wall-clock deadline of
  60 s; nested calls get what remains of their caller's deadline. When it passes, the
  caller gets `limit` and the callee's blocked import returns `cancelled`.
- The calling connection, when there is one, is passed down the chain, so a callee may
  ask the user (below).
- Clients call contract methods as plugin methods, with the method name
  `<plugin id>/<contract id>/<method>` (`kumikit.usage/kumikit.usage@1/refresh`), and
  find providers in `plugin.list`, which gains `contracts`.
- **UI plugins** list the contracts they use in `[requires] uses`, shown at install and
  when an update adds one, like `[ui] network`. The panel bridge then lets a panel
  subscribe to those contracts' topics and call their methods on any plugin that provides
  them, with the tab's workspace and thread injected as for plugin methods. Panel buttons
  may bind their live text to a contract topic. An unmet `uses` does not hide a plugin.

### 6. `core.request`

`core.request(method, params)` calls a protocol method as the plugin and returns its JSON
result. It replaces `kumikit:host/client`, `kumikit:threads/client` and
`kumikit:turn/client`. Each method needs one operation in `permissions.client` (today's
names, so existing grants keep their meaning), and acts only in the workspaces
`permissions.workspaces` allows:

| Method | Needs |
|---|---|
| `workspace.list` (filtered to allowed workspaces) | `workspaces.list` |
| `thread.list`, `thread.get`, `thread.events` (new), `events.subscribe` and `events.unsubscribe` for `thread:` and `workspace:` topics | `threads.read` |
| `provider.list`, `provider.models`, `thread.create` | `threads.create` |
| `thread.send` | `threads.send` |
| `thread.steer` | `threads.steer` |
| `thread.cancel` | `threads.cancel` |
| `thread.defer` | `threads.defer` |
| `thread.queue.remove` (listing is `thread.get`'s `queue`) | `threads.queue` |
| `thread.suggestTitle` (new) | `threads.title.suggest` |
| `thread.respondApproval` | `approvals.respond` |

- Every other method fails with `permission-denied`. This keeps what each grant allows
  today; widening a grant (for example `threads.queue` to `thread.queue.move`) is a later,
  separate decision.
- The rules of the client interface stay: messages carry `from { plugin }`, approvals
  answered carry `plugin` and never `allow_always`, and `thread.create` takes `origin` and
  applies the bounded permission mode of [ADR 0034](0034-agents-start-threads.md) and
  [ADR 0038](0038-spawned-threads-ux-and-defaults.md).
- Two protocol methods are added because the WIT had operations the protocol lacked:
  `thread.events { thread, after, limit? }` (at most 200 events with `seq > after`) and
  `thread.suggestTitle { thread, title }` (sets the title unless the user renamed it;
  returns `{ updated }`). Clients may call them too.
- Events of `thread:` and `workspace:` topics a plugin subscribed to through
  `core.request` reach its `subscriber.on-event`. These subscriptions live in memory until
  the plugin unsubscribes, is disabled or the core stops; a plugin has at most 64.

### 7. Forms

A form is a small JSON Schema the UI kernel can draw without plugin code. It replaces the
question records of [ADR 0047](0047-structured-questions-on-approvals.md) and adds fields
to confirmations.

- **The subset.** The form is an `object` schema with `properties`, optional `required`
  (every property, when left out) and an optional `description` in Markdown, shown above
  the fields. Each property is one of:

  | Field | Schema |
  |---|---|
  | Text | `{ "type": "string" }`, optional `maxLength` |
  | Single choice | `{ "type": "string", "oneOf": [{ "const": "OAuth", "description": "…" }, …] }` |
  | Multiple choice | `{ "type": "array", "uniqueItems": true, "items": { "oneOf": [ … ] } }` |
  | Boolean | `{ "type": "boolean" }` |

  Every field may have `title` (a short label), `description` (Markdown), `default`, and,
  on a choice, `"x-other": true` to accept a written answer besides the options. Any
  other keyword, a `$ref` or a nested object is refused with `invalid-argument`, so every
  accepted form can be drawn.
- **Bounds**, from ADR 0047: at most 8 fields and 16 options per field; every text
  (titles, descriptions, option values, answers) at most 4096 bytes; option values unique
  and not empty; a choice needs at least one option or `x-other`.
- **ADR 0047's questions map one to one:** `id` → property name, `header` → `title`,
  `question` → `description`, an option → `{ const: label, description }`,
  `multiSelect` → the array form, `allowOther` → `x-other`. A question without options is
  a text field. Every question is in `required`.
- **Answers** are a JSON object keyed by field: a string, a list of strings or a boolean.
  The kernel checks them against the form (required fields, option values unless
  `x-other`, at most one written value in a multiple choice) and leaves the request
  pending when they fail.
- **One call, two lifecycles.** `events.ask(kind, summary, detail, form?)`:
  - **Inside a turn** (a provider's `send`) it is an approval, with ADR 0047's lifecycle:
    `approval.requested` with optional `form`, first answer wins, cancelled with the turn.
    Without a form it is a plain approval: `allow`, `allow_always` or `deny`. With a form,
    `allow` needs valid values, `allow_always` is refused, and **Approve all** skips it.
  - **Outside a turn**, during a method, command or plugin call that came from a client
    connection, it is a dialog on that connection (ADR 0040's confirmation, with an
    optional form). Without a form it is a plain confirm: confirmed or not. `allow_always`
    never comes back.
  - Anywhere else (a timer, a bus message, a tool call, a call without a connection) it
    fails with `cancelled`, as `confirm.ask` does today.
- The UI kernel owns one form renderer. It draws confirm dialogs, and the UI SDK offers it
  to UI plugins, so `ui-chat` draws question approvals with it.

### 8. WIT 0.6

Two packages, versioned in lockstep, replace all 17 directories. The kernel plugin API
becomes `0.6`.

- `kumikit:host@0.6.0`: typed OS primitives (`log`, `kv`, `secrets`, `settings`,
  `process`, `pty`, `files`, `search`, `timers`) plus `bus`, `plugins`, `core` and
  `events`.
- `kumikit:plugin@0.6.0`: the exports `lifecycle`, `rpc`, `subscriber` and `provider`, the
  provider-only import `input` (steering), and two worlds, `plugin` and `provider-plugin`.
- **`rpc.handle` carries every call into a plugin.** Besides plugin methods it receives:
  - `tool/<name>` for a tool gateway call (params: the tool input; result:
    `{ text, structured?, isError? }`);
  - `command/<id>` for a command (params: its args; result: `{ message?, view? }`);
  - `timer/<key>` for a due schedule (params: `{ due }`);
  - `<contract id>/<method>` for a contract method.

  The names cannot collide: plugin method names (`[a-z][a-z0-9_.-]*`) have no `/`, and a
  contract id always has an `@`. `tool`, `command` and `timer` are reserved as prefixes
  only.
- **Folded into records:** a model's settings into `model.options`; the per-model usage
  breakdown into the `usage` event; the steering inbox into the provider world (`input`);
  `limit.reached` into the `event` variant.

```wit
package kumikit:host@0.6.0;

interface types {
  enum error-code { permission-denied, not-found, invalid-argument, conflict, cancelled, limit, io, internal }
  record error { code: error-code, message: string }
}

interface log {
  enum level { trace, debug, info, warn, error }
  log: func(level: level, message: string);
}

interface kv {                                   // as in host@0.2.0
  use types.{error};
  get: func(key: string) -> result<option<list<u8>>, error>;
  set: func(key: string, value: list<u8>) -> result<_, error>;
  delete: func(key: string) -> result<_, error>;
  %list: func(prefix: string) -> result<list<string>, error>;
}

interface secrets {                              // permissions.secrets
  use types.{error};
  get: func(name: string) -> result<option<string>, error>;
}

interface settings {
  use types.{error};
  get: func() -> result<string, error>;          // JSON object
}

interface process {                              // as in host@0.2.0; permissions.spawn
  use types.{error};
  record spawn-request { program: string, args: list<string>, cwd: option<string>,
    env: list<tuple<string, string>>, secret-env: list<tuple<string, string>> }
  record exit-status { code: option<s32> }
  resource child {
    write-stdin: func(data: list<u8>) -> result<_, error>;
    close-stdin: func();
    read-stdout: func(max: u32) -> result<option<list<u8>>, error>;
    read-stderr: func(max: u32) -> result<option<list<u8>>, error>;
    wait: func() -> result<exit-status, error>;
    kill: func();
  }
  spawn: func(req: spawn-request) -> result<child, error>;
}

interface pty {                                  // as in host@0.4.0; permissions.pty
  use types.{error};
  record open-request { program: string, args: list<string>, cwd: option<string>,
    cols: u16, rows: u16, title: option<string>, env: list<tuple<string, string>> }
  record session-info { id: string, workspace: string, program: string, title: string, cols: u16, rows: u16 }
  open: func(req: open-request) -> result<session-info, error>;
}

interface files {                                // as in host@0.3.0; permissions.files
  use types.{error};
  use wasi:io/poll@0.2.12.{pollable};
  // entry-kind, entry, list-options, read-result, watch-kind, watch-event: unchanged
  resource watcher {
    subscribe: func() -> pollable;
    next: func(max: u32) -> result<list<watch-event>, error>;
    forward: func(topic: string) -> result<_, error>;   // a bus topic the plugin may publish to
  }
  %list: func(path: string, options: list-options) -> result<list<entry>, error>;
  stat: func(path: string) -> result<entry, error>;
  read: func(path: string, offset: u64, max: u32) -> result<read-result, error>;
  write: func(path: string, bytes: list<u8>) -> result<_, error>;
  rename: func(source: string, dest: string) -> result<_, error>;
  remove: func(path: string, recursive: bool) -> result<_, error>;
  create-dir: func(path: string, parents: bool) -> result<_, error>;
  watch: func(path: string, recursive: bool) -> result<watcher, error>;
}

interface search {                               // as in host@0.5.0; permissions.files
  use types.{error};
  // text-options, line-match, text-result: unchanged
  text: func(path: string, options: text-options) -> result<text-result, error>;
  names: func(query: string, max: u32) -> result<list<string>, error>;
}

interface timers {                               // as in host@0.2.0; permissions.schedules
  use types.{error};
  enum missed { skip, once }
  record schedule { cron: string, time-zone: option<string>, description: string, missed: missed }
  record info { key: string, schedule: schedule, enabled: bool, next-run: option<string> }
  set: func(key: string, schedule: schedule) -> result<option<string>, error>;
  delete: func(key: string) -> result<_, error>;
  %list: func() -> result<list<info>, error>;
}

interface bus {
  use types.{error};
  record message {
    topic: string,                 // plugin:…, contract:… (kernel:… is refused)
    scope: option<string>,         // workspace id for workspace topics; none = the acting workspace
    kind: string,
    key: option<string>,           // set: retained under <publisher>/<key>
    data: string,                  // JSON; null with a key removes the value
  }
  record retained { publisher: string, key: string, kind: string, data: string, time: string }
  publish: func(message: message) -> result<_, error>;
  current: func(topic: string, scope: option<string>) -> result<list<retained>, error>;
}

interface plugins {
  use types.{error};
  record provided { plugin: string, topics: list<string>, methods: list<string> }
  providers-of: func(contract: string) -> result<list<provided>, error>;
  /// `target`: a plugin id, or a qualified provider id. Params and result are JSON.
  call: func(target: string, contract: string, method: string, params: string) -> result<string, error>;
}

interface core {
  use types.{error};
  /// A protocol method, as the plugin; see the method-to-grant table. JSON in and out.
  request: func(method: string, params: string) -> result<string, error>;
}

interface events {
  use types.{error};
  record tool-started { call: string, name: string, input: string }
  record tool-output { call: string, chunk: string }
  record tool-finished { call: string, ok: bool, %result: option<string> }
  record file-changed { path: string, diff: option<string> }
  record model-usage { model: string, input-tokens: u64, output-tokens: u64,
    cached-input-tokens: u64, cost: option<f64> }
  record usage { input-tokens: u64, output-tokens: u64, cached-input-tokens: u64,
    cost: option<f64>, models: list<model-usage> }
  record limit-reached { reset-at: option<string>, message: string }
  record plugin-event { kind: string, data: string }
  variant event {
    text-delta(string), text-done(string), reasoning-delta(string),
    tool-started(tool-started), tool-output(tool-output), tool-finished(tool-finished),
    file-changed(file-changed), usage(usage), limit-reached(limit-reached),
    plugin(plugin-event),
  }
  /// Inside a turn only.
  emit: func(event: event) -> result<_, error>;

  record ask-request { kind: string, summary: string, detail: option<string>, form: option<string> }
  variant answer {
    allow(option<string>),         // the form's values, JSON, when there is a form
    allow-always,                  // plain approvals in a turn only
    deny,
  }
  /// An approval inside a turn; a dialog on the calling connection outside one.
  ask: func(request: ask-request) -> result<answer, error>;
}
```

```wit
package kumikit:plugin@0.6.0;

interface types {
  record workspace-ref { id: string, root: string }
  record provider-ref { id: string, plugin: string, config: option<string> }
  variant caller { kernel, client, plugin(string) }
  record call-context {
    caller: caller,
    workspace: option<workspace-ref>,
    thread: option<string>,
    provider: option<provider-ref>,       // calls routed for a provider
  }
  record bus-event { topic: string, scope: option<string>, publisher: string,
    kind: string, key: option<string>, data: string, time: string }
  record option-value { value: string, label: string, description: option<string> }
  record model-option { id: string, label: string, kind: option<string>,
    values: list<option-value>, default: option<string> }
  record model { id: string, label: string, capabilities: list<string>, options: list<model-option> }
  record mcp-server { name: string, command: string, args: list<string>, env: list<tuple<string, string>> }
  record session-config { thread: string, workspace-root: string, model: string,
    resume: option<string>, mcp-server: option<mcp-server>, options: list<tuple<string, string>> }
  record user-input { text: string }
}

interface lifecycle {
  use kumikit:host/types@0.6.0.{error};
  activate: func() -> result<_, error>;
  deactivate: func();
}

interface rpc {
  use kumikit:host/types@0.6.0.{error};
  use types.{call-context};
  /// Plugin methods, `tool/<name>`, `command/<id>`, `timer/<key>`, `<contract id>/<method>`.
  handle: func(method: string, params: string, ctx: call-context) -> result<string, error>;
}

interface subscriber {
  use kumikit:host/types@0.6.0.{error};
  use types.{bus-event};
  on-event: func(event: bus-event) -> result<_, error>;
}

interface provider {
  use kumikit:host/types@0.6.0.{error};
  use types.{model, provider-ref, session-config, user-input};
  list-models: func(provider: provider-ref) -> result<list<model>, error>;
  start-session: func(provider: provider-ref, config: session-config) -> result<string, error>;
  send: func(session: string, input: user-input) -> result<_, error>;
  end-session: func(session: string);
}

/// Steering: messages for the running turn (ADR 0028). Inside `send` only.
interface input {
  use kumikit:host/types@0.6.0.{error};
  use kumikit:host/process@0.6.0.{child};
  use types.{user-input};
  variant read { stdout(list<u8>), eof, input(user-input) }
  take: func() -> result<option<user-input>, error>;
  read-stdout: func(child: borrow<child>, max: u32) -> result<read, error>;
}

world plugin {
  import kumikit:host/log@0.6.0;
  import kumikit:host/kv@0.6.0;
  import kumikit:host/secrets@0.6.0;
  import kumikit:host/settings@0.6.0;
  import kumikit:host/process@0.6.0;
  import kumikit:host/pty@0.6.0;
  import kumikit:host/files@0.6.0;
  import kumikit:host/search@0.6.0;
  import kumikit:host/timers@0.6.0;
  import kumikit:host/bus@0.6.0;
  import kumikit:host/plugins@0.6.0;
  import kumikit:host/core@0.6.0;
  import kumikit:host/events@0.6.0;
  export lifecycle;
  export rpc;
  export subscriber;
}

world provider-plugin {
  include plugin;
  import input;
  export provider;
}
```

A component imports only what its code calls; every import still checks its grant.

**What happens to each current package:**

| Package | Fate |
|---|---|
| `kumikit:host@0.1.0` | Deleted (not linked since [ADR 0022](0022-wit-0-2-and-dropping-0-1.md)) |
| `kumikit:host@0.2.0` | `types`, `log`, `kv`, `secrets`, `settings`, `process`, `timers` kept in `host@0.6.0`; `events` kept, `request-approval` becomes `ask`; `client` deleted, replaced by `core.request` |
| `kumikit:host@0.3.0` | `files` kept; `topics` becomes `bus`; `confirm` becomes `events.ask` |
| `kumikit:host@0.4.0` | `pty` kept |
| `kumikit:host@0.5.0` | `search` kept |
| `kumikit:plugin@0.1.0` | Deleted |
| `kumikit:plugin@0.2.0` | `lifecycle` and `rpc` kept; `commands` and `timers` fold into `rpc.handle` (`command/`, `timer/`) |
| `kumikit:provider@0.1.0` | Deleted |
| `kumikit:provider@0.2.0` | Becomes `plugin@0.6.0`'s `provider` interface and world |
| `kumikit:tool@0.1.0` | Folds into `rpc.handle` (`tool/`); its world is deleted |
| `kumikit:ask@0.1.0` | Folds into `events.ask` with a form |
| `kumikit:models@0.1.0` | Folds into `model.options` |
| `kumikit:session@0.1.0` | `emit-commands` becomes the `kumikit.agent-commands@1` contract; `emit-limit` becomes the `limit-reached` event |
| `kumikit:threads@0.1.0`, `@0.2.0` | Deleted, replaced by `core.request` |
| `kumikit:turn@0.1.0` | `input` moves to `plugin@0.6.0` (provider world); `client.steer` becomes `core.request("thread.steer")` |
| `kumikit:usage@0.1.0` | `emit-limits` becomes the `kumikit.usage@1` contract's `limits` topic; `emit-turn-usage` folds into the `usage` event; `probe` becomes the contract's `read-limits` method; the `reader` world is deleted |

### 9. One flow end to end: plan limits

1. During a turn, Claude Code reports that the 5-hour window is 42% used. The provider
   publishes it:

   ```rust
   bus::publish(&Message {
       topic: "contract:kumikit.usage@1/limits".into(),
       scope: None,
       kind: "limits".into(),
       key: Some(provider_id.clone()),            // "kumikit.agent-claude/claude"
       data: serde_json::to_string(&snapshot)?,   // { provider, limits: { plan, windows } }
   })?;
   ```

   Its manifest provides the topic and the method:

   ```toml
   [contributes]
   contracts = [{ id = "kumikit.usage@1", topics = ["limits"], methods = ["read-limits"] }]
   ```

2. The host checks that the plugin provides the topic and that `data` is JSON under
   1 MiB, stamps the publisher and time, stores the value under
   `<publisher>/kumikit.agent-claude/claude`, and queues it for every subscriber.
3. `ui-usage` (inline, `[requires] uses = ["kumikit.usage@1"]`) subscribed with
   `events.subscribe { topic: "contract:kumikit.usage@1/limits", after: 0 }`. It got every
   retained snapshot first, and now gets this one as `bus.message`. The meter in the
   thread header moves to 42%.
4. The user presses **Refresh** in the Agent usage dialog. `ui-usage` calls
   `kumikit.usage/kumikit.usage@1/refresh { provider }`.
5. The bundled core plugin `kumikit.usage` (`uses = ["kumikit.usage@1"]`; it provides
   `refresh` and `limits`) returns the stored snapshot if it read this provider less than
   60 s ago. Otherwise it calls
   `plugins.call("kumikit.agent-claude/claude", "kumikit.usage@1", "read-limits", "{}")`.
   The host routes it to the declaring plugin or its backend, as today.
6. `kumikit.usage` publishes the result on the same topic under its own key, and returns
   it. `ui-usage` shows the newest snapshot per provider.

No kernel code, protocol type or UI SDK type names plan limits in this flow.

## Rejected alternatives

- **One opaque `invoke(op, bytes)` import for everything.** It would hide which
  capability a plugin uses, so grants could not be checked per import, the SDKs would
  lose typed bindings, and OS primitives (processes, files, PTYs) need resources and
  pollables that a byte call cannot carry. Typed imports stay for what the core really
  does; JSON goes only where the core only routes.
- **CBOR or content-typed payloads.** JSON is what the protocol, the panels and the
  schemas already speak. A second encoding would need converting at every boundary to a
  client, for a size gain the 1 MiB cap makes irrelevant.
- **`ui.render`: core plugins returning UI to draw.** Core plugins contribute declarative
  UI only ([ADR 0007](0007-core-plugins-declarative-ui.md)). Forms are the one new
  declarative shape we need; anything richer is a UI plugin.
- **Rhai or another scripting language** in the core. It would add a second sandbox to
  audit, a second plugin model and memory in the core, against
  [ADR 0003](0003-wasm-first-core-plugins.md). Not in this epic.
- **Moving steering or model settings into plugins.** Both change the turn or the thread
  record, which the kernel owns ([ADR 0006](0006-kernel-owns-domain-model.md)): the kernel
  must record `input.steered` where the agent saw it, and validate settings and restart
  sessions when they change. They are folded into the provider records instead.
- **Keeping old versions linked** next to 0.6. Every linked version costs host bindings,
  glue and binary size, and nobody needs them before 1.0 (section 1). They stay only as
  adapters until the external plugins move, then go.
- **Synchronous interceptors on the turn's path** (a plugin that can change a message
  before the provider sees it). It would put plugin latency and failures into every turn.
  Not in this epic.

## Consequences

**What users see: nothing changes.** Every plugin and feature keeps working and looks the
same:

1. **Visual parity.** The confirm dialog and question approvals, now drawn by the generic
   form renderer, look and behave as today: keyboard, IME, and **Approve all** skipping
   forms.
2. **No data loss.** A data schema migration moves the stored plan-limit snapshots
   (`provider_limits`) into the retained store as `contract:kumikit.usage@1/limits`
   values of `kumikit.usage`, so the meter shows the same values after the upgrade.
   Usage statistics (`usage_records`) stay in the kernel.
3. **One re-grant at most.** External plugins that gain `uses` or `subscribe` ask for
   approval once on update. Bundled plugins need nothing.
4. **No broken step.** At every merge, the nightly with the current plugin releases works
   end to end. Adapters keep old imports working until the cutover.

**What plugin authors change:**

- `api = "^0.6"`; drop `runtime.worlds`.
- One Rust crate, `kumikit-plugin`, for every plugin (it absorbs `kumikit-tool`), and
  `kumikit-provider` for providers. Tools, commands and timers are methods of one
  `handle`; the SDK keeps typed helpers for each.
- Replace `client`, `threads` and `turn/client` calls with `core.request`; `topics.publish`
  with `bus.publish`; `confirm.ask` and `questions.ask` with `events.ask`; `emit-limits`
  and the reader with the `kumikit.usage@1` contract; `set-options` with
  `model.options`; `emit-turn-usage` with the `usage` event.
- UI plugins that read contract topics or call contract methods list the contracts in
  `[requires] uses`.

**Migration, in four steps** (the epic, #118):

1. **C1** (#119): this ADR, the spec sections marked *planned*, the policy in AGENTS.md.
2. **C2** (#120): plugin API 0.6 next to the old one; the bus, retained store, plugin
   calls, `core.request` and forms; the two contracts and the `kumikit.usage` plugin; the
   bundled plugins move to 0.6. Adapters map old imports to the new paths:
   `usage.emit-limits` publishes on `kumikit.usage@1/limits`, `usage.probe` answers
   `read-limits`, `session.emit-commands` publishes on `kumikit.agent-commands@1/commands`,
   and `ask.questions` and `confirm.ask` go through forms. One protocol bump, one UI SDK
   bump. The adapters and the migration name the two `kumikit.*` contracts; that is the
   only place the core does, and the adapters go in C3.
3. **E1–E5**: each external first-party plugin repository moves to the 0.6 SDK and
   releases.
4. **C3** (#121): delete the old WIT directories, the adapters, the `provider_limits`
   table, `usage.limits`, `usage.refresh`, `ProviderInfo.readsLimits`, the
   `plugin.topic` kind and the `questions` fields; list `host@0.6.0` and `plugin@0.6.0` in
   `wit/PUBLISHED`; drop the *planned* marks from the spec.

**Other consequences:**

- The kernel gets smaller over the epic: plan limits, slash commands and the client
  interface's per-operation glue leave it. It gains one generic store and router.
- `ProviderInfo` gains `backend?` (the plugin serving a delegated provider), so a client
  can tell from `plugin.list` whether a provider's limits can be read, replacing
  `readsLimits`.
- New footprint: the routing table is built from manifests at startup; retained values
  live in the database and are read on demand. A plugin whose subscriptions activate it
  costs an instance when its topic is busy; `activate = false` avoids that.
- Security stays the same in spirit: default deny, `uses` and `subscribe` shown at install
  and asked again when they widen, the caller stamped by the host, workspace-scoped
  messages only where the plugin or connection may act. Each new grant gets a test that
  the denied path returns `permission_denied`.
- This record partly supersedes [ADR 0028](0028-steering-a-running-turn.md) (the
  `kumikit:turn` package), [ADR 0033](0033-model-settings-and-provider-icons.md) (the
  `kumikit:models` package), [ADR 0035](0035-usage-statistics-and-plan-limits.md) (the
  kernel's plan limits), [ADR 0040](0040-core-capabilities-for-ui-facing-plugins.md)
  (plugin topics and `confirm`) and [ADR 0047](0047-structured-questions-on-approvals.md)
  (the `kumikit:ask` package and `questions` fields). Their behavior for users stays.
- Spec: [02](../spec/02-protocol.md#planned-bus-forms-and-contract-calls),
  [03](../spec/03-kernel.md#planned-bus-plugin-calls-and-corerequest),
  [04](../spec/04-plugin-host.md#planned-plugin-api-06),
  [05](../spec/05-providers.md#planned-providers-on-plugin-api-06) and
  [07](../spec/07-ui-plugins.md#planned-contracts-for-ui-plugins) describe the new
  behavior, marked *planned* until C2 lands.
