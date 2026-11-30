# Workflow YAML → job graph (#18): design

Status: approved · built (PR #74) · 2026-11-29 · Epic #13 · Follows [the fixture builders design](2026-11-28-fixture-builders-design.md)

## Why

The jobs API doesn't return `needs:` edges, and it doesn't list jobs until they're scheduled. The graph is the app's main view, and it has to show the whole pipeline from the first second of a run. So the graph comes from the workflow files themselves, at the exact commits the run used. #19 then places API jobs onto it, and #38 lays it out.

## Goals

- Turn a run's workflow file, plus every reusable workflow it called, into a graph of plain, serialisable data: nodes, edges, groups, matrices and possible approval gates.
- Draw the file that ran, never today's version of it.
- Never panic and never hang, whatever is in the file. A broken or unreadable called file costs one node, not the whole run.
- Most tests run on plain text with no async and no network, using the mock pipeline's captured files.

## Non-goals

- **Fetching from GitHub.** #18 defines the interface and an in-memory version of it. The GitHub version, and the `#[ignore]` real-run test, move to #15 (decided, see Approaches).
- Matching API jobs to nodes (#19).
- Layout and positions (#38).
- Evaluating expressions, except filling in plain `${{ inputs.x }}` (see [Inputs](#filling-in-inputs)). `${{ matrix.x }}` in names is #19's.
- Triggers (`on:`) and links between workflows (`workflow_run`). Those are for the multi-workflow pipeline view.
- Persistence. The cache stays in memory until #14.

## Anti-goals

- Drawing a reusable workflow at its current `@main` instead of the commit that ran.
- Losing a job silently. Anything we can't resolve shows up as a node with a reason.
- A panic, an endless loop or runaway memory on a hostile or broken file. The app opens any repo the user can see.
- Inventing GitHub behaviour nobody has seen in a real run ([typed test data](2026-11-28-fixture-builders-design.md)). Where this design guesses, it says so.

## Constraints

- `gha-core` stays UI-free (`scripts/check-core-deps.sh`). New dependencies must pass `cargo deny check` and build for `aarch64-apple-ios` and `aarch64-linux-android`.
- No Tokio and no HTTP in #18. Async is only the `Source` trait and a small loader.
- Fixtures come from the mock pipeline, from permissively licensed public repos, or are written by hand. Never from private repos.

## Approaches considered

### Scope: parse only, or fetch too (decided: parse only)

- **A. Parse only, behind a `Source` trait (chosen).**
  - #18 reads files through "give me this file at this SHA".
  - Tests and fixture mode (#72) use an in-memory version, and #15 adds the GitHub one.
  - Chosen because #15 comes after #18 and #19 in the epic. Fetching here would make HTTP and auth decisions that belong to #15.
- **B. Fetch in #18 with a minimal HTTP fetcher.** Rejected: #15 would rework it.
- **Do #15 first.** Rejected: the open risk is #19 (can API names be matched back to YAML?), and #15 does nothing to reduce it. #18 and #19 need no network, because every file is already captured.

### YAML crate (decided: `serde-saphyr`)

- **A. `serde-saphyr` 2.x into typed structs (chosen).**
  - Resolves anchors, and GitHub Actions accepts them (the mock files use them).
  - Fuzz-tested and built not to panic. Has size limits against alias bombs, and rejects duplicate keys, so two jobs with one id is an error.
  - Pure Rust, MIT/Apache. *(Corrected while building: with only the `deserialize` feature it still pulls about 15 small crates, among them `granit-parser`, `encoding_rs` and `annotate-snippets`, all under licences `deny.toml` allows.)*
  - Same typed pattern as `gha_core::github::actions`.
  - Version 3 is in release candidate. Pin 2.x and expect one upgrade.
- **B. `saphyr`, walking a generic tree by hand.** Rejected: much more untyped, hand-written code to maintain.
- **Ruled out:**
  - `serde_yaml_ng` / `serde_norway`: no release since 2024, still on the machine-translated C parser.
  - `yaml-rust2`: superseded by `saphyr`.
  - `marked-yaml`: small and quiet.
  - `serde_yaml`: unmaintained.

### Inputs in called workflows (decided: fill in plain ones)

- **A. Fill in plain `${{ inputs.x }}` (chosen).** Without it, all four mock gates read `mock-${{ inputs.environment }}` and can't be told apart until the run reaches them.
- **B. Keep everything as written.** Rejected for that reason.

## Design

### Getting the files in

**The `Source` trait** (`gha_core::workflow::source`). One method for now:

```rust
async fn file(&self, repo: &RepoName, path: &str, sha: &str) -> Result<String, SourceError>;
// RepoName { owner, repo }
// SourceError: NotFound | NoAccess | Other(String)
```

- #15 maps its error types onto `SourceError`. #72 adds "this run" and "its jobs" when fixture mode needs them.
- **The in-memory version** is a map from `(repo, path, sha)` to text. It ships in `gha-core`, not in `gha-core-testing`, because fixture mode (#72) uses it in a dev build of the desktop app. Helpers load the captured fixture folder and the repo's own `.github/workflows/mock-*.yml`. *(My call: placement.)*

**The loader** is a small async function that takes a `WorkflowRun`:

1. **`path` starts with `dynamic/`:** return "no workflow file" without fetching. Seen on real runs: `dynamic/dependabot/dependabot-updates` and `dynamic/agents/copilot-pull-request-reviewer` (rust-lang/rust, github/docs, tokio-rs/tokio, checked 2026-11-29).
2. **Fetch the run's own file** (`repository.full_name`, `path`, `head_sha`) **and every entry in `referenced_workflows`** (`location()`, at the entry's `sha`).
   - Fetch concurrently. *(How is the builder's call, e.g. `futures::future::join_all`. No Tokio.)*
   - `referenced_workflows` already lists every call, nested ones included, at the SHA that ran. So nothing is discovered while parsing.
   - A failed fetch of the run's own file is an error for the whole workflow. A failed fetch of a called file is kept as that file's `SourceError`.
3. **Hand the texts to the builder**, which is synchronous and pure. Almost all tests target the builder directly.

**Matching `uses:` to `referenced_workflows`:**

- **Remote** (`owner/repo/path@ref`): match an entry whose `path` equals the `uses:` string exactly. Fetch it at the entry's `sha`. The captured run calls `report.yml@main`, recorded at `sha` `3a5fb8c…`.
- **Local** (`./.github/workflows/x.yml`): match the entry with the same owner, repo and file as **the file that contains the call**. In this repo, local entries carry the run's own SHA. Unverified: no real run has shown a local call inside a cross-repo file yet. If more than one entry matches, the call is unresolved rather than guessed.
- **No match, a failed fetch, or a broken called file:** the calling job becomes an unresolved node carrying the reason. The rest of the run still builds.

**Prerequisite from #73:** `ReferencedWorkflow::location()` must split at the first `@` after `.yml`/`.yaml`, not the last `@`. Fix it test-first as part of #18. Without the fix, a ref like `dependabot/npm_and_yarn/@types/node-20` points the fetch at the wrong file.

### Reading a file

Typed structs for only what the graph reads. Unknown keys are ignored, and `jobs` keeps file order (e.g. with `indexmap`, the builder's call).

- **`jobs`:** required. A file without it is an error.
- **Per job:**
  - `name`
  - `needs`: a string or a list
  - `if`: text. YAML may give a bool. Keep it as text.
  - `uses`
  - `with`: a map of scalars or expression strings
  - `strategy.matrix`
  - `environment`: a string, or `{name, url}`
- **`on.workflow_call.inputs.*.default`,** used for [Inputs](#filling-in-inputs).
- **Matrix:** either an expression string, or a map whose dimensions are lists or expression strings, plus `include` / `exclude`, each a list or an expression. Values can be strings, numbers, bools, or (in `include`) nested maps and lists.
- **Errors carry a line number where the crate gives one.** Invalid YAML always has one. For errors found after parsing (unknown `needs`, a cycle), include the job's line if `serde-saphyr` can report positions per job. Otherwise name the job id. *(To confirm during planning.)*
- **Size limits:** use `serde-saphyr`'s budget, plus a maximum file size. *(Values are the builder's call.)*

### The graph

```text
WorkflowGraph { file: FileRef, name: Option<String>, nodes: Vec<Node>, edges: Vec<Edge> }
Node   { id: NodePath, job_id, name: Option<String>, condition: Option<String>,
         environment: Option<Environment>, matrix: Matrix, kind: NodeKind }
NodeKind = Job | Call(WorkflowGraph) | Unresolved { uses: String, reason: UnresolvedReason }
Matrix = None | Static(Vec<Combination>) | RuntimeOnly(RuntimeMatrix)   // see Matrices below
Combination = ordered list of (key, MatrixValue)
Edge   { from: NodePath, to: NodePath }   // both in the same WorkflowGraph
FileRef { repo: RepoName, path, sha }
```

The names are indicative. The builder may rename them. Everything derives `Serialize`/`Deserialize`.

- **One node per YAML job.**
  - The id is the path of YAML job ids from the top, e.g. `test-develop/e2e/shard`. Display names are never used, so the two `smoke (${{ matrix.brand }})` jobs in `mock-merge.yml` stay distinct.
  - `name` is as written, after [inputs](#filling-in-inputs) are filled in. `None` when absent, and #19 falls back to the id.
- **Edges come from `needs:`,** between jobs in the same file only.
  - A `needs` on a calling job means "after everything in that group".
  - Errors: a `needs` naming an unknown job, and a cycle (self-`needs` included). The cycle error names the jobs in it.
- **A calling job is a group** (`NodeKind::Call`) holding the called file's whole graph.
  - Each call gets its own copy, because each has its own inputs. `mock-_deploy.yml` appears four times: develop, staging, preprod, prod.
  - Nesting past a depth limit is an error, so a self-referencing fixture can't loop. *(Limit: 10, as GitHub's own nesting limit was understood to be at the time of writing. Check the current docs when building.)*
- **`condition`** is the `if:` text, kept as written. The UI shows "conditional". Inputs are not filled in here.
- **`environment`** is the name (string, or `name` of the map), after inputs are filled in. It is only a *possible* gate: the YAML can't say whether the environment requires a reviewer.
- **Matrices** stay on their node and are not split into copies:
  - **Written out:** apply `exclude`, then `include`, following GitHub's documented rules.
    - An `exclude` entry removes every combination it partly matches.
    - An `include` entry is added to every *original* combination (those left after `exclude`) where it overwrites none of the original values. Values added by an earlier `include` may be overwritten. If it fits no combination, it becomes a new one, and later entries never extend it. *(Corrected while building: GitHub's docs example with `fruit: banana` shows this.)*
    - A matrix with only `include` gives one combination per entry.
    - Keep the matrix's key order. #19 needs it, because names list values in matrix order.
    - The mock's Lighthouse matrix gives 6 combinations: 3 brands × 2 profiles, minus `(cobalt, desktop)`, plus `(aurora, tablet)`.
  - **Any part from an expression** (the whole matrix, a dimension, `include` or `exclude`): `RuntimeOnly`. It keeps everything that *is* written out, because #19 needs the keys in order to predict default names like `id (v1, v2)`. *(My call, after review.)* It holds:
    - each dimension in order, as either its written values or its expression text;
    - `include` and `exclude`, each as written entries or an expression;
    - or, when the whole `matrix:` is one expression, just that text.

    No combinations are worked out, even when only one part is unknown.
  - **More than 256 combinations** (GitHub's per-job limit): an error for that workflow.
  - **Too much work to work out** (more than 65,536 combinations before `exclude`, or more than 4,000,000 steps across the product, `exclude` and `include`): also an error for that workflow. *(Added while building, after review: a few KB of YAML could otherwise take gigabytes or minutes.)* Filled-in names and environments longer than 1 KB stay as written, for the same reason.
  - A matrix on a calling job goes on the group. `test-develop/e2e` is a run-time brand matrix around one `shard` node with 8 combinations.
- **Unresolved calls** keep the `uses:` text and a reason: not found, no access, not in `referenced_workflows`, ambiguous, or that file's own parse error.

### Filling in inputs

When building a called file's graph, bind each of its inputs:

1. The caller's `with:` value, if it's a literal (string, number, bool).
2. Else, if it's exactly `${{ inputs.y }}` and `y` is bound in the caller, that binding. This follows values passed straight through, e.g. `merge → _deploy → _deploy-brand`.
3. Else, if `with:` doesn't set it and the input has a literal `default`, the default.
4. Else, unbound.

Then replace each `${{ inputs.x }}` (whitespace allowed inside the braces) whose `x` is bound, **in `name` and `environment` only**. Anything else stays as written.

Result in the mock:

- the four gates read `mock-develop`, `mock-staging`, `mock-preprod` and `mock-prod`;
- `Monitor ${{ inputs.environment }}` reads `Monitor staging`;
- `e2e (${{ inputs.brand }}, ${{ matrix.shard }}/8)` keeps `inputs.brand`, because the brand comes from the caller's run-time matrix. #19 binds it per instance.

Bools are written as `true`/`false`.

### Scalars keep their source text

*(My call, after review.)* Matrix values and `with:` values keep the text as written in the file, plus their kind (string, number, bool).

- **Why:** `3.10` is the known risk. GitHub probably reads it as a number and shows `3.1` in job names, but no run we've captured shows it. Keeping the source text loses nothing, and #19 decides how to render each kind once a real run shows it. Per the typed-test-data rule, #18 doesn't guess.
- **If `serde-saphyr` can't hand back a scalar's source text,** keep the parsed value and note the gap for #19.

### Cache

**Per file, not per graph.** *(My call, after review.)*

- **Why not cache the whole graph by the run's file?** Two runs at the same `head_sha` can call `report.yml@main` and get different commits of it. A whole-graph cache keyed by `(repo, path, head_sha)` would draw the old one, which breaks the first anti-goal. It would also cache an `Unresolved` node for a file that only failed to fetch.
- **The cache:** an in-memory map from `(repo full_name, path, sha)` to that one file's **parse result** (the typed file, or its parse error).
  - The loader looks up every file the run needs (its own, plus each `referenced_workflows` entry at its `sha`) and fetches only the ones missing.
  - The builder then assembles a fresh graph for each run from those parsed files. Assembly is cheap: no I/O, and a few hundred nodes at most.
- **Keyed by name, not `repo_id`:** `WorkflowRun` only carries `repository.full_name`. #14 may move the key to the id.
- **Parse errors are cached,** because the same file at the same SHA always gives the same error.
- **Fetch failures (`SourceError`) are not cached.** `NoAccess` can change when the user is given access.
- **ARCHITECTURE.md's `workflow_defs` row** becomes "parsed YAML per file", and the "graph built from it" part is dropped (see [Docs and issues to update](#docs-and-issues-to-update)).

### Errors

A `WorkflowError` per file, with the file's `FileRef`, a line where known, and a kind:

- invalid YAML;
- no `jobs`;
- unknown `needs` (job and missing name);
- cycle (jobs);
- matrix too large;
- nesting too deep;
- too many jobs: more than 5,000 nodes in one graph, calls included. *(Added while building: without a cap, a file that calls itself ten times per level for ten levels would build 10¹⁰ nodes.)* Like nesting too deep, it turns the call that crosses it into an unresolved node;
- top-level fetch failed (`SourceError`);
- too big for the size limits.

Messages are plain sentences the UI can show as they are. "No workflow file" is a separate outcome, not an error.

## Tests

- **Captured files:**
  - Build the full graph of the captured happy-path run (`crates/core/tests/fixtures/merge-happy-path/`) through the in-memory `Source` and the loader. This is the end-to-end test.
  - Assert the shape: top-level jobs, the four `mock-_deploy` groups with filled-in gates, Lighthouse's 6 combinations, `dictionary` and the brand matrices as run-time only, `report` resolved from the other repo at `3a5fb8c…`, `auto-rollback` conditional, and the two `smoke` nodes distinct.
- **The repo's own `.github/workflows/mock-*.yml`.** A change to the mock files that breaks the parser should fail CI. *(My call, after review.)* This is also the pattern #72 uses for states that were never captured.
  1. **Each file parses on its own.** No YAML errors, no unknown `needs`, no cycles.
  2. **The current `mock-merge.yml` and `mock-rollback.yml` also build full graphs.**
     - The in-memory `Source` loads the repo's files under a SHA the caller passes in (a placeholder such as `"local"`).
     - The run comes from `gha-core-testing`'s `run().referencing(…)`, with an entry for each local call at that SHA.
     - `report.yml` comes from the captured copy.
     - Every call must resolve. An `Unresolved` node fails the test, so it really checks the called files.
- **In-memory `Source` API:** insert one file at `(repo, path, sha)`, and load a folder of files under one repo and SHA. That covers both the captured fixture and the repo's own files.
- **Unit tests on the builder,** with short YAML strings written inside the tests (no new fixture files):
  - each matrix rule (`exclude` partial match, `include` extend vs add, include-only, a value containing a comma, over 256);
  - `needs` as string and list;
  - unknown `needs`, a cycle and a self-`needs`;
  - invalid YAML with a line;
  - anchors and aliases;
  - an alias bomb rejected;
  - duplicate job ids;
  - `environment` as string and map;
  - `if:` as a bool;
  - each inputs binding rule;
  - nesting too deep;
- too many jobs: more than 5,000 nodes in one graph, calls included. *(Added while building: without a cap, a file that calls itself ten times per level for ten levels would build 10¹⁰ nodes.)* Like nesting too deep, it turns the call that crosses it into an unresolved node;
  - each unresolved reason, `404` included.
- **The loader:** `dynamic/` paths, a top-level fetch failure, a called-file failure becoming an unresolved node, and a remote `uses:` fetched at the entry's `sha` rather than its `@ref`. An in-memory `Source` that records which `(repo, path, sha)` it was asked for proves the last one.
- **No network in any test.** The real-run `#[ignore]` test moves to #15.

## Docs and issues to update

- **#18 body:**
  - Scope says "parse only, behind `Source`".
  - Remove "fetching works against a real public run".
  - Fixtures: "the captured run and the repo's mock files, broken cases inline in tests".
  - Note the `serde-saphyr` choice, the inputs fill-in, and the #73 `location()` fix.
  - Cache: per file, with the graph rebuilt for each run (it says "a graph is fixed for each `(repo_id, path, sha)`" today).
- **#15 body:** add the GitHub `Source` and an `#[ignore]` test that builds a real run's graph.
- **#73:** tick the `location()` item when #18 fixes it.
- **#72:** its description of `Source` stays right. #18 adds only `file`.
- **ARCHITECTURE.md:**
  - Under "Constraints from GitHub", note that reusable workflows are drawn at the `sha` in `referenced_workflows`.
  - Add a short "Workflow graph" paragraph (one node per job, groups for calls, matrices on the node, inputs filled in) linking here.
  - Change the `workflow_defs` row in "Local storage" to "parsed YAML per file", and drop "and the graph built from it". The graph is rebuilt for each run (see [Cache](#cache)).

## Left to the builder

- Module layout under `gha_core::workflow` and exact type names.
- How concurrency is done in the loader (no Tokio), and which executor the loader tests use (e.g. `pollster` as a dev-dependency).
- The size-limit values.
- Ordered maps (`indexmap` or a custom visitor).
- How `MatrixValue` represents nested maps and lists, as long as names can be rendered from scalars.
