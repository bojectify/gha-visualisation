# Workflow YAML → job graph (#18) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Turn a run's workflow file, plus every reusable workflow it called, into a serialisable job graph. The work happens inside `gha-core`, with no network access.

**Architecture:**
- An async loader takes a `WorkflowRun`. Through a `Source` trait, it fetches the run's own file and every `referenced_workflows` entry at its `sha`, skipping files already in a per-file parse cache.
- A pure, synchronous builder then assembles the graph:
  - one node per YAML job;
  - groups for calls;
  - matrices expanded on the node;
  - plain `${{ inputs.x }}` filled in.
- Parsing uses `serde-saphyr` into typed structs. The polymorphic fields go through a span-carrying raw value.

**Tech Stack:** Rust 2024, `serde`, `serde-saphyr` 2.2, `indexmap` 2, `futures-util` 0.3 (`join_all`), `pollster` (dev, test executor).

**Spec:** `docs/superpowers/specs/2026-11-29-workflow-graph-design.md` (approved). Read it before starting any task. This plan doesn't repeat its reasoning.

## Global Constraints

- Code style:
  - 2-space indent (`rustfmt.toml`).
  - Before every commit, each of these must pass: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings` and `cargo test --workspace --locked`.
- `gha-core` must not depend on any UI crate (`scripts/check-core-deps.sh`). No Tokio and no HTTP crates.
- New dependencies:
  - Must pass `cargo deny check`.
  - Must `cargo check` for `aarch64-apple-ios` and `aarch64-linux-android`.
  - Use exactly these: `serde-saphyr = { version = "2.2", default-features = false, features = ["deserialize"] }`, `indexmap = { version = "2", features = ["serde"] }`, `futures-util = { version = "0.3", default-features = false, features = ["alloc"] }`, and dev-only `pollster = "0.4"`.
- No network in any test.
- Fixtures:
  - Use `crates/core/tests/fixtures/merge-happy-path/` and the repo's own `.github/workflows/mock-*.yml`.
  - Broken cases are inline YAML strings in tests. **Add no new fixture files.**
- Limits:
  - `MAX_FILE_BYTES = 1_048_576`
  - `MAX_COMBINATIONS = 256` (GitHub's per-job limit)
  - `MAX_PRODUCT = 65_536` (cartesian product before `exclude`, to stop memory blow-ups)
  - `MAX_DEPTH = 10` (call nesting)
  - Added while building: `MAX_NODES = 5_000` (one graph), `MAX_WORK = 4_000_000` (matrix steps), `MAX_SUBSTITUTED = 1024` (filled-in text)
- Every public graph type derives `Debug, Clone, PartialEq, Serialize, Deserialize`. Add `Eq`/`Hash` where noted.
- **Two `serde-saphyr` 2.2.0 behaviours, found by probing:**
  - `#[serde(untagged)]` enums fail on any sequence variant ("data did not match any variant"), so don't use them.
  - `deserialize_any` gives typed scalars: `3.10` arrives as `f64` 3.1. `Spanned<T>` gives byte spans (`referenced.span().byte_offset()` / `byte_len()`), and `defined` points at the anchor for an alias.
- Commits: one per task, on branch `feat/18-workflow-graph`, message `<summary> (#18)`, ending with the `Co-Authored-By` line. **Ask the user before the first commit** (working style). After that, commit each task as it passes.

## Review Focus

1. **A file with Windows line endings (CRLF)** should parse the same as LF, and no scalar text should carry a `\r`. Test it in Task 3.
2. **A huge cartesian product** (e.g. 5 dimensions of 20 values) must be rejected before it's built, not after allocating millions of combinations. Test it in Task 4.
3. **`needs: [a, a]`, `needs: []` and `jobs: {}`.** Duplicate needs give one edge, empty needs give no edges, and an empty `jobs` map is `NoJobs`. Test them in Tasks 3 and 6.
4. **A called file that calls itself** (`a.yml` calls `./a.yml` at the same SHA) must stop at `MAX_DEPTH` with an unresolved node, not recurse forever. Test it in Task 7.
5. **The same file called twice with different inputs** gets two independent groups with different substitutions. The copies mustn't share state. Test it in Task 7 (the four `mock-_deploy` groups).

---

## File structure

All new code is in `crates/core/src/workflow/`, re-exported from `gha_core::workflow`.

| File | Responsibility |
|---|---|
| `mod.rs` | Module doc (link to the spec) and `pub use` of the public types |
| `source.rs` | `RepoName`, `SourceError`, the `Source` trait, `MemorySource` |
| `value.rs` | `Value` / `ScalarKind`, and the private span-carrying `RawValue` with `resolve` |
| `error.rs` | `WorkflowError`, `ErrorKind`, `Display` sentences |
| `file.rs` | `parse_file`: YAML text → typed `WorkflowFile` / `JobDef` / `MatrixDef` |
| `matrix.rs` | `Matrix`, `RuntimeMatrix`, `expand` (exclude / include rules) |
| `inputs.rs` | `Bindings`, `bind`, `substitute` |
| `graph.rs` | Output types: `FileRef`, `NodePath`, `WorkflowGraph`, `Node`, `NodeKind`, `Edge`, `UnresolvedReason`, `Outcome` |
| `build.rs` | `Loaded`, `build_graph`: validation, nodes, edges, call resolution |
| `load.rs` | `WorkflowCache`, async `load_graph` |

