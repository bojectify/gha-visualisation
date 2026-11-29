# Mock pipeline

A sleep-only stand-in for a large organisation's deployment pipeline. It gives GHA Visualisation test data we own (fixtures for #18 and #19) and pipelines we can run live for demos (#65). Nothing is built, tested or deployed: every job sleeps for a set time, then succeeds, unless you ask it to fail.

Design: [specs/2026-11-28-mock-pipeline-design.md](superpowers/specs/2026-11-28-mock-pipeline-design.md).

## What's in it

| Workflow | File | Started by |
|---|---|---|
| **Mock merge**: the pipeline, about 116 jobs | `.github/workflows/mock-merge.yml` | Hand (`workflow_dispatch`) |
| **Mock rollback**: roll one environment back to a given SHA | `.github/workflows/mock-rollback.yml` | Hand |
| **Mock after merge**: two jobs after each Mock merge run on `main` | `.github/workflows/mock-after-merge.yml` | `workflow_run` |
| Reusable pieces | `.github/workflows/mock-_*.yml` | Called by Mock merge |
| **Report**: pipeline reporting, the one cross-repo call | [`bojectify/gha-mock-shared-workflows`](https://github.com/bojectify/gha-mock-shared-workflows) `report.yml` | Called by Mock merge |

Mock merge, in order:

1. **Checks:** `Plan` (works out the brands), `check-skip-labels`, `Fetch dictionary keys` per brand, `lint`, `typecheck`, `unit`, and `Component tests` (8 Storybook shards).
2. **develop:**
   - `Deploy develop`: `apply` → `verify` per brand;
   - `Test develop`: e2e (8 shards per brand), Lighthouse per brand and profile (a fixed matrix: it always covers all three brands), and a load test.
3. **staging:** the same as develop, then `Monitor staging`. Its `Automatic rollback` is skipped unless monitoring fails.
4. **preprod**, then **prod**, each behind an approval gate: `Deploy`, then `smoke` per brand, then `Monitor`, with its own `Automatic rollback` (skipped unless monitoring fails).
5. **Report**, which always runs.

Brands are `aurora`, `basalt` and `cobalt`. Environments are `mock-develop`, `mock-staging`, `mock-preprod` and `mock-prod`. Only `mock-preprod` and `mock-prod` need a reviewer.

## Running it

From the Actions tab ("Run workflow"), or:

```bash
gh workflow run mock-merge.yml                                    # defaults: fixture scale, all brands
gh workflow run mock-merge.yml -f scale=demo -f randomise=true    # for a demo
gh workflow run mock-merge.yml -f fail=e2e/develop/basalt/3       # make one job fail
gh workflow run mock-rollback.yml -f environment=prod -f sha=<sha>
```

Add `--ref <branch>` to run a branch's version of the workflow files. That only works for files that already exist on `main`.

**Approval gates:** each run stops before `mock-preprod` and again before `mock-prod`. Approve each one from the run page ("Review deployments"). One approval releases every brand.

**Mind the job slots.** The bojectify org can run 20 jobs at once, shared with this repo's own CI. A full Mock merge run queues most of its jobs. Don't start a demo-scale run while a PR is waiting for its checks.

### Inputs (Mock merge)

| Input | Default | Effect |
|---|---|---|
| `scale` | `fixture` | `fixture`: 1 second per unit, a few minutes for a full run plus the time it waits at the gates. `demo`: 20 seconds per unit |
| `randomise` | off | Each duration varies by about ±50% |
| `fail` | empty | Comma-separated job keys (below) to fail. **First attempt only**, so "Re-run failed jobs" succeeds |
| `brands` | `aurora,basalt,cobalt` | The brands for the dynamic matrices: dictionary, deploy, e2e and smoke. Lighthouse is a fixed matrix and always runs all three |
| `skip` | empty | Simulated skip labels: any of `e2e`, `lighthouse`, `load` |

Mock rollback takes `environment`, `sha` (the version to roll back to, shown in the run name), and `scale`, `randomise` and `fail`.

### Job keys and durations

Each job has a key (what `fail` matches) and a duration in units.

| Job | Key | Units |
|---|---|---|
| Plan | `plan` | 1 |
| check-skip-labels | `check-skip-labels` | 1 |
| Fetch dictionary keys | `dictionary/{brand}` | 2 |
| lint / typecheck / unit | `lint` / `typecheck` / `unit` | 3 / 3 / 5 |
| storybook shard | `storybook/{n}` | 6 |
| apply / verify | `apply/{env}/{brand}` / `verify/{env}/{brand}` | 3 / 1 |
| e2e shard | `e2e/{env}/{brand}/{n}` | 6 |
| lighthouse | `lighthouse/{env}/{brand}/{mobile\|desktop\|tablet}` | 2 |
| Load test | `load/{env}` | 8 |
| smoke | `smoke/{env}/{brand}` | 2 |
| Monitor / Automatic rollback | `monitor/{env}` / `auto-rollback/{env}` | 4 / 3 |
| Report (shared repo) | `report/collect` / `report/publish` | 1 / 1 |
| Mock rollback: rollback / verify | `rollback/{env}/{brand}` / `rollback-verify/{env}/{brand}` | 3 / 1 |
| Mock after merge | `after-merge/release-notes` / `after-merge/notify` | 1 / 1 |

`{env}` is `develop`, `staging`, `preprod` or `prod`, and `{n}` is the shard, 1 to 8.

## Awkward cases it produces on purpose

- **Job names that can't be split on commas:** `lighthouse (aurora, mobile, slow 4G)`.
- **Three levels of workflows:** names like `Test develop / e2e (basalt) / e2e (basalt, 3/8)`.
- **A matrix on a reusable-workflow caller:** `Deploy staging / deploy (cobalt) / apply`.
- **Two dynamic matrices:**
  - `dictionary`, built from `needs.plan.outputs` in the same file;
  - the deploy matrix, passed into a called workflow as an input.
- **Jobs with no `name:`:** `lint`, `check-skip-labels`, `apply`.
- **The same name from two different jobs:** `smoke (aurora)` appears once for preprod and once for prod.
- **A skipped matrix caller** shows up once, with its name unexpanded: `Test develop / e2e (${{ matrix.brand }})` (with `skip=e2e`).
- **A matrix with `exclude` and `include`:** Lighthouse has no `cobalt, desktop` job, and has an extra `aurora, tablet` one.

## Test data: typed builders and two real captures

Tests in `gha-core` get GitHub Actions data in two ways.

**Builders (most tests).** The `gha-core-testing` crate builds runs, jobs, approvals and pages using the typed models in `gha_core::github::actions`, starting from defaults and state shapes copied from real runs:

```rust
use gha_core_testing::{job, mock_merge_job_names, pages, rerun_copy, run, skipped_matrix_caller};

let failed = job("Test develop / e2e (basalt) / e2e (basalt, 3/8)").failed().attempt(2).build();
let gated = job("Deploy prod / deploy (aurora) / apply").waiting().build();
let skipped = skipped_matrix_caller("smoke (${{ matrix.brand }})");
let unchanged = rerun_copy(&gated, 2); // how a job not re-run appears in attempt 2
let names = mock_merge_job_names(&["aurora", "basalt", "cobalt"]); // the 116 real names
```

- `gha-core-testing` is a separate crate that only `gha-core`'s tests depend on, so the app and mobile builds can never link it.
- How to add a case is in the crate doc (`crates/core-testing/src/lib.rs`). Ordinary states are builder methods. Anything GitHub does that you wouldn't guess gets a named function, linked to the real run that showed it.

**Real captures (contract tests).** `crates/core/tests/fixtures/` holds two runs as GitHub returned them, apart from redacted identities. Each attempt's jobs are saved as one document, with GitHub's pages of 100 merged:

| Fixture | Run | Checks |
|---|---|---|
| `merge-happy-path` | Mock merge with defaults, both gates approved ([46156467562](https://github.com/bojectify/gha-visualisation/actions/runs/46156467562)) | The run, all 116 jobs and the approvals deserialize into the typed models, and `mock_merge_job_names` matches the real names. The 8 workflow files at that commit build the full job graph in `tests/workflow_graph.rs` (#18) |
| `merge-rerun` | `fail=e2e/develop/basalt/3`, then "Re-run failed jobs" ([46156492446](https://github.com/bojectify/gha-visualisation/actions/runs/46156492446)) | What a re-run looks like: attempt 1 lists 64 jobs (skipped callers once each); attempt 2 lists all 116, with new ids and `run_attempt: 2`, and jobs that weren't re-run keep attempt 1's timestamps |

`tests/github_contract.rs` and `tests/builders.rs` use them. If GitHub changes a field we rely on, a contract test fails, and the fix is in `gha_core::github::actions`.

`tests/workflow_graph.rs` builds the workflow graph from the captured files, and also from the repo's own `.github/workflows/mock-*.yml`, so a change to a mock file that the parser can't read fails CI.

### Refreshing the captures

`scripts/capture-fixture.py` saves a run into `crates/core/tests/fixtures/<name>/`:
- the run;
- its jobs, for every attempt, with all pages merged;
- the workflow files at the commit that ran, including the cross-repo one;
- the approvals.

It needs a signed-in `gh`. To refresh, run the mock pipeline (see above) and capture:

```bash
python3 -I scripts/capture-fixture.py <happy-path run URL> --name merge-happy-path --force \
  --covers "needs-fan-out-fan-in,static-matrix-include-exclude-comma,dynamic-matrix,matrix-name-expressions,jobs-without-name,nested-reusable-workflows,matrix-on-reusable-caller,cross-repo-reusable-workflow,approval-gate,skipped-job,duplicate-job-names,over-100-jobs"
python3 -I scripts/capture-fixture.py <re-run URL> --name merge-rerun --no-workflows --force \
  --covers "rerun-attempt,failed-attempt,approval-gate,over-100-jobs"
```

Then update the expected values in the contract tests if the runs differ (run ids, the count of jobs that keep their timestamps).

- `--no-workflows` skips the workflow files, for a fixture whose commit another fixture already covers.
- `--force` replaces an existing fixture. `--name` must be a single directory name.
- `--watch` saves a snapshot of the jobs list each time it changes while the run is going (`jobs/snapshots/`). That's useful for investigating, but snapshots aren't committed: tests build in-progress states with the builders.
- `--covers` records labels in `fixture.json` for the shapes a fixture covers, e.g. `approval-gate,over-100-jobs`. The labels in use are:
  `needs-fan-out-fan-in`, `static-matrix-include-exclude-comma`, `dynamic-matrix`, `matrix-name-expressions`, `jobs-without-name`, `nested-reusable-workflows`, `matrix-on-reusable-caller`, `cross-repo-reusable-workflow`, `approval-gate`, `skipped-job`, `skipped-reusable-caller`, `duplicate-job-names`, `workflow-run-chain`, `over-100-jobs`, `failed-attempt`, `cancelled-run`, `rerun-attempt`, `manual-dispatch-sha-in-run-name`.
- Redaction covers user objects, git names and emails, and `Co-authored-by:` / `Signed-off-by:` lines in commit messages. Other free text (approval comments, branch names) is kept.
- The script's own tests: `python3 -I -m unittest discover -s scripts/tests -v`.

Not covered by a real run: the `404` when the GitHub App isn't installed on the shared repo. A public repo's workflow can always be read, so that case is built by hand when #18 needs it.
