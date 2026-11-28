# Typed fixture builders (#65, PR #71): design

Status: built (PR #71) · 2026-11-28 · **Changed in review:** the builders live in a separate `gha-core-testing` crate instead of a `test-support` feature, because Cargo's feature unification leaked the feature into `gha-ffi` in workspace-wide `--all-targets` builds · Follows [the mock pipeline design](2026-11-28-mock-pipeline-design.md)

## Why

PR #71 committed 8 captured runs as raw JSON: 143 files, 8.6 MB. That's too big to review. It's untyped, so a change to GitHub's API contract would mean hand-editing about a hundred files. It's very repetitive (the same 8 workflow files copied six times). And without AI help it would be impractical to maintain. Fixtures should be **typed, small, readable, and maintainable by a person**, while still being checked against what GitHub really sends.

## Goals

- Rust types for the parts of the GitHub Actions API the core reads. A contract change is fixed in one type, and the compiler finds every use.
- Builders that let a test state only what it's about, in a few lines.
- A few real captures, kept only to prove the types match GitHub (contract tests) and to give #19 one realistic end-to-end case.
- PR #71 shrinks to about 20 fixture files and under 1 MB, and still closes #65.

## Non-goals

- The GitHub client itself (#15): HTTP, ETags, pagination. Only the response *types* move earlier.
- Parsing workflow YAML (#18) or matching jobs (#19). The builders are their test input.
- Types for fields the core doesn't use yet.

## Anti-goals

- Builders that invent GitHub behaviour we haven't seen. Every non-obvious builder case links to the real run that showed it.
- Test-only code in the shipped app or the mobile builds.

## Approaches considered (decided: A)

- **A. Typed builders plus a few real captures (chosen).**
- **B. Slim the captured JSON**, keeping fewer fields and one copy of each workflow file. Rejected: still untyped, and still means file edits when the API changes.
- **C. Builders only.** Rejected: nothing would notice when GitHub's API changes.

## Design

### Types: `crates/core/src/github/actions.rs`

- **`WorkflowRun`:** `id`, `name`, `display_title`, `event`, `status`, `conclusion`, `head_sha`, `head_branch`, `path`, `run_attempt`, `run_number`, `created_at`, `run_started_at`, `updated_at`, `html_url`, `referenced_workflows: Vec<ReferencedWorkflow>`, and `repository` (only `full_name`).
- **`ReferencedWorkflow`:** `path`, `sha` and `ref`, with a method that splits `path` into owner, repo, file and ref.
- **`Job`:** `id`, `run_id`, `run_attempt`, `name`, `workflow_name`, `head_sha`, `status`, `conclusion`, `created_at`, `started_at`, `completed_at`, `html_url`, `steps: Vec<Step>`.
- **`JobsPage`:** `total_count` and `jobs`, the shape of one page of `/attempts/{n}/jobs`.
- **`Step`:** `name`, `number`, `status`, `conclusion`, `started_at`, `completed_at`.
- **`Approval`:** `state`, `environments` (names), and `comment`. The user is left out: we don't show who approved.
- **`Status`** is an enum: `Queued`, `InProgress`, `Completed`, `Waiting`, `Requested`, `Pending`.
- **`Conclusion`** is an enum: `Success`, `Failure`, `Cancelled`, `Skipped`, `Neutral`, `TimedOut`, `ActionRequired`, `Stale`, `StartupFailure`.
  - Both enums have `#[serde(other)] Unknown`, so a new value from GitHub doesn't break deserialization. `Option` is used where the API gives `null`.
- **Unknown fields are ignored.** A field GitHub *adds* breaks nothing. A field we use that is removed, renamed or changes type fails the contract test.
- **Timestamps stay `String`** (ISO 8601) for now. Picking a date crate waits for the timeline work, where durations are actually calculated. *(My call.)*
- **Dependencies:** `serde` with `derive`, and `serde_json`. Both are MIT/Apache, mobile-safe, and the first dependencies `gha-core` has.

### Builders: `crates/core/src/testing/`

- **Behind a `test-support` cargo feature:**
  - `#[cfg(any(test, feature = "test-support"))] pub mod testing;`
  - `gha-core` lists itself as a dev-dependency with that feature, so its integration tests can use it.
  - Release builds and `gha-ffi` never include it.
- **Entry points:** `run()`, `job(name)` and `approval(env)`, each returning a builder with realistic defaults copied from the real capture: ids, timestamps, `html_url` shapes, the three steps every mock job has. A test sets only what it cares about.
- **State helpers:** `.queued()`, `.in_progress()`, `.succeeded()`, `.failed()`, `.cancelled()`, `.skipped()`, `.waiting()`, `.attempt(n)`.
- **Run helpers:** `.with_jobs([...])`, `.referencing("owner/repo/path@ref", sha)`.
- **`.pages(per_page)`** splits a job list into `JobsPage`s, for pagination tests.
- **Named quirks**, each with a doc comment linking to the run that showed it:
  - `skipped_matrix_caller(prefix, template)` gives one skipped job whose name keeps the literal `${{ matrix.… }}` (run 46156514849).
  - `mock_merge_job_names(brands)` gives the 116 real job names of a full Mock merge run, built in code from brands × shards × environments (checked in a test against the real capture). It's the realistic input for #19.
  - Duplicate names, such as `smoke (aurora)` for preprod and prod, come from the same helper.
- **A module doc** explains how to add a case and how to refresh the real captures. That's the "maintainable without AI" part.

### Real captures kept: `crates/core/tests/fixtures/`

| Kept | Files | Used for |
|---|---|---|
| `merge-happy-path/`: `run.json`, `jobs/attempt-1.json` (116 jobs), `approvals.json`, `fixture.json`, and the 8 workflow files at that commit | 12 | Contract tests for `WorkflowRun`, `JobsPage`/`Job`/`Step`, `ReferencedWorkflow` and `Approval`. Checking `mock_merge_job_names`. One end-to-end test for #19 |
| `merge-rerun/`: `run.json`, `jobs/attempt-1.json`, `jobs/attempt-2.json`, `fixture.json` | 4 | What a re-run attempt contains is GitHub's behaviour. It's checked against the builders' `.attempt(n)` |

That's 16 files, about 640 KB. The other six fixtures, the 60 snapshots and the copies of the workflow files are removed. Their cases become builder tests, written in #18/#19 as those issues need them.

**Contract tests** go in `crates/core/tests/github_contract.rs`. Each one deserializes a kept file into its type and checks a few values that matter (for example, 116 jobs, one of them named `Test develop / lighthouse (aurora, mobile, slow 4G)`, and the run's `referenced_workflows` including the cross-repo `report.yml`).

### The capture script

`scripts/capture-fixture.py` stays as the way to refresh the real captures. It's unchanged except for one new flag, `--no-workflows`, used for `merge-rerun`, whose workflow files are the same as the happy path's. `--watch` and snapshots stay available for investigating, but aren't committed.

### Docs and issues

- **`docs/mock-pipeline.md`:** the fixtures section covers the builders, the two kept captures, and how to refresh them.
- **ARCHITECTURE.md:** "Mock pipeline" mentions the typed builders. "Notes on the core" adds `serde`/`serde_json`.
- **#65 body:** the fixtures line now says "two real captures plus typed builders".
- **#15 body:** the response types already exist in `github::actions`. #15 adds the HTTP client around them.
- **PR #71:** new title and description.

## Left to the builder

- Exact builder method names beyond those above, and the default values.
- Whether `mock_merge_job_names` lives in `testing` or in a test, as long as it's checked against the capture.
