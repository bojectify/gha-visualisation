# Typed Fixture Builders Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace PR #71's 143 raw fixture files with typed GitHub Actions models in `gha-core`, test builders behind a `test-support` feature, and two real captures that serve as contract tests.

**Architecture:**
- **Types:** serde structs and enums in `crates/core/src/github/actions.rs`.
- **Builders:** in `crates/core/src/testing/`, compiled only under `cfg(test)` or the `test-support` feature, which `gha-core` turns on for its own integration tests through a dev-dependency on itself.
- **Captures:** two real ones, `merge-happy-path` and `merge-rerun`, which `crates/core/tests/github_contract.rs` checks against the types.

**Tech Stack:** Rust 2024 (`tab_spaces = 2`), `serde` (derive) + `serde_json`, Python 3 stdlib for the capture script.

**Spec:** `docs/superpowers/specs/2026-11-28-fixture-builders-design.md` (and the parent `2026-11-28-mock-pipeline-design.md`)

## Global Constraints

- Work on branch `chore/65-mock-fixtures` (PR #71). Commits are pre-approved. Pushing to it is pre-approved, since the PR already exists. Issue edits need the owner's go-ahead.
- `gha-core` gains only `serde` (features `derive`) and `serde_json` as normal dependencies. No UI crates (`scripts/check-core-deps.sh` must pass), and nothing that fails to cross-compile to iOS/Android.
- Test-only code never compiles into a normal build: `#[cfg(any(test, feature = "test-support"))]`.
- Unknown JSON fields are ignored (no `deny_unknown_fields`). `Status` and `Conclusion` have `#[serde(other)] Unknown`.
- Timestamps are `String`.
- The approval type has no user field.
- CI commands that must stay green: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`, `scripts/check-core-deps.sh`, and `cargo deny check`.
- No reference to any real organisation, and no personal identity, in fixtures or code.

## Review Focus

1. **A new enum value from GitHub** (e.g. a status `"expected"`) must deserialize to `Unknown`, not fail the whole jobs page. The unit test is in Task 2.
2. **A `referenced_workflows` path whose ref contains `/`** (`…/x.yml@refs/heads/feature/y`) must split at the `@`, not at a `/` inside the ref. The unit test is in Task 2.
3. **`.pages(100)` on exactly 100 jobs** gives one page, not a second empty one. On 0 jobs, it gives one empty page with `total_count: 0`. Tests are in Task 3.
4. **A normal `cargo build -p gha-desktop`** must not compile the `testing` module. This is checked in Task 3 by building `gha-ffi` and grepping `cargo tree -e features`.
5. **The re-run capture's facts**, which #19 relies on: attempt 2 lists every job (116) with `run_attempt == 2` and new ids, and the jobs that weren't re-run keep attempt 1's timestamps. They're asserted in the Task 2 contract test, so a builder can never contradict them silently.

---

### Task 1: Shrink the fixtures and add `--no-workflows`

**Files:**
- Modify: `scripts/capture-fixture.py`, `scripts/tests/test_capture_fixture.py`
- Delete:
  - `crates/core/tests/fixtures/{after-merge,merge-auto-rollback,merge-failed-shard,merge-gate-cancelled,merge-two-brands-skips,rollback-prod}/`
  - `crates/core/tests/fixtures/merge-happy-path/jobs/snapshots/`
  - `crates/core/tests/fixtures/merge-rerun/workflows/`
  - `crates/core/tests/fixtures/merge-rerun/approvals.json`

**Interfaces:**
- Produces:
  - `capture(..., include_workflows: bool = True)`;
  - CLI flag `--no-workflows`, which passes `include_workflows=False`;
  - `fixture.json` gains `"workflows_included": <bool>`.

- [ ] **Step 1: Write failing tests**
  - `test_capture_no_workflows_skips_files`: with `include_workflows=False`, no `workflows/` directory is written, `FakeApi.calls` has no `"raw"` entries, and `fixture.json["workflows_included"] is False`.
  - `test_main_no_workflows_flag`: `main([URL, "--name", "fx", "--out", root, "--no-workflows"])` returns 0, and `fx/workflows` doesn't exist.
- [ ] **Step 2:** Run `python3 -I -m unittest discover -s scripts/tests -v`. Expected: the 2 new tests fail.
- [ ] **Step 3:** Implement the parameter and the flag. Update the module docstring's usage line.
- [ ] **Step 4:** Run the tests. Expected: 25 pass.
- [ ] **Step 5:** Delete the listed paths with `git rm -r -q`. Also delete `approvals.json` from merge-rerun, because the contract tests use the happy path's approvals. Add `"workflows_included": false` to `merge-rerun/fixture.json` by hand, to match what the flag would write.
- [ ] **Step 6:** Verify: `find crates/core/tests/fixtures -type f | wc -l` gives **16** (happy path 12: `run.json`, `jobs/attempt-1.json`, `approvals.json`, `fixture.json` and 8 workflow files; rerun 4: `run.json`, 2 attempts, `fixture.json`). `du -sh crates/core/tests/fixtures` is under 1 MB.
- [ ] **Step 7:** Commit: `Keep two real captures; add --no-workflows to the capture script (#65)`.

### Task 2: Typed GitHub Actions models and contract tests

**Files:**
- Modify:
  - `crates/core/Cargo.toml`: `serde = { version = "1", features = ["derive"] }`, `serde_json = "1"`;
  - `crates/core/src/lib.rs`: `pub mod github;`.
- Create:
  - `crates/core/src/github/mod.rs`: `pub mod actions;`, with a module doc saying the types mirror only the fields the core reads;
  - `crates/core/src/github/actions.rs`.
- Test: unit tests in `actions.rs`, and `crates/core/tests/github_contract.rs`.

**Interfaces:**
- Produces, in `gha_core::github::actions`. Everything derives `Debug, Clone, PartialEq, Serialize, Deserialize`, and the enums also derive `Eq, Copy`:
  - `enum Status { Queued, InProgress, Completed, Waiting, Requested, Pending, #[serde(other)] Unknown }`, with `#[serde(rename_all = "snake_case")]`.
  - `enum Conclusion { Success, Failure, Cancelled, Skipped, Neutral, TimedOut, ActionRequired, Stale, StartupFailure, #[serde(other)] Unknown }`, also `snake_case`.
  - `struct Repository { full_name: String }`
  - `struct ReferencedWorkflow { path: String, sha: String, #[serde(rename = "ref")] git_ref: Option<String> }`, with `fn location(&self) -> Option<WorkflowLocation>`.
  - `struct WorkflowLocation { owner: String, repo: String, file: String, git_ref: String }`. `location()` splits `path` at the **last** `@` into location and ref, then the location at the first two `/`. It returns `None` if any part is empty or missing.
  - `struct WorkflowRun { id: u64, name: String, display_title: String, event: String, status: Status, conclusion: Option<Conclusion>, head_sha: String, head_branch: Option<String>, path: String, run_attempt: u32, run_number: u64, created_at: String, run_started_at: Option<String>, updated_at: String, html_url: String, #[serde(default)] referenced_workflows: Vec<ReferencedWorkflow>, repository: Repository }`
  - `struct Step { name: String, number: u32, status: Status, conclusion: Option<Conclusion>, started_at: Option<String>, completed_at: Option<String> }`
  - `struct Job { id: u64, run_id: u64, run_attempt: u32, name: String, workflow_name: Option<String>, head_sha: String, status: Status, conclusion: Option<Conclusion>, created_at: String, started_at: Option<String>, completed_at: Option<String>, html_url: Option<String>, #[serde(default)] steps: Vec<Step> }`
  - `struct JobsPage { total_count: u64, jobs: Vec<Job> }`
  - `struct EnvironmentRef { name: String }`
  - `struct Approval { state: String, #[serde(default)] comment: String, environments: Vec<EnvironmentRef> }`, with `fn environment_names(&self) -> Vec<&str>` (deduplicated, first-seen order).

- [ ] **Step 1: Write failing unit tests** in `actions.rs` (`#[cfg(test)] mod tests`):
  - `unknown_status_and_conclusion_deserialize_to_unknown`: `"\"expected\""` gives `Status::Unknown`, and `"\"brand_new\""` gives `Conclusion::Unknown`.
  - `known_values_use_snake_case`: `"\"in_progress\""` gives `Status::InProgress`, `"\"startup_failure\""` gives `Conclusion::StartupFailure`, and serializing `Status::InProgress` gives `"\"in_progress\""`.
  - `location_local_and_cross_repo`:
    - `bojectify/gha-visualisation/.github/workflows/mock-_e2e.yml@601cb91` gives owner `bojectify`, repo `gha-visualisation`, file `.github/workflows/mock-_e2e.yml`, ref `601cb91`;
    - `bojectify/gha-mock-shared-workflows/.github/workflows/report.yml@main` gives repo `gha-mock-shared-workflows` and ref `main`.
  - `location_ref_with_slash`: `o/r/.github/workflows/x.yml@refs/heads/feature/y` gives file `.github/workflows/x.yml` and ref `refs/heads/feature/y`.
  - `location_malformed_is_none`: `"no-at-sign"`, `"o/r@main"` (no file) and `"@main"` give `None`.
  - `environment_names_dedupes`: three `mock-prod` entries give `vec!["mock-prod"]`.
- [ ] **Step 2: Write failing contract tests** in `tests/github_contract.rs`, loading files with `std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/…"))` and `serde_json::from_str`:
  - `happy_path_run`:
    - `id == 46156467562`, `status == Completed`, `conclusion == Some(Success)`, `run_attempt == 1`, `event == "workflow_dispatch"`;
    - `display_title` starts with `"Mock merge "`;
    - `referenced_workflows.len() == 7`;
    - exactly one `location()` has repo `gha-mock-shared-workflows`, file `.github/workflows/report.yml` and ref `main`;
    - `repository.full_name == "bojectify/gha-visualisation"`.
  - `happy_path_jobs`:
    - `total_count == 116` and `jobs.len() == 116`;
    - it contains a job named `Test develop / lighthouse (aurora, mobile, slow 4G)`;
    - every job has 3 steps;
    - exactly 3 jobs have `conclusion == Some(Skipped)`, all named `… / Automatic rollback`;
    - `smoke (aurora)` appears exactly twice.
  - `happy_path_approvals`: 2 approvals, environment names `["mock-preprod"]` and `["mock-prod"]` (in either order), and `state == "approved"`.
  - `rerun_attempts`:
    - attempt 1: 64 jobs, and exactly one `Failure`, named `Test develop / e2e (basalt) / e2e (basalt, 3/8)`;
    - attempt 2: 116 jobs, all with `run_attempt == 2`, no `id` in common with attempt 1, and exactly **52** jobs whose `started_at` equals the attempt-1 job with the same name (jobs that weren't re-run keep their timestamps);
    - `run.json`: `run_attempt == 2`, `conclusion == Some(Success)`.
- [ ] **Step 3:** Run `cargo test -p gha-core`. Expected: fails to compile (the `github` module is missing).
- [ ] **Step 4:** Add the dependencies and implement the types and the two methods. Give each type a one-line doc saying which endpoint it comes from.
- [ ] **Step 5:** Run `cargo test -p gha-core`. Expected: all pass. Then run `cargo clippy --workspace --all-targets --locked -- -D warnings` (after `cargo build` updates `Cargo.lock`, rerun with `--locked`), `cargo fmt --all --check`, `scripts/check-core-deps.sh` and `cargo deny check`. Expected: all clean.
- [ ] **Step 6:** Commit with `Cargo.lock`: `Add typed GitHub Actions models with contract tests against real captures (#65)`.

### Task 3: Test builders behind `test-support`

**Files:**
- Modify:
  - `crates/core/Cargo.toml`: `[features] test-support = []`, and `[dev-dependencies] gha-core = { path = ".", features = ["test-support"] }`;
  - `crates/core/src/lib.rs`: `#[cfg(any(test, feature = "test-support"))] pub mod testing;`.
- Create:
  - `crates/core/src/testing/mod.rs`, whose module doc covers what it's for, how to add a case, the rule that each quirk links to a real run, and how to refresh the captures (the `capture-fixture.py` commands for the 2 kept fixtures);
  - `crates/core/src/testing/actions.rs`;
  - `crates/core/src/testing/mock_merge.rs`.
- Test: `crates/core/tests/builders.rs`.

**Interfaces:**
- Consumes: the Task 2 types.
- Produces, in `gha_core::testing`:
  - `fn job(name: &str) -> JobBuilder`. Defaults: an id from a process-wide counter starting at 1000, `run_id` 1, `run_attempt` 1, `Completed`/`Success`, fixed timestamps (`2026-11-28T14:47:34Z` / `…36Z` / `…42Z`), `html_url` in the real `…/actions/runs/{run_id}/job/{id}` shape, and the 3 steps `Set up job`, `Run`, `Complete job`.
  - `JobBuilder` methods, each consuming and returning `Self`:
    - `.queued()` and `.in_progress()`: status set, `conclusion: None`, `completed_at: None`, and the steps adjusted to match;
    - `.waiting()`;
    - `.succeeded()`;
    - `.failed()`: conclusion `Failure`, with the `Run` step failed;
    - `.cancelled()`;
    - `.skipped()`: conclusion `Skipped`, no steps, `started_at == completed_at`;
    - `.attempt(n: u32)`, `.run_id(id: u64)`, `.id(id: u64)`;
    - `.build() -> Job`.
  - `fn run() -> RunBuilder`. Defaults: `id` 1, name `Mock merge`, `event` `workflow_dispatch`, `Completed`/`Success`, attempt 1, `repository.full_name` `bojectify/gha-visualisation`, `path` `.github/workflows/mock-merge.yml`.
  - `RunBuilder` methods: `.attempt(n)`, `.in_progress()`, `.failed()`, `.referencing(path_at_ref: &str, sha: &str)`, `.build() -> WorkflowRun`.
  - `fn approval(environment: &str) -> Approval`: approved, with an empty comment.
  - `fn pages(jobs: &[Job], per_page: usize) -> Vec<JobsPage>`. Every page has `total_count = jobs.len()`. There's always at least one page.
  - `fn skipped_matrix_caller(prefix: &str, name_template: &str) -> Job`: one skipped job named `"{prefix} / {name_template}"`, e.g. `skipped_matrix_caller("Test develop", "e2e (${{ matrix.brand }})")`. Its doc links to run 46156514849.
  - In `mock_merge.rs`: `fn mock_merge_job_names(brands: &[&str]) -> Vec<String>`. It gives every job name of a full successful Mock merge run, built from the structure of `.github/workflows/mock-merge.yml` (stages × environments × brands × shards; Lighthouse always uses the fixed `aurora`/`basalt`/`cobalt` matrix). Its doc links to run 46156467562.

- [ ] **Step 1: Write failing tests** in `tests/builders.rs`:
  - `job_defaults`: `job("lint").build()` has `Completed`, `Some(Success)`, `run_attempt == 1`, steps named `["Set up job", "Run", "Complete job"]`, and an `html_url` ending in `/job/{id}`.
  - `failed_job_marks_run_step`: `.failed()` gives `Some(Failure)`, and `steps[1].conclusion == Some(Failure)`.
  - `in_progress_job_has_no_conclusion`: `conclusion == None`, `completed_at == None` and `status == InProgress`.
  - `skipped_job_has_no_steps`.
  - `attempt_sets_run_attempt`: `.attempt(2)` gives `run_attempt == 2`.
  - `ids_are_unique`: 50 built jobs have 50 distinct ids.
  - `built_job_round_trips_through_json`: `serde_json::from_str::<Job>(&serde_json::to_string(&j)?)? == j`.
  - `pages_split_and_edge_cases`: 116 jobs at 100 per page give page lengths `[100, 16]`, each with `total_count == 116`. 100 jobs give `[100]`. 0 jobs give one page with `total_count == 0`.
  - `skipped_matrix_caller_keeps_literal_name`: the name is `"Test develop / e2e (${{ matrix.brand }})"` and `conclusion == Some(Skipped)`.
  - `mock_merge_names_match_real_capture`: `mock_merge_job_names(&["aurora","basalt","cobalt"])`, sorted, equals the sorted names from `tests/fixtures/merge-happy-path/jobs/attempt-1.json` (116).
  - `mock_merge_names_two_brands`: `mock_merge_job_names(&["aurora","cobalt"]).len() == 89`, worked out by hand:
    - checks: 5 + 2 + 8 = 15;
    - deploys: 4 environments × 2 brands × 2 jobs = 16;
    - environment tests: 2 × (16 + 6 + 1) = 46;
    - monitors: 6;
    - smoke: 4;
    - report: 2.
  - `run_referencing_parses`: `run().referencing("bojectify/gha-mock-shared-workflows/.github/workflows/report.yml@main", "abc").build().referenced_workflows[0].location().unwrap().repo == "gha-mock-shared-workflows"`.
- [ ] **Step 2:** Run `cargo test -p gha-core --test builders`. Expected: fails to compile (`testing` is missing).
- [ ] **Step 3:** Add the feature, the self dev-dependency, and the module and builders. If Cargo rejects the self dev-dependency, fall back: make the builder tests unit tests under `src/testing/` with `#[cfg(test)]`, keep the `test-support` feature for future cross-crate use, and record a ruling.
- [ ] **Step 4:** Run `cargo test --workspace --locked`. Expected: all pass. Run clippy, fmt and `scripts/check-core-deps.sh`. Expected: clean.
- [ ] **Step 5: Check isolation.** `cargo tree -p gha-ffi -e features | grep -c test-support` prints `0`. `cargo build -p gha-ffi --locked` succeeds.
- [ ] **Step 6:** Commit: `Add typed test builders for GitHub Actions runs and jobs (#65)`.

### Task 4: Docs, issues and PR #71

**Files:**
- Modify:
  - `docs/mock-pipeline.md`: replace the "Capturing fixtures" section's fixture table with the 2 kept captures plus a "Builders" paragraph (where they live, an example, the module doc), and how to refresh with `--force` / `--no-workflows`;
  - `ARCHITECTURE.md`: in "Mock pipeline", mention the builders and the 2 captures. In "Notes on the core", list `serde`/`serde_json`.

- [ ] **Step 1:** Write the doc changes. Check every path and command against the code.
- [ ] **Step 2:** Run every CI command from Global Constraints, plus `python3 -I -m unittest discover -s scripts/tests`. Expected: all clean.
- [ ] **Step 3:** Commit and push to `chore/65-mock-fixtures`. Update PR #71's title to "Typed GitHub models, test builders and two real captures (#65)" and rewrite its description.
- [ ] **Step 4:** With the owner's go-ahead, edit:
  - #65's "Done when": the fixtures line becomes "two real captures (contract tests) plus typed builders in `gha_core::testing`";
  - #15's body: add a line under Scope saying the response types already exist in `gha_core::github::actions` (from #65) and #15 wraps them in the HTTP client.
