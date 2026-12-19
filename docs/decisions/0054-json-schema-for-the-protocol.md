# 0054 — A JSON Schema of the protocol, generated with schemars

- **Status:** Accepted
- **Date:** 2026-12-19

## Context

[ADR 0053](0053-core-and-client-release-independently.md) (step 5) asks for a
language-neutral description of the protocol, so a client written in Swift, Kotlin or any
other language does not have to read Rust or TypeScript. The protocol is JSON-RPC 2.0 and
is defined by the Rust types in `kumikit-protocol` ([ADR 0005](0005-json-rpc-protocol.md));
`@kumikit/protocol` is generated from them with ts-rs ([ADR 0008](0008-typescript-generation-with-ts-rs.md)).
The new description must also be generated, never written by hand.

Formats considered:

- **OpenRPC**: made for JSON-RPC, with a method list. But it describes params as a list of
  named or positional parameters, while every Kumikit method takes one params object. It
  has no notifications from the server, and Kumikit's events are notifications. Its code
  generators are few. Its type definitions are JSON Schema anyway.
- **JSON Schema 2020-12**: the format code generators (quicktype and others), validators
  and editors read in every language. It has no notion of a method, but a schema can
  describe a request per method (`method` is a `const`, `params` its type), and the method
  table fits in a few extra keywords.

Generators considered:

- **schemars 1.x** (MIT): a derive macro that, like ts-rs, reads the serde attributes the
  protocol uses (`rename_all`, `tag`/`content`, `untagged`, `flatten`, `default`,
  `skip_serializing_if`) and doc comments. It is already a dependency of the client
  workspace.
- **specta**, which ADR 0008 said to revisit for other languages: its exporters are for
  programming languages, not JSON Schema, and replacing ts-rs is not needed for this.
- **A custom generator over ts-rs output**: ts-rs produces TypeScript text, not a type
  model, so it would mean parsing TypeScript back.

## Decision

- The protocol is published as one **JSON Schema 2020-12** document,
  `web/protocol/protocol.schema.json`, generated with **schemars** from the same types as
  the TypeScript. Every protocol type derives `JsonSchema` next to `TS`.
- The document:
  - `$defs` has every type, named as in Rust and in TypeScript;
  - `RequestMessage` is a union of one request shape per method, and `NotificationMessage`
    one per notification;
  - the root validates any message on the wire (a request, a notification, a success or
    an error response);
  - `x-methods` maps each method to its params, result and description, `x-notifications`
    each notification to its params, and `x-protocolVersion` gives the version. A
    response carries no method name, so a client looks up the result type here.
- Fields are described as the reader accepts them (schemars' deserialize contract): a
  field with a default is optional. Unknown fields are allowed, as the spec requires.
- As with the TypeScript, generation is a test: `cargo test -p kumikit-protocol` fails
  when the file is stale and `KUMIKIT_BLESS=1` rewrites it. The same tests validate every
  recorded fixture against the schema.
- Each release attaches the schema as `kumikit-protocol-<tag>.schema.json`.

## Consequences

- Clients in any language can generate types from the schema and validate messages
  against it, without the Rust or TypeScript sources.
- Protocol types need both derives. Where ts-rs is told a type by hand (`#[ts(type =
  …)]`), schemars needs the same information (`#[schemars(with = …)]` or a hand-written
  `JsonSchema`), or the two disagree; the fixture tests catch most such drift.
- The schema is about 280 KB of JSON in the repository; it changes with every protocol
  change, like the TypeScript.
- Declarative UI views (07-ui-plugins) stay untyped objects in the protocol schema. A
  schema for them, and for `plugin.toml`, can follow the same approach later.
