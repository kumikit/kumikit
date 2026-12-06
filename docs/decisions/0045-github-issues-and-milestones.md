# 0045 — Track work in GitHub issues, milestones and a project board

- **Status:** Accepted
- **Date:** 2026-12-06

## Context

Until now, work was planned in Markdown files: plans in `docs/plans/`, milestones and open
questions in [12-roadmap](../spec/12-roadmap.md), and progress in the Status section of
AGENTS.md. That suited one maintainer working with agents: a plan in the repository is
easy to pick up in a new session. It does not suit other contributors. They cannot see
what is planned, claim a task, discuss a design before it is written up, or find something
small to start with, and status kept in files goes out of date.

The spec and the ADRs are different. They describe how the system behaves and why, and
they must change in the same pull request as the code. An issue cannot do that.

## Decision

1. **Plans become issues.** Work that spans several files or steps is an issue whose body
   holds the checklist that used to be a plan file; bigger work is a parent issue with
   sub-issues. Findings go in comments. `docs/plans/` is removed; finished plans stay in git
   history.
2. **Milestones are GitHub milestones.** The roadmap's future milestones, and what each
   contains, live there. 12-roadmap keeps a short history of the milestones that are done
   and links to GitHub for the rest. Open questions become issues labelled `type: design`.
3. **One project board** for the organization (Triage → Ready → In progress → In review →
   Done) gathers issues from this repository and the plugin repositories, with Area,
   Priority and Size fields.
4. **Design discussion happens in a `type: design` issue.** When it is decided, the pull
   request that implements it adds the ADR, as before. The spec and ADRs stay in the
   repository and remain the source of truth.
5. **Labels** group by `type:`, `area:` (matching the area index in AGENTS.md) and
   `status:`, plus `good first issue`, `help wanted`, `breaking`, `public-api` and
   `backport: stable`.
6. **Pull requests** close their issue (`Closes #N`), are squash-merged, and have a
   conventional-commit title, checked in CI, which becomes the commit message. `main` is
   protected by a ruleset: changes go through pull requests and the `ci-ok` check must pass.
   CODEOWNERS asks for a maintainer's review of published interfaces.
7. **Releases** follow [ADR 0044](0044-release-channels.md).

[CONTRIBUTING.md](../../CONTRIBUTING.md) describes the workflow for people; AGENTS.md
keeps the rules for agents.

## Consequences

- Contributors can see, discuss and claim work without reading the repository first.
- Agents read the issue with `gh issue view N` instead of a plan file, and need `gh`
  access to update its checklist.
- Status no longer has to be edited by hand in AGENTS.md and 12-roadmap.
- Planning history is split: before this ADR it is in `docs/plans/` in git history, after
  it in GitHub.