Also modified:
- `crates/core/src/lib.rs` (`pub mod workflow;`)
- `crates/core/src/github/actions.rs` (`location()` fix)
- `crates/core/Cargo.toml`
- `crates/core-testing/src/actions.rs` (`RunBuilder::path`)
- `crates/core/tests/workflow_graph.rs` (new integration tests)

---

### Task 1: Fix `ReferencedWorkflow::location()` for refs containing `@` (#73)

**Files:**
- Modify: `crates/core/src/github/actions.rs` (`location()` and its doc comment, plus the tests module)

**Interfaces:**
- Produces: `ReferencedWorkflow::location(&self) -> Option<WorkflowLocation>`, unchanged signature. It splits at the first `@` that directly follows `.yml` or `.yaml`.

- [ ] **Step 1: Write the failing test** in the existing `tests` module:

```rust
#[test]
fn location_ref_with_at_sign() {
  let loc = location("o/r/.github/workflows/x.yml@dependabot/npm_and_yarn/@types/node-20").unwrap();
  assert_eq!(loc.file, ".github/workflows/x.yml");
  assert_eq!(loc.uses_ref, "dependabot/npm_and_yarn/@types/node-20");
  let yaml = location("o/r/.github/workflows/x.yaml@v1@x").unwrap();
  assert_eq!((yaml.file.as_str(), yaml.uses_ref.as_str()), (".github/workflows/x.yaml", "v1@x"));
}
```

- [ ] **Step 2: Run it and confirm it fails.** Command: `cargo test -p gha-core location_ref_with_at_sign`. Expected: FAIL. With the current `rsplit_once`, the file comes back as `.github/workflows/x.yml@dependabot/npm_and_yarn/`.
- [ ] **Step 3: Implement the change.**
  - Find the first occurrence of `.yml@` or `.yaml@`, whichever comes earlier. Split after the extension.
  - With neither, return `None`.
  - Update the doc comment to say "first `@` after `.yml`/`.yaml`".
  - `location_malformed_is_none` and the existing tests must still pass.
- [ ] **Step 4: Run the tests and confirm they pass.** Command: `cargo test -p gha-core location_`. Expected: all `location_*` tests PASS.
- [ ] **Step 5: Commit.** Message: `Split referenced workflow refs at the first @ after the file (#18, #73)`.

### Task 2: Dependencies, `Source` trait and `MemorySource`

**Files:**
- Modify: `crates/core/Cargo.toml`. Add all four dependencies from Global Constraints now, so later tasks don't touch the manifest. Add `pollster` under `[dev-dependencies]`.
- Modify: `crates/core/src/lib.rs`. Add `pub mod workflow;`.
- Create: `crates/core/src/workflow/mod.rs`, `crates/core/src/workflow/source.rs`

**Interfaces:**
- Produces:

```rust
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RepoName { pub owner: String, pub repo: String }
impl RepoName {
  pub fn new(owner: &str, repo: &str) -> Self;
  pub fn parse(full_name: &str) -> Option<Self>;   // "owner/repo"; None unless exactly one '/', both parts non-empty
  pub fn full_name(&self) -> String;
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceError { NotFound, NoAccess, Other(String) }
pub trait Source {
  fn file(&self, repo: &RepoName, path: &str, sha: &str)
    -> impl std::future::Future<Output = Result<String, SourceError>> + Send;
}
#[derive(Debug, Default)]
pub struct MemorySource { /* files + recorded requests (Mutex) */ }
impl MemorySource {
  pub fn new() -> Self;
  pub fn insert(&mut self, repo: &RepoName, path: &str, sha: &str, text: impl Into<String>);
  pub fn insert_error(&mut self, repo: &RepoName, path: &str, sha: &str, error: SourceError);
  /// Inserts every `.yml` / `.yaml` directly in `<root>/.github/workflows/` as path `.github/workflows/<name>`.
  pub fn load_repo_dir(&mut self, repo: &RepoName, sha: &str, root: &std::path::Path) -> std::io::Result<usize>;
  /// Every (repo, path, sha) asked for so far, in call order.
  pub fn requests(&self) -> Vec<(RepoName, String, String)>;
}
impl Source for MemorySource { /* unknown key → Err(SourceError::NotFound) */ }
```

- [ ] **Step 1: Write the failing tests** in `source.rs`, using `pollster::block_on`:
  - `repo_name_parse`: `"bojectify/gha-visualisation"` → owner/repo. `"a"`, `"a/"`, `"/b"` and `"a/b/c"` → `None`.
  - `memory_source_returns_inserted_and_errors`:
    - an inserted text comes back;
    - an inserted `NoAccess` comes back as `NoAccess`;
    - an unknown key is `NotFound`;
    - `requests()` lists all three calls in order.
  - `load_repo_dir_reads_repo_workflows`: `load_repo_dir(&repo, "local", <workspace root>)` (workspace root = `concat!(env!("CARGO_MANIFEST_DIR"), "/../..")`) returns at least 10. Then `file(&repo, ".github/workflows/mock-merge.yml", "local")` contains `"name: Mock merge"`.
- [ ] **Step 2: Run them and confirm they fail.** Command: `cargo test -p gha-core workflow::source`. Expected: FAIL to compile (module missing).
- [ ] **Step 3: Implement** `source.rs` and `mod.rs` to the interface above. Use `std::sync::Mutex<Vec<…>>` for the request log. The `Source` impl is a plain `async move` block over owned data.
- [ ] **Step 4: Run the tests, plus `cargo deny check` and `scripts/check-core-deps.sh`, and confirm they pass.** Expected: PASS. Deny reports no new licence or advisory errors.
- [ ] **Step 5: Commit.** Message: `Add the workflow Source trait and in-memory source (#18)`.

