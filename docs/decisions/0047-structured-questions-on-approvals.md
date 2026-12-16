# 0047 — Structured questions on approvals

- **Status:** Accepted; partly superseded by [0052](0052-plugin-contracts-bus-and-plugin-calls.md)
- **Date:** 2026-12-06

## Context

Some coding agents ask the user structured multiple-choice or free-text questions mid-turn
(for example, Claude Code's `AskUserQuestion` permission request). Today a provider can only
call `kumikit:host/events.request-approval`, which carries a summary and raw JSON detail and
returns a plain `allow` / `allow-always` / `deny` decision. The chat UI renders the raw JSON
and an Allow button, so the user has no way to choose options or type an answer, and the
provider has no answers to send back to the agent.

The kernel and UI kernel must not special-case any provider's tool name
([ADR 0006](0006-kernel-owns-domain-model.md)), and published WIT interfaces cannot change
in place ([ADR 0022](0022-wit-0-2-and-dropping-0-1.md)).

## Decision

Model structured user questions as an optional form on an `Approval`, reusing the existing
approval lifecycle (`awaiting_approval` status, first-answer-wins arbitration, cancel on turn
stop or restart, multi-client fan-out):

- **Protocol 0.20:**
  - `Question { id, header?, question, options, multiSelect, allowOther }`,
    `QuestionOption { label, description? }`, and `QuestionAnswer { question, values }`.
  - `Approval` gains optional `questions` (omitted when empty).
  - `thread.respondApproval` gains optional `answers`.
  - `approval.resolved` gains optional `answers` (present when an approval with questions
    was resolved with `allow`).
- **Kernel (data schema 20):**
  - `approvals` table gains nullable JSON column `questions` so incoming answers can be
    validated against the original prompt.
  - `EventSink::request_questions` enforces bounds (at most 8 questions, 16 options per
    question, 4096 bytes per text field, unique non-empty ids and option labels, and at
    least one way to answer: an option or `allowOther`).
  - `thread.respondApproval` checks answers before appending `approval.resolved`:
    - Plain approvals refuse `answers` (`invalid_params`).
    - Question approvals refuse `allow_always`, require every question to be answered on
      `allow` (one value for single-select; values must match an option label unless
      `allowOther`, with at most one written answer for `multiSelect`), and refuse `answers`
      on `deny`.
    - Invalid answers leave the approval pending.
  - `Provider::respond_answers` delivers checked answers to the running session (defaulting
    to a plain `allow` for providers that never ask questions); declines still arrive via
    `Provider::respond_approval` with `deny`.
- **WIT `kumikit:ask@0.1.0`:**
  - Additive package (`interface questions`, `world provider-questions`) linked for every
    provider without needing a `runtime.worlds` entry.
  - `questions.ask(kind, summary, detail, questions) -> result<response, error>` where
    `response` is `answered(list<answer>) | declined`.
  - Exposed in `kumikit-provider` as `kumikit_provider::questions`.
- **UI SDK 0.1.13 and `ui-chat`:**
  - `TranscriptItem` (`approval`) gains optional `answers?: QuestionAnswer[]`; the UI kernel
    fold keeps `answers` from `approval.resolved`, and `approval.respond` forwards optional
    `answers`.
  - `ui-chat` renders question approvals as an interactive form (single- or multi-select
    options with labels and descriptions, optional "Other" text input, Submit and Decline)
    instead of raw JSON, skips them in **Approve all**, and shows the chosen answers once
    resolved.

## Consequences

- Any provider whose agent asks structured questions can use `kumikit:ask@0.1.0` without
  changing the kernel or client.
- Older providers and plain tool approvals are unchanged.
- Bots that only use `kumikit:host/client.respond-approval` can still decline a question
  approval, while answering requires `thread.respondApproval` with `answers`.
- Spec updates:
  - [02-protocol](../spec/02-protocol.md#additions-in-020);
  - [03-kernel](../spec/03-kernel.md#thread-events);
  - [04-plugin-host](../spec/04-plugin-host.md#interfaces-wit);
  - [05-providers](../spec/05-providers.md#questions);
  - [06-client](../spec/06-client.md);
  - [07-ui-plugins](../spec/07-ui-plugins.md#versions).
- `kumikit-ask@0.1.0` is recorded in `wit/PUBLISHED`.
