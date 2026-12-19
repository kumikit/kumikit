# Kumikit client conformance kit

For people writing a Kumikit client in another language (Swift, Kotlin, Go, …) or for
another platform. The kit has a real core to run your client against, a machine-readable
schema of the protocol, and recorded messages to test your parser with. Releases attach it
as `kumikit-conformance-kit-<tag>-<target>.tar.gz` (`.zip` on Windows).

The kit's core and schema speak one protocol version: `x-protocolVersion` in
`protocol/protocol.schema.json`, also returned by `core.hello`. Until protocol 1.0 a client
must speak the same `0.MINOR` as the core, so use the kit of the release you target.

## What is inside

| Path | What |
|---|---|
| `bin/kumikit` | The core and CLI, built with the `test-hooks` feature (never in a normal release) |
| `bin/fake-acp-agent` | An agent that replays a recorded transcript, so turns are deterministic |
| `core-plugins/` | The bundled core plugins (`provider-acp` runs ACP agents) |
| `protocol/protocol.schema.json` | The protocol as JSON Schema 2020-12 |
| `protocol/fixtures/` | Recorded requests, responses, events and notifications |
| `transcripts/` | Recorded agent transcripts for `fake-acp-agent replay` |
| `examples/hello.py` | A small client (Python 3.9+, no packages) that runs one turn |

## The protocol in brief

JSON-RPC 2.0, one message per line, UTF-8. The full description is
[docs/spec/02-protocol.md](https://github.com/kumikit/kumikit/blob/main/docs/spec/02-protocol.md).

1. Connect. The simplest way, on every platform, is to run `kumikit bridge` and use its
   stdin and stdout: it copies lines to and from the core on this machine. `kumikit bridge
   --start` also starts the core when none is running. You can also open the core's
   socket (Linux, macOS) or named pipe (Windows) yourself, or a remote core's TLS
   WebSocket after pairing.
2. Send `core.hello` first, with your protocol version and client name. The result lists
   the core's capabilities and plugins. A different version gets a `protocol_mismatch`
   error.
3. Call methods: `workspace.open`, `thread.create`, `thread.send`, … Each response has the
   request's `id`. Errors carry a stable `error.data.code` (`not_found`,
   `permission_denied`, …); match on it, not on the message.
4. Subscribe to topics with `events.subscribe { topic, after }`. Events arrive as
   `events.event` notifications with a `seq` per topic. After a reconnect, subscribe again
   with the last `seq` you saw and the core replays what you missed.

Ignore fields you do not know: minor versions add optional fields.

## Using the schema

`protocol/protocol.schema.json` is generated from the Rust types the core uses
([schema](https://github.com/kumikit/kumikit/blob/main/docs/spec/02-protocol.md#schema)).

- Generate types from `$defs` with a JSON Schema code generator for your language
  (quicktype, for example). Names match the Rust and TypeScript types.
- `x-methods` maps each method name to its `params` and `result` schemas, and
  `x-notifications` maps each notification to its `params`. Responses do not name their
  method: keep the method of each request id you sent.
- The root schema accepts any message on the wire. `$defs/RequestMessage` checks a
  request's params by its `method`, `$defs/NotificationMessage` a notification's.

## Testing with the fixtures

`protocol/fixtures/methods/<method>.json` holds requests and their responses (success or
error), `events/<kind>.json` holds `events.event` notifications of one kind, and
`notifications/<name>.json` other notifications. Each file is a JSON array. They are
recorded from real sessions or written from the spec, and the core's own tests check them
against the schema. Good tests for a client:

- every fixture parses into your types and serializes back to equal JSON (ignoring field
  order);
- the messages your client sends validate against the schema.

## Running your client against the core

Run the example first. It starts the core in a temporary directory, installs an agent that
replays `transcripts/claude-text.jsonl`, opens a workspace, runs one turn and prints its
events:

```sh
python3 examples/hello.py
```

Then do the same from your client. On Linux and macOS, from the kit directory:

```sh
export PATH="$PWD/bin:$PATH"     # the core finds fake-acp-agent on its PATH
work=$(mktemp -d)
export KUMIKIT_HOME="$work/home"  # keeps the core's worktrees out of ~/.kumikit
# Your client runs this and speaks the protocol on its stdin and stdout:
kumikit bridge --start --socket "$work/core.sock" --data-dir "$work/data" \
  --bundled-plugins "$PWD/core-plugins" --exit-when-idle-ms 1000
```

`--exit-when-idle-ms` stops the core a second after the last client disconnects and no
turn is running, so a failed test leaves no core behind.

On Windows, use a pipe name such as `\\.\pipe\kumikit-test` for `--socket`. Always pass
`--socket` and `--data-dir`, so the test core never touches a core you use.

To have an agent, write a plugin folder with this `plugin.toml` (the transcript path must
be absolute) and install it while the core runs:

```toml
id = "test.recorded"
name = "Recorded agent"
version = "0.1.0"
kind = ["provider"]
api = "^0.6"
[permissions]
spawn = ["fake-acp-agent"]
[contributes]
providers = [{ id = "agent", name = "Recorded agent", acp = { command = "fake-acp-agent", args = ["replay", "/absolute/path/to/kit/transcripts/claude-text.jsonl"] } }]
```

```sh
kumikit plugin --socket "$work/core.sock" add path/to/that/folder --yes
```

The core installs its bundled plugins (among them the ACP backend this agent needs) in the
background after it starts, so wait until `provider.list` includes `test.recorded/agent`
(or for a `core.pluginsChanged` notification). Then `thread.create { workspace, provider:
"test.recorded/agent" }` and `thread.send`
run a turn that replays the transcript, whatever text you send. The other transcripts
cover a tool call the user allows (`claude-tool-allow.jsonl`, answered with
`thread.respondApproval`), one the user rejects (`claude-tool-deny.jsonl`), a tool that
needs no approval (`claude-tool-readonly.jsonl`), and a cancelled turn
(`claude-cancel.jsonl`, `thread.cancel`). A replay checks only the kind of each message
the core sends the agent, so any prompt works, but each turn needs a fresh transcript run:
a provider replays one session.

Stop the core with `core.shutdown`, then remove `$work`.

## Rendering plugin UI

Core plugins contribute declarative UI (views as JSON) and UI plugins bring their own
code. A native client renders the declarative views itself; see
[docs/spec/06-client.md, alternative clients](https://github.com/kumikit/kumikit/blob/main/docs/spec/06-client.md#alternative-clients)
and [docs/spec/07-ui-plugins.md](https://github.com/kumikit/kumikit/blob/main/docs/spec/07-ui-plugins.md).

## License

MIT, like Kumikit; see `LICENSE`.