### Task 3: Values, errors and `parse_file`

**Files:**
- Create: `crates/core/src/workflow/value.rs`, `error.rs`, `file.rs`, `graph.rs` (only `FileRef` for now)

**Interfaces:**
- Consumes: `RepoName`, `SourceError` (Task 2).
- Produces:

```rust
// graph.rs
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FileRef { pub repo: RepoName, pub path: String, pub sha: String }

// value.rs
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScalarKind { String, Number, Bool, Null }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Value { Scalar { kind: ScalarKind, text: String }, List(Vec<Value>), Map(Vec<(String, Value)>) }
impl Value {
  pub fn string(text: &str) -> Self;           // test convenience
  pub fn scalar_text(&self) -> Option<&str>;   // Some for Scalar
  pub fn is_expression(&self) -> bool;         // String scalar containing "${{"
}

// error.rs
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkflowError { pub file: FileRef, pub line: Option<u64>, pub kind: ErrorKind }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ErrorKind {
  InvalidYaml { message: String },   // syntax, wrong shapes, duplicate keys, budget breaches
  TooLarge { bytes: usize, limit: usize },
  NoJobs,
  UnknownNeeds { job: String, needs: String },
  Cycle { jobs: Vec<String> },
  MatrixTooLarge { job: String, combinations: usize },
  NestingTooDeep { limit: usize },
  Fetch(SourceError),
}
impl std::fmt::Display for WorkflowError { /* see Step 3 */ }
impl std::error::Error for WorkflowError {}

// file.rs
pub const MAX_FILE_BYTES: usize = 1_048_576;
#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowFile {
  pub name: Option<String>,
  pub jobs: IndexMap<String, JobDef>,                  // file order
  pub input_defaults: IndexMap<String, Option<Value>>, // on.workflow_call.inputs.<id>.default
}
#[derive(Debug, Clone, PartialEq)]
pub struct JobDef {
  pub line: Option<u64>,
  pub name: Option<String>,
  pub needs: Vec<String>,                // written order, duplicates removed
  pub condition: Option<String>,         // `if:` as text; a YAML bool becomes "true"/"false"
  pub uses: Option<String>,
  pub with: IndexMap<String, Value>,
  pub matrix: Option<MatrixDef>,         // strategy.matrix
  pub environment: Option<String>,       // string, or the `name` of the map
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum MatrixDef {
  Expression(String),
  Map { dimensions: Vec<(String, DimensionDef)>, include: EntriesDef, exclude: EntriesDef },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DimensionDef { Values(Vec<Value>), Expression(String) }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum EntriesDef { Entries(Vec<Vec<(String, Value)>>), Expression(String) } // absent = Entries(vec![])
pub fn parse_file(file: &FileRef, text: &str) -> Result<WorkflowFile, WorkflowError>;
```

- [ ] **Step 1: Write the failing tests** in `file.rs`. Each uses an inline YAML string and a `FileRef` helper `fr()`.
  - `scalars_keep_source_text`: matrix `v: [3.10, '3.10', 0x1F, true, "a, b", ~]` gives `Number "3.10"`, `String "3.10"`, `Number "0x1F"`, `Bool "true"`, `String "a, b"`, `Null "~"`.
  - `alias_scalar_keeps_anchor_text`: `with: {a: &x 1.50, b: *x}` gives `b` as `Number "1.50"`.
  - `crlf_file_parses_like_lf`: the same small file with `\r\n` gives a `WorkflowFile` equal to its LF version (Review Focus 1).
  - `needs_string_list_and_duplicates`:
    - `needs: a` → `["a"]`
    - `needs: [a, b, a]` → `["a", "b"]`
    - `needs: []` → `[]`
    - `needs: {a: 1}` → `InvalidYaml`, with the job's line
  - `if_bool_is_text`: `if: true` gives condition `Some("true")`.
  - `environment_string_and_map`: `environment: dev` → `"dev"`, and `environment: {name: prod, url: https://x}` → `"prod"`.
  - `matrix_shapes`:
    - `matrix: ${{ fromJSON(x) }}` → `Expression`
    - a map with one list dimension, one expression dimension, a written `include` and `exclude: ${{ e }}` keeps all four, in key order
  - `input_defaults_read_from_workflow_call`: `on: {workflow_call: {inputs: {scale: {type: string, default: fixture}, env: {type: string, required: true}}}}` → `scale = Some(String "fixture")`, `env = None`. `on: push` → empty.
  - `anchors_resolve`: the `&sleep` / `*sleep` steps pattern from `mock-merge.yml` parses. Steps are ignored.
  - Errors:
    - `invalid_yaml_has_line`: `"jobs:\n  a: [\n"` gives `InvalidYaml`, `line == Some(2)`.
    - `duplicate_job_ids_rejected`: `InvalidYaml`, line 3.
    - `no_jobs`: missing `jobs` and `jobs: {}` are both `NoJobs` (Review Focus 3).
    - `too_large`: a text of `MAX_FILE_BYTES + 1` bytes gives `TooLarge`, checked before parsing.
    - `alias_bomb_rejected`: the 10-level `&a [*a ×10]` bomb gives `InvalidYaml` whose message contains `"budget"`.
  - In `error.rs`, `display_sentences`: test one `Display` string per kind, as in Step 3.
