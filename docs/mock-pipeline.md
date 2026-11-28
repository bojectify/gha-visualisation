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

## Capturing fixtures

`scripts/capture-fixture.py` saves a run for offline tests in `crates/core/tests/fixtures/<name>/`:
- the run;
- its jobs, for every attempt, with all pages merged;
- the workflow files at the commit that ran, including the cross-repo one;
- the approvals.

User identities are replaced with `mock-user`. It needs a signed-in `gh`.

```bash
python3 -I scripts/capture-fixture.py <run URL> --name merge-happy-path --covers "approval-gate,over-100-jobs" --watch
```

- `--watch`: start it while the run is going. It saves a snapshot of the jobs list each time it changes (`jobs/snapshots/`), then captures the finished run.
- `--covers`: comma-separated labels for the shapes a fixture covers, recorded in `fixture.json`. Use these labels (the spec's shape names contain commas, so they can't be used directly):
  `needs-fan-out-fan-in`, `static-matrix-include-exclude-comma`, `dynamic-matrix`, `matrix-name-expressions`, `jobs-without-name`, `nested-reusable-workflows`, `matrix-on-reusable-caller`, `cross-repo-reusable-workflow`, `approval-gate`, `skipped-job`, `skipped-reusable-caller`, `duplicate-job-names`, `workflow-run-chain`, `over-100-jobs`, `failed-attempt`, `cancelled-run`, `rerun-attempt`, `manual-dispatch-sha-in-run-name`.
- `--force`: replace an existing fixture. `--name` must be a single directory name.
- Redaction covers user objects, git names and emails, and `Co-authored-by:` / `Signed-off-by:` lines in commit messages. Other free text (approval comments, branch names) is kept.
- Tests: `python3 -I -m unittest discover -s scripts/tests -v`.

The first fixtures, all at `scale=fixture`, from runs on `main`:

| Fixture | How |
|---|---|
| `merge-happy-path` | Defaults, both gates approved, `--watch` |
| `after-merge` | The Mock after merge run that follows it |
| `merge-failed-shard` | `fail=e2e/develop/basalt/3` |
| `merge-rerun` | "Re-run failed jobs" on that run, gates approved |
| `merge-auto-rollback` | `fail=monitor/staging` |
| `merge-gate-cancelled` | Cancelled while waiting at the preprod gate, `--watch` |
| `merge-two-brands-skips` | `brands=aurora,cobalt`, `skip=e2e,lighthouse` |
| `rollback-prod` | Mock rollback, `environment=prod`, the happy path's SHA, approved |

Not covered by a real run: the `404` when the GitHub App isn't installed on the shared repo. A public repo's workflow can always be read, so that fixture is written by hand.
