# Mock pipeline for fixtures and demos (#65): design

Status: built (PR #70) · 2026-11-28 · **The fixtures part is superseded** by [the typed fixture builders design](2026-11-28-fixture-builders-design.md): two real captures plus builders, instead of eight committed captures · Issue [#65](https://github.com/bojectify/gha-visualisation/issues/65), epic [#13](https://github.com/bojectify/gha-visualisation/issues/13)

## Why

#18 (YAML → job graph) and #19 (API jobs → graph nodes) need real workflow files and real job lists that we own, covering every awkward case. The canvas work (#37) needs a pipeline that looks like a large organisation's to draw against, and demos need runs we can start on demand. Copying other people's pipelines brings licence and provenance problems and won't cover all our cases.

This replaces the plan in #65's current body (two new repos, thin callers, PR-driving). The scope is now: **one realistic `merge` pipeline in this repo, started by hand, plus a fixture-capture script.**

## Goals

- One manually started merge pipeline, modelled on a typical large monorepo deployment pipeline: brand lanes, sharded tests, four environments, two approval gates, monitoring with automatic rollback, reporting.
- It covers every shape #18 and #19 need (see [Shapes covered](#shapes-covered)), including more than 100 jobs in one run.
- Jobs only `sleep`, so runs are free, fast at "fixture" scale and realistic at "demo" scale.
- Run-time inputs produce failures, skips, re-runs, cancellations and varied durations on demand.
- A script captures a run (and optionally its in-progress states) into `crates/core/tests/fixtures/`.
- A first set of fixtures, committed.

## Non-goals

- Thin callers in separate app repos, a PR pipeline, or real `pull_request` / `push` runs. Linking PR → merge → manual runs is designed in #41; here we only make sure the runs carry the data for it (see [Linking runs](#linking-runs-for-41)).
- Self-hosted runners.
- Generating YAML from a spec.
- Anything in `crates/core`. The fixtures are input to #18/#19; no parser or client code is written here.

## Anti-goals (failure even if it "works")

- **Any reference to a real organisation**, client, product or brand in names, comments, docs or fixtures. Brands, apps and environments are invented and neutral.
- YAML that looks machine-generated or is simplified so much that it no longer has the quirks real YAML has. The files *are* the fixtures.
- Interfering with this repo's real CI: no change to `ci.yml`, to required checks, or to triggers that run on PRs.
- Granting the mock workflows any token permission, or using any action.

## Constraints

- **Public repo, locked-down Actions.** Policy is "selected actions", with 4 allowed actions and SHA pinning required. The mock uses **no actions at all** (no `uses:` steps, not even checkout), and every workflow sets `permissions: {}`.
- **Workflow files must be flat in `.github/workflows/`.** GitHub doesn't read subfolders. All mock files use the `mock-` prefix; reusable ones use `mock-_` (sorted together, clearly not entry points).
- **Concurrency: 20 jobs at once across the bojectify org (Free plan).** A big run queues, and it shares those 20 slots with this repo's PR checks. Fixture-scale runs are kept short; demo-scale runs shouldn't be started while a PR needs checks.
- **`workflow_run` only fires from files on the default branch**, and chains are limited to 3 workflows. The `workflow_run` case can only be tested after merging to `main`.
- **`workflow_dispatch`** only shows "Run workflow" once the file is on the default branch. Before merge, runs are started with `gh workflow run --ref <branch>`, which works only if a file with the same name already exists on `main`. So the first PR should land the workflow files and then be iterated on from `main`, or we accept that the first runs happen after merge (builder's call, see [Left to the builder](#left-to-the-builder)).
- **Reusable workflow limits:** 10 levels of nesting, 50 unique called workflows per file. We use 4 levels.
- **Matrix limit:** 256 jobs per matrix. The largest here is 24.
- **Free approval gates:** environments with required reviewers cost nothing on public repos.
- **The repo owner is the only reviewer.** Gates are approved by them, so "prevent self-review" must be off.

## Approaches considered

**Where the mock lives**
- *Two new public repos (pipelines + shared workflows)*: the original #65 plan. Realistic, but more to set up and maintain.
- *This repo, plus one tiny shared-workflows repo* **(chosen)**: everything is in the monorepo next to the code that uses it, and the app can show its own repo in demos. The tiny second repo exists only so one call is genuinely cross-repo in the same org, which is how shared workflows usually live. Costs: mock runs show up in this repo's Actions tab, and they share the 20 job slots with CI.
- *This repo only, cross-repo case hand-written*: rejected. A hand-written `referenced_workflows` entry might not match what GitHub really sends.

**How the workflow files are written**
- *Hand-written YAML* **(chosen)**: matrices already do the multiplying, and fixtures should read like YAML a person wrote.
- *Generated from a spec*: easy to scale, but another tool, machine-looking output, and drift once someone edits the output by hand. It would only pay off with many variants.
- *One generic `sleep` reusable workflow for every job*: rejected. Every job would be named `caller / sleep`, hiding the naming cases #19 must handle.

**Fixture-capture script**
- *Python, stdlib only, calling `gh api`* **(chosen)**: `gh` handles auth and pagination. There's a precedent in `scripts/audit-gpui-pre.py`.
- *Bash + `gh` + `jq`*: awkward for attempts × pages × following `referenced_workflows`.
- *Rust `xtask` on `crates/core`*: rejected. The fixtures would depend on the client they're meant to test, and #15 isn't built.

## Design

### Files

In this repo (`bojectify/gha-visualisation`):

| File | Trigger | Role |
|---|---|---|
| `.github/workflows/mock-merge.yml` | `workflow_dispatch` | The pipeline. Entry point |
| `.github/workflows/mock-_component-tests.yml` | `workflow_call` | Storybook component tests, sharded, all brands |
| `.github/workflows/mock-_deploy.yml` | `workflow_call` | Deploy to one environment: calls `mock-_deploy-brand.yml` per brand |
| `.github/workflows/mock-_deploy-brand.yml` | `workflow_call` | Deploy one brand: `apply` → `verify`, with `environment:` |
| `.github/workflows/mock-_env-tests.yml` | `workflow_call` | Tests against one deployed environment: e2e, Lighthouse, load |
| `.github/workflows/mock-_e2e.yml` | `workflow_call` | E2E for one brand, sharded |
| `.github/workflows/mock-_monitor.yml` | `workflow_call` | Watch an environment after deploy; automatic rollback on failure |
| `.github/workflows/mock-after-merge.yml` | `workflow_run` on Mock merge | The `workflow_run` case: a small follow-on workflow (e.g. post-release notes) |
| `.github/workflows/mock-rollback.yml` | `workflow_dispatch` | Manual rollback of one environment to a given SHA |
| `scripts/capture-fixture.py` | — | Fixture capture |
| `docs/mock-pipeline.md` | — | How to run the mock, the inputs, how to capture fixtures |

In a new public repo, **`bojectify/gha-mock-shared-workflows`** (name is my call):

| File | Role |
|---|---|
| `.github/workflows/report.yml` | `workflow_call` only. Pipeline reporting: two jobs (`collect` → `publish`) |
| `README.md` | Says it's a mock shared-workflows repo for GHA Visualisation, holding only sleep-only reusable workflows |

The shared repo has no workflows that trigger on their own. Its Actions policy is as strict as GitHub allows while still letting this repo call `report.yml`.

### Brands, environments, scale

- **Brands (my call):** `aurora`, `basalt`, `cobalt`. These are invented.
- **Environments:** `mock-develop`, `mock-staging` (no gate), and `mock-preprod`, `mock-prod` (each with required reviewers: the repo owner).
- **Durations** are written per job in *units* that keep realistic ratios (e.g. e2e shard 6, deploy 3, Lighthouse 2, plan 1). The `scale` input turns units into seconds.

### Inputs to `mock-merge.yml`

| Input | Type | Default | Effect |
|---|---|---|---|
| `scale` | choice `fixture` / `demo` | `fixture` | Seconds per unit: `fixture` ≈ 1, `demo` ≈ 20 (exact values are the builder's call) |
| `randomise` | boolean | false | Each duration varies by about ±50% |
| `fail` | string | empty | Comma-separated job keys to fail (e.g. `e2e/develop/basalt/3`, `monitor/staging`). Each job knows its own key. **Applies on attempt 1 only** (`github.run_attempt == 1`): a re-run reuses the original inputs, so without this a re-run would fail in the same place |
| `brands` | string | `aurora,basalt,cobalt` | Feeds the dynamic matrix from `plan` |
| `skip` | string | empty | Simulated skip labels, e.g. `lighthouse,load`. Drives `if:` on jobs and on reusable callers |

`run-name: Merge ${{ github.sha }}` (the exact format is the builder's call, but the SHA must be in it). There is no `sha` input: `workflow_dispatch` can only target a branch or tag, and deployment records are always made against `github.sha`, so a free-text SHA would disagree with `head_sha` and the deployments.

The run-time inputs (`scale`, `randomise`, `fail`) are passed down through every reusable layer as `workflow_call` inputs.

### The pipeline

```
plan ─┬─ check-skip-labels (no name:)
      ├─ dictionary × brand ("Fetch dictionary keys")
      ├─ lint, typecheck, unit (no name:)
      └─ component-tests ──► [storybook (n/8)] × 8
                │
                ▼
      deploy-develop ──► deploy (brand) × brands ──► apply → verify      env: mock-develop
                │
                ▼
      test-develop ──► e2e (brand) ──► e2e (brand, n/8) × 8
                   ├─► lighthouse (brand, profile)   static matrix, include/exclude, comma value
                   └─► load-test
                │
                ▼
      deploy-staging ─► test-staging ─► monitor-staging ─► auto-rollback (skipped unless monitor fails)
                │
                ▼
  ⏸ deploy-preprod (gate) ─► smoke × brand ─► monitor-preprod ─► auto-rollback
                │
                ▼
  ⏸ deploy-prod (gate) ─► smoke × brand ─► monitor-prod ─► auto-rollback
                │
                ▼
      report  (cross-repo: bojectify/gha-mock-shared-workflows/…/report.yml, if: always())
```

- **`plan`** outputs `brands` as a JSON list (from the `brands` input) and the skip flags. Two dynamic-matrix shapes come from it:
  - **Same file:** `dictionary` in `mock-merge.yml` uses `matrix.brand: ${{ fromJSON(needs.plan.outputs.brands) }}`. Its jobs don't exist in the API until `plan` finishes.
  - **Passed down:** the `deploy-*` callers pass `brands: ${{ needs.plan.outputs.brands }}` as an input, and the brand matrix inside `mock-_deploy.yml` uses `fromJSON(inputs.brands)`. A called workflow can't read its caller's `needs`, and passing JSON through inputs is a common real pattern.
- **`fail-fast: false` on every matrix**, including matrices on reusable callers. The default (`true`) cancels sibling jobs, and which ones get cancelled depends on timing, so fixtures wouldn't be reproducible. Cancelled jobs are captured deliberately in `merge-gate-cancelled`.
- **The comma value:** the Lighthouse matrix has `profile: ["mobile, slow 4G", "desktop"]` with `name: lighthouse (${{ matrix.brand }}, ${{ matrix.profile }})`. That gives names like `lighthouse (aurora, mobile, slow 4G)`, which a naive split on commas gets wrong. It also has an `exclude` (one brand has no desktop profile) and an `include` (one extra combination).
- **Nesting (3 levels of workflows):** `mock-merge` → `mock-_env-tests` → `mock-_e2e` → matrix jobs; and `mock-merge` → `mock-_deploy` → `mock-_deploy-brand` (a **matrix on a reusable-workflow caller**). API names look like `test-develop / e2e (basalt) / e2e (basalt, 3/8)`.
- **Gates:** only the `apply` job in `mock-_deploy-brand.yml` declares `environment:`. Every job that names a protected environment pauses, and one approval releases all jobs waiting on it at that moment. The brand `apply` jobs reach the gate together, so it's one approval per gate. `verify`, `smoke`, `monitor` and `auto-rollback` don't declare an environment. Otherwise they'd each wait for another approval, and the automatic rollback wouldn't be automatic. Only `apply` creates deployment records.
- **Skips:** `auto-rollback` is skipped unless its monitor fails. `skip=lighthouse` skips a job inside `mock-_env-tests`, and `skip=e2e` skips the `e2e` **reusable caller** itself. A skipped matrix caller appears **once** in the API, not once per brand, and its name may keep the literal `${{ matrix.brand }}`. That's a case worth capturing.
- **`report`** runs with `if: always()`, and so do the jobs inside `report.yml`. Otherwise the inner jobs are likely cancelled when the run is cancelled.
- **Fan-in:** each deploy needs every test job of the stage before it. `report` needs everything.
- **Job count (fixture scale, 3 brands):** about 120. That's more than 100, so the jobs API spans 2 pages. The builder should confirm the count from a real run and add shards if it comes in under 100.

### Other workflows

- **`mock-rollback.yml`:** `workflow_dispatch` with `environment` (choice) and `sha` (the version to roll back *to*). `run-name: Rollback ${{ inputs.environment }} → ${{ inputs.sha }}`. Here a free-text SHA is right: real rollbacks redeploy an older version from the current workflow, so `head_sha` is `main`'s HEAD and the target lives only in `display_title`. A few jobs (`rollback` per brand → `verify`). `rollback` declares the matching environment, so prod rollback is gated too.
- **`mock-after-merge.yml`:** `on: workflow_run: workflows: [Mock merge], types: [completed], branches: [main]`. Two or three jobs. It's the only `workflow_run` case, and it only works from `main`. The `branches` filter stops it firing for Mock merge runs dispatched on feature branches.

### Linking runs (for #41)

Not built here. The convention the mock follows so #41 can join runs later:
- **Merge runs:** the commit is `head_sha` (also shown in `run-name` / `display_title`). The `apply` jobs create deployment records against it.
- **Manual runs that target another version** (rollback): the target SHA is in `run-name`, because the runs API doesn't return `workflow_dispatch` inputs and `head_sha` is just the branch HEAD.

### Fixture-capture script

```
scripts/capture-fixture.py <run-url> --name <fixture-name> [--watch]
```

1. `GET /repos/{o}/{r}/actions/runs/{id}` → `run.json`
2. For each attempt 1…`run_attempt`: `GET …/runs/{id}/attempts/{n}/jobs?per_page=100`, every page → `jobs/attempt-{n}.json`
3. Workflow files at the commit that ran: the entry file from `/contents/{path}?ref={head_sha}`, and every entry in `referenced_workflows` at its recorded `sha`, including the cross-repo one → `workflows/{owner}/{repo}/{path}`
4. `GET …/runs/{id}/approvals` → `approvals.json`
5. `fixture.json`: source URL, capture time, which [shapes](#shapes-covered) it covers (filled in by hand or a `--covers` flag)
6. `--watch`: poll the jobs list every few seconds until the run completes, writing `jobs/snapshots/NNNN.json` **only when something changed**. These are the in-between states for #19 and #17.

7. **Redact identities** before writing anything: every user object (`actor`, `triggering_actor`, approval `user`, and any other object with `login`) becomes the placeholder `mock-user`, with `id` `0`, avatar/profile URLs blanked or pointed at a placeholder, and `node_id` replaced. Repo and org names (`bojectify/...`) stay, because #18 needs them to resolve cross-repo calls. Everything else is kept exactly as GitHub sent it. (Decided by the owner.)

Output goes to `crates/core/tests/fixtures/<name>/`. The script needs only Python's standard library and `gh` (signed in).

### First fixtures to capture

| Fixture | How |
|---|---|
| `merge-happy-path` | Defaults, both gates approved, `--watch` |
| `merge-failed-shard` | `fail=e2e/develop/basalt/3`. Downstream jobs are skipped |
| `merge-rerun` | Re-run the failed jobs from `merge-failed-shard` → attempt 2 passes (`fail` only applies on attempt 1) |
| `merge-auto-rollback` | `fail=monitor/staging` → rollback runs |
| `merge-gate-cancelled` | Cancel while waiting at the preprod gate |
| `merge-two-brands-skips` | `brands=aurora,cobalt`, `skip=e2e,lighthouse` |
| `rollback-prod` | `mock-rollback.yml`, prod approved |
| `after-merge` | The `workflow_run` run that follows a merge run |

### Shapes covered

| Shape (#65) | Where |
|---|---|
| Fan-out / fan-in through `needs:`, several levels | Stage structure |
| Static matrix with `include`, `exclude`, comma value | Lighthouse |
| Dynamic matrix from an earlier job's output | Deploy-brand from `plan` |
| `name:` with matrix expressions; jobs with no `name:` | Lighthouse, e2e, storybook; lint/typecheck/unit, check-skip-labels |
| Local reusable workflows, nested, matrix inside one | Deploy and env-tests chains |
| Cross-repo reusable workflow (same org) | `report` |
| Environment approval gate | preprod, prod, prod rollback |
| Skipped job and skipped reusable caller | auto-rollback; `skip=e2e` |
| `workflow_run` chain | `mock-after-merge.yml` |
| More than 100 jobs | The full merge run |
| Failed, cancelled, re-run attempts | Fixture list |

**Not covered by real runs:** the `404` when the App isn't installed on the shared repo. A public repo can't call a private repo's workflows, and a public one is likely readable anyway, so #18 gets a hand-written fixture for it.

### GitHub settings (owner's go-ahead needed at build time)

Each of these is a change to the repo or org. Following the usual working style, each one is confirmed before it's made:
- Create `bojectify/gha-mock-shared-workflows` (public) with its README and `report.yml`.
- Create the four `mock-*` environments in this repo, with required reviewers on `mock-preprod` and `mock-prod`, "prevent self-review" off, and **no branch restriction**, so runs dispatched with `--ref <branch>` can pass the gates.
- **Possibly** an allowlist entry. This repo's policy is `allowed_actions: selected` with 4 action patterns (checked 2026-11-28). For an org-owned repo, "selected" should allow the org's own reusable workflows, but that hasn't been verified. If the first run is refused, add `bojectify/gha-mock-shared-workflows/.github/workflows/*` to the allowed patterns. Local `./.github/workflows/…` calls are expected to be allowed. The first run confirms both.

### Docs and issues to update

- #65's body: rewrite to this scope (two repos → this repo + one shared repo; thin callers and the PR flow dropped).
- ARCHITECTURE.md: a short "Mock pipeline" note under the desktop/core section, pointing at `docs/mock-pipeline.md`.
- #13's "Rules": the fixture sources are unchanged.

## Decided in conversation

- Mock lives in this repo, as one manually started merge pipeline.
- One real cross-repo call to a reusable workflow in a separate bojectify repo.
- YAML is hand-written. The capture script is Python.
- The SHA goes in `run-name` for runs acting on a commit.
- Fixtures replace user identities (login, id, avatar) with a placeholder.

## My calls (open to change)

- Names: `mock-` prefix, `mock-_` for reusable workflows, `gha-mock-shared-workflows`, brands `aurora`/`basalt`/`cobalt`, `mock-*` environments.
- Exact stage layout and job count above, and `report` as the cross-repo call.
- Inputs as listed, with job keys like `e2e/develop/basalt/3` for `fail`, applying on attempt 1 only. No `sha` input on the merge pipeline.
- `fail-fast: false` on every matrix. Only `apply` declares an environment.
- Both dynamic-matrix shapes (same file and passed down as an input).
- `--watch` snapshots written only on change.
- `mock-rollback.yml` and `mock-after-merge.yml` included as small extras.

## Left to the builder

- Exact durations per job, the seconds-per-unit for each scale, and the randomise method.
- The shared sleep/fail step (anchors within a file, repeated between files).
- How the first runs happen before the files are on `main` (land them in one PR and iterate from `main`, or dispatch with `--ref` once a placeholder exists).
- How to keep fixture size reasonable (e.g. drop `steps` from snapshots if they're large). Measure first.
- Settings for the shared repo's Actions policy that still allow the call.
- Whether `@main` or a SHA is used for the cross-repo call, if the SHA-pinning policy turns out to apply to reusable workflows.