- [ ] **Step 2: Run them and confirm they fail.** Command: `cargo test -p gha-core workflow::file workflow::error`. Expected: FAIL to compile.
- [ ] **Step 3: Implement.**
  - **Deserialization:**
    - Use private `#[derive(Deserialize)]` raw structs.
    - Deserialize `jobs` as `IndexMap<String, Spanned<RawJob>>`. The job's line is `referenced.line()`.
    - Deserialize `needs`, `environment`, `strategy`, `with` and `on` as `Spanned<RawValue>`.
    - `RawValue` is a private enum with a hand-written `Deserialize` using `deserialize_any`. Its children are `Spanned<RawValue>`.
    - Convert them in code. A wrong shape becomes `InvalidYaml` with that value's line.
  - **`value::resolve(raw: &Spanned<RawValue>, src: &str) -> Value`:**
    - Strings keep the decoded value.
    - Numbers, bools and nulls take `src[byte_offset .. byte_offset + byte_len]` from the `defined` span.
  - **Errors:**
    - Map a `serde_saphyr::Error` to `InvalidYaml`. `line` comes from `e.location().map(|l| l.line())`.
    - `message` is the first line of `e.to_string()`, with any leading `error: ` and `line N column M: ` removed.
  - **`Display`.** The sentences below have no final period. Then append ` (line {n})` when `line` is `Some`, then `.`. `{path}` is `file.path`.
    - `InvalidYaml`: `{path} isn't valid: {message}`
    - `TooLarge`: `{path} is {bytes} bytes, more than the {limit}-byte limit`
    - `NoJobs`: `{path} has no jobs`
    - `UnknownNeeds`: ``Job `{job}` in {path} needs `{needs}`, which isn't a job in that file``
    - `Cycle`, one job: ``Job `{a}` in {path} needs itself``
    - `Cycle`, several: ``Jobs `{a}`, `{b}` in {path} need each other in a loop``
    - `MatrixTooLarge`: ``Job `{job}`'s matrix in {path} makes {n} jobs; GitHub allows at most 256``
    - `NestingTooDeep`: `Reusable workflows called from {path} are nested more than {limit} deep`
    - `Fetch(NotFound)`: `{path} wasn't found at {first 7 chars of sha}`
    - `Fetch(NoAccess)`: `No access to {path} in {owner}/{repo}`
    - `Fetch(Other(m))`: `Couldn't read {path}: {m}`
- [ ] **Step 4: Run the tests and confirm they pass.** Command: `cargo test -p gha-core workflow::`. Expected: PASS.
- [ ] **Step 5: Commit.** Message: `Parse workflow files into typed structs with serde-saphyr (#18)`.

### Task 4: Matrix expansion

**Files:**
- Create: `crates/core/src/workflow/matrix.rs`

**Interfaces:**
- Consumes: `MatrixDef`, `DimensionDef`, `EntriesDef`, `Value` (Task 3).
- Produces:

```rust
pub const MAX_COMBINATIONS: usize = 256;
pub const MAX_PRODUCT: usize = 65_536;
pub type Combination = Vec<(String, Value)>;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Matrix { None, Static(Vec<Combination>), RuntimeOnly(RuntimeMatrix) }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RuntimeMatrix {
  Whole { expression: String },
  Partial { dimensions: Vec<(String, DimensionDef)>, include: EntriesDef, exclude: EntriesDef },
}
/// Err(n) = n combinations, over a limit (n > MAX_PRODUCT before exclude, or > MAX_COMBINATIONS after include).
pub fn expand(def: Option<&MatrixDef>) -> Result<Matrix, usize>;
```

- **The rules** (from GitHub's docs, as in the spec):
  - Any `Expression` (whole, a dimension, `include` or `exclude`) gives `RuntimeOnly`, keeping everything as parsed. Nothing is computed.
  - Otherwise, take the cartesian product in dimension order, with the first dimension outermost. Check the product size with `checked_mul` against `MAX_PRODUCT` before building anything.
  - **Exclude:** drop every combination where every key/value in the exclude entry matches. The match can be partial.
  - **Include,** entry by entry, in order:
    - Add the entry to every *original* combination (left after `exclude`) where none of its keys that are *original dimensions* has a different value. Added keys may overwrite keys added earlier. *(Corrected after review: combinations made by an earlier entry are never extended.)*
    - If it was added to none, append it as a new combination, in the entry's key order.
    - Keys within a combination: original dimensions in order, then added keys in the order they were first added.
  - Then check against `MAX_COMBINATIONS`.

- [ ] **Step 1: Write the failing tests** (build `MatrixDef`s with `parse_file` on inline YAML, via a helper `matrix(yaml) -> MatrixDef`):
  - `lighthouse_matrix`: the exact `lighthouse` matrix from `.github/workflows/mock-_env-tests.yml` gives these brand/profile pairs, in this order: `(aurora, "mobile, slow 4G")`, `(aurora, desktop)`, `(basalt, "mobile, slow 4G")`, `(basalt, desktop)`, `(cobalt, "mobile, slow 4G")`, `(aurora, tablet)`. This is the same order as `LIGHTHOUSE` in `crates/core-testing/src/mock_merge.rs`, which comes from the real run.
  - `include_extends_matching`: `{os: [a, b], include: [{os: a, extra: x}]}` gives `[(os a, extra x), (os b)]`.
  - `include_can_overwrite_added_values`: `{os: [a], include: [{color: red}, {color: blue}]}` gives `[(os a, color blue)]`.
  - `include_only`: `{include: [{k: 1}, {k: 2}]}` gives two combinations.
  - `exclude_partial_match`: `{a: [1, 2], b: [x, y], exclude: [{a: 1}]}` gives `[(2, x), (2, y)]`.
  - `shard_matrix`: `shard: [1..8]` gives 8 combinations, with text `"1"` … `"8"`.
  - `runtime_partial_keeps_written_parts`: `{brand: ${{ fromJSON(x) }}, node: [18, 20]}` gives `RuntimeOnly(Partial)`, with dimensions `[("brand", Expression), ("node", Values[18, 20])]`.
  - `runtime_whole`: `${{ fromJSON(x) }}` gives `Whole`.
  - `too_many_after_include`: 16 × 17 (272) gives `Err(272)`.
  - `huge_product_rejected_early`: 5 dimensions × 20 values gives `Err(3_200_000)` without allocating (Review Focus 2).
  - `none`: `expand(None)` gives `Matrix::None`.
- [ ] **Step 2: Run them and confirm they fail.** Command: `cargo test -p gha-core workflow::matrix`. Expected: FAIL to compile.
- [ ] **Step 3: Implement `expand`** to the rules above.
- [ ] **Step 4: Run the tests and confirm they pass.** Expected: PASS.
- [ ] **Step 5: Commit.** Message: `Expand static matrices with GitHub's include and exclude rules (#18)`.

### Task 5: Filling in inputs

**Files:**
- Create: `crates/core/src/workflow/inputs.rs`

**Interfaces:**
- Consumes: `Value`, `ScalarKind` (Task 3).
- Produces:

```rust
pub type Bindings = std::collections::HashMap<String, String>;
/// Binds a called file's inputs (rules 1–4 in the spec's "Filling in inputs").
pub fn bind(with: &IndexMap<String, Value>, caller: &Bindings, defaults: &IndexMap<String, Option<Value>>) -> Bindings;
/// Replaces each `${{ inputs.<id> }}` (any whitespace inside the braces) whose id is bound. Leaves everything else as written.
pub fn substitute(text: &str, bindings: &Bindings) -> String;
```

- **Literal values:** a scalar that isn't an expression. Its text is:
  - for `Bool`: `true` / `false`, lowercase, whatever the source spelling;
  - for `Number`: the source text;
  - for `String`: the value.
- **Passed straight through:** a string whose whole trimmed value is `${{ inputs.<id> }}`, where `<id>` is bound in `caller`.
- **An input id** is made of `[A-Za-z0-9_-]`.

- [ ] **Step 1: Write the failing tests:**
  - `bind_literal_passthrough_default_unbound`:
    - `with: {environment: develop, flag: true, n: 3.10, passed: "${{ inputs.environment }}", runtime: "${{ needs.plan.outputs.brands }}"}`
    - caller `{environment: "staging"}`
    - defaults `{scale: Some("fixture"), brand: None}`
    - Result: `environment="develop"`, `flag="true"`, `n="3.10"`, `passed="staging"`, `scale="fixture"`, and no `runtime` or `brand`.
  - `with_overrides_default`: a `with` value beats the default.
  - `substitute_cases`:
    - `"mock-${{ inputs.environment }}"` → `"mock-prod"`
    - `"Monitor ${{inputs.environment}}"` → `"Monitor prod"`
    - `"e2e (${{ inputs.brand }}, ${{ matrix.shard }}/8)"` with `brand` unbound is unchanged
    - `"${{ inputs.a }}-${{ inputs.b }}"` → both replaced
    - `"${{ inputs.environment == 'prod' }}"` is unchanged (not plain)
- [ ] **Step 2: Run them and confirm they fail.** Command: `cargo test -p gha-core workflow::inputs`. Expected: FAIL to compile.
- [ ] **Step 3: Implement.** A hand-written scan for `${{` … `}}`. No regex dependency.
- [ ] **Step 4: Run the tests and confirm they pass.** Expected: PASS.
- [ ] **Step 5: Commit.** Message: `Fill in plain inputs in called workflow names and environments (#18)`.

### Task 6: Graph types and building one file

**Files:**
- Modify: `crates/core/src/workflow/graph.rs`
- Create: `crates/core/src/workflow/build.rs`

**Interfaces:**
- Consumes: `parse_file`, `WorkflowFile`, `JobDef` (Task 3), `expand`, `Matrix` (Task 4), `Bindings`, `substitute` (Task 5).
- Produces:

```rust
// graph.rs
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodePath(String);   // YAML job ids joined with '/'
impl NodePath { pub fn root(job_id: &str) -> Self; pub fn child(&self, job_id: &str) -> Self; pub fn as_str(&self) -> &str; }
pub struct WorkflowGraph { pub file: FileRef, pub name: Option<String>, pub nodes: Vec<Node>, pub edges: Vec<Edge> }
impl WorkflowGraph {
  /// Finds a node by full path, looking inside call groups.
  pub fn find(&self, path: &str) -> Option<&Node>;
}
pub struct Node {
  pub id: NodePath, pub job_id: String, pub line: Option<u64>,
  pub name: Option<String>, pub condition: Option<String>, pub environment: Option<String>,
  pub matrix: Matrix, pub kind: NodeKind,
}
pub enum NodeKind { Job, Call(Box<WorkflowGraph>), Unresolved { uses: String, reason: UnresolvedReason } }
pub enum UnresolvedReason { NotReferenced, Ambiguous, Fetch(SourceError), Invalid(Box<WorkflowError>) }
/// `from` is the job needed, `to` the job that needs it. Both are nodes of the same graph.
pub struct Edge { pub from: NodePath, pub to: NodePath }
pub enum Outcome { Graph(WorkflowGraph), NoWorkflowFile }

// build.rs: internal entry point used by Task 7
pub(crate) fn build_file(
  file: &FileRef, wf: &WorkflowFile, prefix: Option<&NodePath>, bindings: &Bindings,
  resolve_call: &mut dyn FnMut(&FileRef, &NodePath, &JobDef, &Bindings) -> NodeKind,
) -> Result<WorkflowGraph, WorkflowError>;
```

- **Order of checks in `build_file`:**
  1. Unknown `needs` (the first one in file order). Error line: the job's line.
  2. Cycles (all jobs in the first cycle found, in file order). Error line: the first cycle job's line.
  3. Matrices (`MatrixTooLarge` for the first job over a limit).
  4. Build the nodes:
     - `name` and `environment` pass through `substitute(…, bindings)`;
     - `condition` is as written;
     - a job without `uses` is `NodeKind::Job`;
     - a job with `uses` gets its kind from `resolve_call`.
- **Edges:** in file order of the dependent job, then `needs` order.

- [ ] **Step 1: Write the failing tests** in `build.rs`. They use inline YAML, `parse_file`, and a `resolve_call` that panics if called:
  - `chain_and_fan_in`: `a`; `b needs a`; `c needs [a, b]`. Nodes are `a, b, c`. Edges are `a→b, a→c, b→c`.
  - `duplicate_and_empty_needs`: `needs: [a, a]` gives one edge, and `needs: []` gives none (Review Focus 3).
  - `ids_not_names`: two jobs both named `smoke (${{ matrix.brand }})` get ids `smoke-preprod` and `smoke-prod`, and both names are kept as written.
  - `prefix_paths`: with prefix `test-develop/e2e`, job `shard` has id `test-develop/e2e/shard`.
  - `unknown_needs_error`: gives `UnknownNeeds { job: "b", needs: "nope" }` with `b`'s line.
  - `cycle_errors`: `a needs b`, `b needs a` gives `Cycle { jobs: ["a", "b"] }`. A self-`needs` gives `Cycle { jobs: ["a"] }`.
  - `matrix_too_large_error`: gives `MatrixTooLarge { job, combinations: 272 }`.
  - `condition_and_environment`: `if: ${{ failure() && needs.monitor.result == 'failure' }}` is kept as text. `environment: mock-${{ inputs.environment }}` with bindings `{environment: prod}` gives `"mock-prod"`.
  - `graph_serialises`: `serde_json::to_string` of a small graph round-trips with `serde_json::from_str` to an equal value.
- [ ] **Step 2: Run them and confirm they fail.** Command: `cargo test -p gha-core workflow::build`. Expected: FAIL to compile.
- [ ] **Step 3: Implement** the graph types and `build_file`. Use a DFS for cycles. Report the first cycle found, starting from jobs in file order.
- [ ] **Step 4: Run the tests and confirm they pass.** Expected: PASS.
- [ ] **Step 5: Commit.** Message: `Build a job graph from one workflow file (#18)`.

### Task 7: Calls — resolving `uses:`, groups and depth

**Files:**
- Modify: `crates/core/src/workflow/build.rs`
- Modify: `crates/core-testing/src/actions.rs`. Add `RunBuilder::path(mut self, path: &str) -> Self`, which sets `run.path`, with a one-line doc.

**Interfaces:**
- Consumes: `build_file` (Task 6), `bind` (Task 5), `WorkflowRun`, `ReferencedWorkflow::location()` (Task 1).
- Produces:

```rust
#[derive(Debug, Clone)]
pub enum Loaded { Parsed(std::sync::Arc<WorkflowFile>), ParseError(WorkflowError), FetchError(SourceError) }
pub const MAX_DEPTH: usize = 10;
/// The run's own file must be in `files`. Called files that are missing are treated as NotFound.
pub fn build_graph(run: &WorkflowRun, files: &HashMap<FileRef, Loaded>) -> Result<WorkflowGraph, WorkflowError>;
/// The file a `uses:` points at, from the run's referenced_workflows.
pub(crate) fn resolve_uses(uses: &str, from: &FileRef, refs: &[ReferencedWorkflow]) -> Result<FileRef, UnresolvedReason>;
```

- **The root file:** `FileRef { RepoName::parse(&run.repository.full_name), run.path, run.head_sha }`.
  - If the repo name doesn't parse, the result is `Fetch(Other("invalid repository name"))`.
  - If the root is a `ParseError`, return that error. If it's a `FetchError`, or missing, return `Fetch(..)`.
- **`resolve_uses`:**
  - **Local** (`./…`): strip `./`. Candidates are the refs whose `location()` has the same owner and repo as `from` and `file ==` the stripped path.
  - **Remote:** candidates are the refs whose `path == uses`.
  - Remove candidates with duplicate `sha`. One left: `FileRef { location owner/repo, file, ref.sha }`. None: `NotReferenced`. More than one: `Ambiguous`.
- **A call** (the `resolve_call` passed to `build_file`), at depth `d`:
  - If `d + 1 > MAX_DEPTH`, it's `Unresolved(Invalid(NestingTooDeep { limit: 10 }))`, with that error's `file` set to the calling file.
  - Otherwise `resolve_uses`:
    - `Parsed`: `bind(job.with, caller_bindings, callee.input_defaults)`, then recurse with prefix = the caller's node id. If the nested build fails, it's `Unresolved(Invalid(err))`.
    - `ParseError`: `Unresolved(Invalid)`.
    - `FetchError` or missing: `Unresolved(Fetch)`.
- **The calling job's matrix** goes on the group node, the same as any job's.

- [ ] **Step 1: Write the failing tests** in `build.rs`. Inline YAML goes into a `HashMap<FileRef, Loaded>`, and the run comes from `gha_core_testing::run()` with `.referencing(…)`:
  - `resolve_uses_local_and_remote`:
    - local `./.github/workflows/b.yml` from the run's repo resolves to the run's SHA;
    - remote `o/shared/.github/workflows/r.yml@main` resolves at the entry's `sha` (`"3a5fb8c"`), not `main`;
    - an unlisted `uses` gives `NotReferenced`;
    - two entries for the same local file with different SHAs give `Ambiguous`.
  - `call_becomes_group_with_inputs`:
    - Root: job `deploy` `uses: ./.github/workflows/d.yml`, `with: {environment: prod}`.
    - `d.yml`: job `apply` with `environment: mock-${{ inputs.environment }}`.
    - Result: `find("deploy/apply").environment == Some("mock-prod")`, and `deploy` is `NodeKind::Call`.
  - `same_file_twice_independent` (Review Focus 5): two callers of `d.yml` with `environment: develop` and `environment: prod` give `deploy-develop/apply` → `mock-develop` and `deploy-prod/apply` → `mock-prod`.
  - `passthrough_two_levels`: `root → a.yml (with environment: prod) → b.yml (with environment: ${{ inputs.environment }})` gives `b`'s job name `Monitor ${{ inputs.environment }}` → `Monitor prod`.
  - `unresolved_reasons`:
    - a called file stored as `FetchError(NotFound)` → `Fetch(NotFound)`;
    - stored as `ParseError` → `Invalid`;
    - not in `referenced_workflows` → `NotReferenced`;
    - a called file with an unknown `needs` → `Invalid(UnknownNeeds)`;
    - in every case the root graph still builds.
  - `self_call_stops_at_depth` (Review Focus 4): `a.yml` job `again` `uses: ./.github/workflows/a.yml`, referenced at the run SHA, run path `.github/workflows/a.yml`. It builds `MAX_DEPTH` nested groups, and the innermost call is `Unresolved(Invalid(NestingTooDeep { limit: 10 }))`.
  - `root_errors`:
    - a root `ParseError` is returned as is;
    - a missing root gives `Fetch(NotFound)`;
    - an unparseable `repository.full_name` gives `Fetch(Other(..))`.
- [ ] **Step 2: Run them and confirm they fail.** Command: `cargo test -p gha-core workflow::build`. Expected: FAIL to compile.
- [ ] **Step 3: Implement** `build_graph`, `resolve_uses` and the call closure. Add `RunBuilder::path`.
- [ ] **Step 4: Run the tests and confirm they pass.** Expected: PASS.
- [ ] **Step 5: Commit.** Message: `Resolve reusable workflow calls into groups (#18)`.

### Task 8: Loader and per-file cache

**Files:**
- Create: `crates/core/src/workflow/load.rs`

**Interfaces:**
- Consumes: `Source`, `MemorySource` (Task 2), `parse_file` (Task 3), `Loaded`, `build_graph` (Task 7).
- Produces:

```rust
#[derive(Debug, Default)]
pub struct WorkflowCache { /* Mutex<HashMap<FileRef, Loaded>>, Parsed and ParseError only */ }
impl WorkflowCache { pub fn new() -> Self; pub fn len(&self) -> usize; pub fn is_empty(&self) -> bool; }
pub async fn load_graph<S: Source + Sync>(source: &S, cache: &WorkflowCache, run: &WorkflowRun)
  -> Result<Outcome, WorkflowError>;
```

- **What `load_graph` does:**
  1. If `run.path` starts with `dynamic/`, return `Ok(Outcome::NoWorkflowFile)` without calling `source`.
  2. The files needed are the root plus every `referenced_workflows` entry whose `location()` is `Some`, as `FileRef { owner/repo, file, sha }`, without repeats.
  3. Fetch the files not in the cache concurrently, with `futures_util::future::join_all`.
     - `Ok(text)`: `parse_file`, then cache the result as `Parsed` or `ParseError`.
     - `Err(e)`: `FetchError(e)`, **not** cached.
  4. `build_graph`, wrapped in `Outcome::Graph`.
- Never hold the cache lock across an `.await`.

- [ ] **Step 1: Write the failing tests** in `load.rs`. Use `pollster::block_on`, `MemorySource` and `gha_core_testing::run()`:
  - `dynamic_path_fetches_nothing`: `run().path("dynamic/dependabot/dependabot-updates")` gives `NoWorkflowFile`, and `requests()` is empty.
  - `remote_fetched_at_entry_sha`: a root calling `o/shared/.github/workflows/r.yml@main`, referenced with sha `"3a5fb8c"`. `requests()` contains `(o/shared, ".github/workflows/r.yml", "3a5fb8c")` and no request with `"main"`.
  - `cache_hits_skip_fetch`: loading the same run twice. The second load adds no requests, and `cache.len()` equals the number of distinct files.
  - `fetch_errors_not_cached`:
    - The first load has a called file as `NoAccess`, and it comes out as an unresolved node.
    - Insert the real text, then load again.
    - The call now resolves, and the file was requested twice in total.
  - `top_level_fetch_failure`: a missing root gives `Err` with kind `Fetch(NotFound)`.
- [ ] **Step 2: Run them and confirm they fail.** Command: `cargo test -p gha-core workflow::load`. Expected: FAIL to compile.
- [ ] **Step 3: Implement** `load.rs` and re-export the public API from `mod.rs`: `Source`, `MemorySource`, `RepoName`, `SourceError`, the graph types, `Matrix`, `RuntimeMatrix`, `Value`, `ScalarKind`, `WorkflowError`, `ErrorKind`, `WorkflowCache`, `load_graph`, `build_graph`, `Loaded`, `parse_file`.
- [ ] **Step 4: Run the tests and confirm they pass.** Expected: PASS.
- [ ] **Step 5: Commit.** Message: `Load workflow files concurrently with a per-file cache (#18)`.

### Task 9: End-to-end tests on the mock pipeline, platform checks and docs

**Files:**
- Create: `crates/core/tests/workflow_graph.rs`
- Modify: `docs/mock-pipeline.md` (one line under the fixtures description, saying the workflow graph tests read the captured files and the repo's own mock files)
- Modify: the spec's `Status:` line → `approved · built (PR #…)`. Fill in the PR number later.

**Interfaces:**
- Consumes: the public `gha_core::workflow` API (Task 8), and `gha_core_testing::{run, …}`.

- [ ] **Step 1: Write the integration tests:**
  - `captured_happy_path_builds`:
    - **Setup:**
      - Load `merge-happy-path/run.json` as `WorkflowRun`, as `github_contract.rs` does.
      - Build a `MemorySource` with `load_repo_dir` for `bojectify/gha-visualisation` and for `bojectify/gha-mock-shared-workflows`.
      - Each is loaded from `fixtures/merge-happy-path/workflows/<owner>/<repo>`. Use SHA `601cb91858f0ca62551b695e9744f5cdc635fc51` for the first and `3a5fb8c3f3c5f15c0cfdbf9c13ed4192a8888fc3` for the second.
      - Call `load_graph`.
    - **Assert:**
      - Top-level node ids, in order: `plan, check-skip-labels, dictionary, lint, typecheck, unit, component-tests, deploy-develop, test-develop, deploy-staging, test-staging, monitor-staging, deploy-preprod, smoke-preprod, monitor-preprod, deploy-prod, smoke-prod, monitor-prod, report`.
      - No `Unresolved` node anywhere, checked recursively.
      - `find("deploy-<env>/deploy/apply").environment == Some("mock-<env>")` for all four environments.
      - `find("test-develop/lighthouse").matrix` is `Static`, with 6 combinations.
      - `dictionary`, `smoke-prod` and `test-develop/e2e` are `RuntimeOnly`.
      - `find("test-develop/e2e/shard").matrix` is `Static` with 8 combinations, and its name is `e2e (${{ inputs.brand }}, ${{ matrix.shard }}/8)`.
      - `find("monitor-staging/monitor").name == Some("Monitor staging")`.
      - `find("monitor-staging/auto-rollback").condition` is `Some(..)`.
      - The `report` group's `file.sha` is `3a5fb8c3f3c5f15c0cfdbf9c13ed4192a8888fc3`, and `smoke-preprod` / `smoke-prod` are distinct nodes with equal names.
      - `report` has 18 incoming edges.
  - `repo_mock_files_parse_each`: for every `.github/workflows/mock-*.yml` in the workspace, `parse_file` succeeds and `build_graph` on a one-file map succeeds. Calls may be unresolved here.
  - `repo_mock_merge_and_rollback_build_fully`:
    - Use `MemorySource::load_repo_dir(repo, &run.head_sha, workspace_root)`, plus the captured `report.yml` at `3a5fb8c…`.
    - The run is `run()`, with `.referencing("bojectify/gha-visualisation/.github/workflows/<f>@<head_sha>", head_sha)` for each `mock-_*.yml`, and the captured `report.yml@main` entry.
    - For `mock-merge.yml` and for `run().path(".github/workflows/mock-rollback.yml")`: the graph builds with no `Unresolved` node anywhere.
- [ ] **Step 2: Run them.** Command: `cargo test -p gha-core --test workflow_graph`. Expected: PASS. A failure here means a bug in Tasks 3–8: fix it there, test-first.
- [ ] **Step 3: Run the platform and dependency checks.**
  - **Mobile targets:** `rustup target list --installed`. If `aarch64-apple-ios` and `aarch64-linux-android` are missing, ask the user before running `rustup target add aarch64-apple-ios aarch64-linux-android`. Then run `cargo check -p gha-core --target aarch64-apple-ios` and `cargo check -p gha-core --target aarch64-linux-android`. Expected: both finish without errors.
  - **Dependencies:** `cargo deny check` and `scripts/check-core-deps.sh`. Expected: PASS, and `ok: gha-core has no UI dependencies`.
- [ ] **Step 4: Run the full CI set:** `cargo fmt --all --check && cargo clippy --workspace --all-targets --locked -- -D warnings && cargo test --workspace --locked`. Expected: PASS.
- [ ] **Step 5: Update the docs and commit.** Message: `Test the workflow graph end to end on the mock pipeline (#18)`. The PR body (when the user asks for one) says `Closes #18`, records the `serde-saphyr` choice with the two probed behaviours from Global Constraints, and notes that #73's `location()` item is done.
