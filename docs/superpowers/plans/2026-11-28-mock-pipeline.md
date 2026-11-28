# Mock Pipeline (#65) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A manually started, sleep-only `Mock merge` pipeline in this repo (about 116 jobs, 4 environments, 2 approval gates, 1 cross-repo reusable workflow), two small extra workflows, and a Python script that captures runs into redacted fixtures for #18/#19.

**Architecture:** Hand-written GitHub Actions YAML, flat in `.github/workflows/` with a `mock-` prefix. Every job runs one shared shell step that sleeps for `units × seconds-per-unit` and optionally fails. A tiny public repo `bojectify/gha-mock-shared-workflows` holds `report.yml`. `scripts/capture-fixture.py` (stdlib Python, shelling out to `gh api`) writes `crates/core/tests/fixtures/<name>/`.

**Tech Stack:** GitHub Actions YAML (no actions used), bash, jq (preinstalled on `ubuntu-latest`), Python 3 stdlib + `unittest`, `gh` CLI ≥ 2.48 (`--slurp`).

**Spec:** `docs/superpowers/specs/2026-11-28-mock-pipeline-design.md`

## Global Constraints

- No `uses:` steps in any mock workflow (no actions, not even checkout). `permissions: {}` at the top of every mock workflow file.
- Mock workflow files are flat in `.github/workflows/`: entry points `mock-*.yml`, reusable ones `mock-_*.yml`. `ci.yml` is not touched.
- `runs-on: ubuntu-latest` everywhere. Triggers are only `workflow_dispatch`, `workflow_call` and (one file) `workflow_run`. No cron, `push` or `pull_request`.
- Brands are `aurora`, `basalt` and `cobalt`. Environments are `mock-develop`, `mock-staging`, `mock-preprod` (gated) and `mock-prod` (gated).
- `fail-fast: false` on every matrix. Only the `apply` job (and `rollback` in `mock-rollback.yml`) declares `environment:`.
- No reference to any real organisation, client, product or brand anywhere.
- Fixtures replace every `type: "User"` identity with `mock-user` / id `0`. Repo and org names (`bojectify/...`) stay.
- Commits, pushes, PRs, issue edits and GitHub settings changes each need the owner's go-ahead. Ask once at the start whether commits on `chore/65-mock-pipeline` are fine throughout. Ask separately for each push/PR and settings change. The owner merges PRs.

## Review Focus

1. **A run with more than 100 jobs:** capture must merge every page of `/attempts/{n}/jobs`. The test with 2 fake pages is in Task 3.
2. **A cross-repo `referenced_workflows` entry, and the same file listed twice:** the file is fetched from the other repo at the recorded SHA, and written once. Tested in Task 2.
3. **Git identities in `head_commit.author` / `committer`** (name + email), not just `login` objects, and an `Organization` owner that must *not* be redacted. Tested in Task 2.
4. **Capturing into a fixture directory that already exists:** refuse with exit 2 unless `--force`, so old snapshots never mix with new ones. Tested in Task 3.
5. **An empty or whitespace-only `brands` input:** `plan` fails with a clear `::error::` rather than producing an empty matrix that GitHub rejects. Checked in Task 5.

---

## Shared conventions (used by Tasks 5–8)

**Top of every mock workflow file:**
```yaml
permissions: {}
env:
  SCALE: ${{ inputs.scale }}
  RANDOMISE: ${{ inputs.randomise }}
  FAIL: ${{ inputs.fail }}
```
`mock-merge.yml` and `mock-rollback.yml` declare `scale` (choice `fixture`/`demo`, default `fixture`), `randomise` (boolean, default `false`) and `fail` (string, default `""`) as `workflow_dispatch` inputs. Every `mock-_*.yml` and `report.yml` declares the same three as `workflow_call` inputs (`scale`/`fail`: string, `randomise`: boolean), and every caller passes them on. `mock-after-merge.yml` has no inputs and sets `SCALE: fixture`, `RANDOMISE: false`, `FAIL: ""` literally.

**Every job** sets `env: { KEY: <job key>, UNITS: <units> }` and has exactly one step. That step is the sleep step below. Define it once per file with an anchor (`- &sleep`) and reuse it as `- *sleep`:
```yaml
- &sleep
  name: Run
  shell: bash
  run: |
    case "$SCALE" in demo) per=20 ;; *) per=1 ;; esac
    secs=$(( UNITS * per ))
    if [ "$RANDOMISE" = "true" ]; then secs=$(( secs * (50 + RANDOM % 101) / 100 )); fi
    echo "mock job $KEY: sleeping ${secs}s"
    sleep "$secs"
    if [ "$GITHUB_RUN_ATTEMPT" = "1" ] && [[ ",${FAIL// /}," == *",$KEY,"* ]]; then
      echo "::error::mock job $KEY failed on request (fail input)"
      exit 1
    fi
```
Jobs that also write outputs (`plan`, `check-skip-labels`) have a second step before `*sleep` that writes `$GITHUB_OUTPUT`.

**Job keys and units** (fixture scale: 1 s per unit; demo scale: 20 s per unit):

| Job | Key | Units |
|---|---|---|
| plan | `plan` | 1 |
| check-skip-labels | `check-skip-labels` | 1 |
| dictionary | `dictionary/{brand}` | 2 |
| lint / typecheck / unit | `lint` / `typecheck` / `unit` | 3 / 3 / 5 |
| storybook shard | `storybook/{n}` | 6 |
| apply / verify | `apply/{env}/{brand}` / `verify/{env}/{brand}` | 3 / 1 |
| e2e shard | `e2e/{env}/{brand}/{n}` | 6 |
| lighthouse | `lighthouse/{env}/{brand}/{mobile\|desktop\|tablet}` | 2 |
| load test | `load/{env}` | 8 |
| smoke | `smoke/{env}/{brand}` | 2 |
| monitor / auto-rollback | `monitor/{env}` / `auto-rollback/{env}` | 4 / 3 |
| report (shared repo) | `report/collect` / `report/publish` | 1 / 1 |
| rollback / its verify | `rollback/{env}/{brand}` / `rollback-verify/{env}/{brand}` | 3 / 1 |
| after-merge | `after-merge/release-notes` / `after-merge/notify` | 1 / 1 |

`{env}` is the short name (`develop`, `staging`, `preprod`, `prod`). The environment name is `mock-{env}`.

**Dispatching on the branch** (works once a file with the same name exists on `main`, after Task 1):
```bash
gh workflow run mock-merge.yml --ref chore/65-mock-pipeline -f scale=fixture
RUN=$(gh run list --workflow mock-merge.yml --branch chore/65-mock-pipeline -L1 --json databaseId -q '.[0].databaseId')
gh run watch "$RUN" --exit-status
gh api --paginate --slurp "repos/bojectify/gha-visualisation/actions/runs/$RUN/jobs?per_page=100" \
  --jq '[.[].jobs[]] | (length|tostring) + " jobs", (map(.name) | sort | .[])'
```

---

### Task 1: Bootstrap the workflow names on `main`

`workflow_dispatch` (and `gh workflow run --ref`) only works for a workflow file that exists on the default branch. This PR lands placeholders and the design docs, so later tasks can be dispatched from the feature branch.

**Files:**
- Create: `.github/workflows/mock-merge.yml`, `.github/workflows/mock-rollback.yml` (placeholders)
- Add: `docs/superpowers/specs/2026-11-28-mock-pipeline-design.md`, `docs/superpowers/plans/2026-11-28-mock-pipeline.md`

**Interfaces:**
- Produces: workflows named `Mock merge` (`mock-merge.yml`) and `Mock rollback` (`mock-rollback.yml`) on `main`, each with `on: workflow_dispatch`, `permissions: {}` and one job `placeholder` that runs `echo "placeholder for #65"`. The header comment says it will be replaced by the full mock pipeline (#65).

- [ ] **Step 1:** Write the two placeholder files. Create a separate branch `chore/65-mock-pipeline-bootstrap` from `main` holding only these 2 files and the 2 docs.
- [ ] **Step 2:** Commit, then, with the owner's go-ahead, push and open the PR "Bootstrap mock pipeline workflow names (#65)". The body explains why placeholders land first and includes `Part of #65` (not `Closes`).
- [ ] **Step 3:** Verify: the PR's `check` and `cargo-deny` checks pass. After the owner merges, `gh workflow list --all | grep -E 'Mock (merge|rollback)'` shows both workflows.
- [ ] **Step 4:** Rebase `chore/65-mock-pipeline` onto the new `main`.

### Task 2: Capture script: pure helpers

**Files:**
- Create: `scripts/capture-fixture.py`
- Test: `scripts/tests/test_capture_fixture.py` (loads the hyphenated script with `importlib.util.spec_from_file_location`)

**Interfaces:**
- Produces (in `scripts/capture-fixture.py`):
  - `@dataclass(frozen=True) class RunRef: owner: str; repo: str; run_id: int`
  - `@dataclass(frozen=True) class WorkflowRef: owner: str; repo: str; path: str; sha: str`. Its property `out_path -> str` returns `"workflows/{owner}/{repo}/{path}"`.
  - `parse_run_url(url: str) -> RunRef`. It raises `ValueError` on anything that isn't `https://github.com/{owner}/{repo}/actions/runs/{id}`, optionally followed by `/attempts/{n}` or `/job/{id}`, and/or a query string.
  - `workflow_refs(run: dict) -> list[WorkflowRef]`. The entry workflow comes first: `run["repository"]["full_name"]`, `run["path"]` with any `@…` suffix stripped, and `run["head_sha"]`. Then each `referenced_workflows` entry: `path` is `"{owner}/{repo}/{file path}@{ref}"`, split at the last `@`, and the entry's `sha` is used. Duplicates (same owner, repo, path and sha) are dropped and order is kept.
  - `redact(value: Any) -> Any`. Returns a deep copy. Any dict with `"login"` and `type == "User"` gets `login="mock-user"`, `id=0`, `node_id="MOCK_USER"`, and every key ending in `url` set to `""`. Any dict with both `"name"` and `"email"` keys (git identity) gets `name="mock-user"` and `email="mock-user@example.invalid"`. Everything else is unchanged, including `Organization` and `Bot` objects.

- [ ] **Step 1: Write failing tests**
  - `test_parse_run_url_plain`: `parse_run_url("https://github.com/bojectify/gha-visualisation/actions/runs/123")` returns `RunRef("bojectify", "gha-visualisation", 123)`.
  - `test_parse_run_url_attempt_suffix`: the same URL with `/attempts/2` gives the same `RunRef`.
  - `test_parse_run_url_rejects`: `ValueError` for `"https://github.com/bojectify/gha-visualisation/pull/5"` and for `"123"`.
  - `test_workflow_refs_entry_first_then_referenced`: given a run with full_name `bojectify/gha-visualisation`, path `.github/workflows/mock-merge.yml`, head_sha `aaa`, and referenced entries `bojectify/gha-visualisation/.github/workflows/mock-_deploy.yml@refs/heads/x` (sha `aaa`) and `bojectify/gha-mock-shared-workflows/.github/workflows/report.yml@main` (sha `bbb`). It returns 3 refs, in that order, with the shared one as `WorkflowRef("bojectify", "gha-mock-shared-workflows", ".github/workflows/report.yml", "bbb")`.
  - `test_workflow_refs_dedupes`: the deploy entry listed twice gives 2 refs in total, not 3.
  - `test_out_path`: `"workflows/bojectify/gha-mock-shared-workflows/.github/workflows/report.yml"`.
  - `test_redact_user`: `{"login": "someone", "id": 42, "node_id": "U_x", "type": "User", "avatar_url": "https://…", "html_url": "https://…"}` becomes `login == "mock-user"`, `id == 0`, `node_id == "MOCK_USER"`, `avatar_url == ""`, `html_url == ""`, and `type == "User"`.
  - `test_redact_nested_and_git_identity`: a run dict with `actor`, `triggering_actor` (User) and `head_commit.author = {"name": "Some One", "email": "a@b.c"}` gets all three redacted. The input object isn't mutated.
  - `test_redact_keeps_org_and_bot`: `repository.owner` with `type: "Organization"`, `login: "bojectify"`, and `{"login": "github-actions[bot]", "type": "Bot"}` are both unchanged.
- [ ] **Step 2:** Run `python3 -I -m unittest discover -s scripts/tests -v`. Expected: errors, because the functions are missing.
- [ ] **Step 3:** Implement the 2 dataclasses and 3 functions in `scripts/capture-fixture.py`, with a module docstring in the style of `scripts/audit-gpui-pre.py` (purpose, usage, exit codes 0/1/2).
- [ ] **Step 4:** Run the same command. Expected: all tests pass.
- [ ] **Step 5:** Commit: `Add fixture-capture helpers: run URL, workflow refs, redaction (#65)`.

### Task 3: Capture script: fetching, writing, watching, CLI

**Files:**
- Modify: `scripts/capture-fixture.py`
- Test: `scripts/tests/test_capture_fixture.py`

**Interfaces:**
- Consumes: `RunRef`, `WorkflowRef`, `parse_run_url`, `workflow_refs`, `redact` (Task 2).
- Produces:
  - `class Api(Protocol)`, with `get(path: str) -> Any` (one JSON response), `get_pages(path: str) -> list[Any]` (every page) and `get_raw(path: str) -> bytes`.
  - `class GhApi`, implementing `Api` with `subprocess.run(["gh", "api", …])`:
    - `get_pages` adds `--paginate --slurp`;
    - `get_raw` adds `-H "Accept: application/vnd.github.raw"`;
    - a non-zero exit raises `GhError(stderr)`.
  - `fetch_jobs(api: Api, ref: RunRef, attempt: int) -> dict` fetches `repos/{o}/{r}/actions/runs/{id}/attempts/{n}/jobs?per_page=100` with `get_pages`. It returns `{"total_count": <first page's>, "jobs": [every page's jobs, in order]}`.
  - `capture(api: Api, ref: RunRef, out_dir: Path, *, source_url: str, covers: list[str], captured_at: str) -> None` writes, all through `redact` and as JSON with `indent=2` and a trailing newline:
    - `run.json`;
    - `jobs/attempt-{n}.json` for n = 1…`run_attempt`;
    - `approvals.json` (from `repos/{o}/{r}/actions/runs/{id}/approvals`);
    - each `WorkflowRef`'s raw file at `out_dir/ref.out_path` (fetched from `repos/{owner}/{repo}/contents/{path}?ref={sha}`, bytes unchanged);
    - `fixture.json` = `{"source": source_url, "run_id", "run_status": run["status"], "run_conclusion": run["conclusion"], "captured_at", "covers": covers, "redacted": true}`.
  - `watch(api: Api, ref: RunRef, out_dir: Path, *, interval: float, sleep: Callable[[float], None] = time.sleep) -> int` loops. Each pass it fetches the run, then `fetch_jobs` for its current `run_attempt`, redacts, and writes `jobs/snapshots/{NNNN}.json` (4 digits, from `0001`) only when the jobs document differs from the last one written. It stops after the pass where `run["status"] == "completed"`, and returns the number of snapshots written.
  - `main(argv: list[str]) -> int`, with the CLI `capture-fixture.py <run-url> --name NAME [--covers a,b] [--watch] [--interval 5] [--out crates/core/tests/fixtures] [--force]`:
    - it returns 2 on a bad URL, or if `out/NAME` exists without `--force` (with `--force`, the directory is removed first);
    - it returns 1 on `GhError`;
    - otherwise it runs `watch` (if asked), then `capture`, and returns 0.

Tests use a `FakeApi` defined in the test file: a dict from path to response, recording each call. A missing path raises `GhError`.

- [ ] **Step 1: Write failing tests**
  - `test_fetch_jobs_merges_pages`: two pages of 100 and 16 jobs (total_count 116) give `len(jobs) == 116`, `total_count == 116`, and the order is kept.
  - `test_capture_writes_expected_tree`: a run with `run_attempt: 2`, one cross-repo referenced workflow and an approval by a User. Afterwards these files exist: `run.json`, `jobs/attempt-1.json`, `jobs/attempt-2.json`, `approvals.json`, `fixture.json`, and both workflow files under `workflows/…`, byte-identical to the fake raw content. `approvals.json`'s user login is `mock-user`. `fixture.json["redacted"] is True`.
  - `test_capture_in_progress_records_status`: a run with `status: "in_progress"` is captured, and `fixture.json["run_status"] == "in_progress"`.
  - `test_watch_writes_only_on_change`: the fake returns job documents A, A, B, B (the run is `completed` on the 4th poll). `watch` returns 2 and writes `0001.json` == A and `0002.json` == B. `sleep` (a fake) is called 3 times.
  - `test_main_refuses_existing_dir`: `out/NAME` exists. `main([...])` returns 2 and the directory is untouched. With `--force`, it proceeds (using a FakeApi injected via a module-level factory `make_api`, which defaults to `GhApi`).
  - `test_main_bad_url_returns_2`.
- [ ] **Step 2:** Run `python3 -I -m unittest discover -s scripts/tests -v`. Expected: the new tests fail.
- [ ] **Step 3:** Implement `Api`, `GhError`, `GhApi`, `fetch_jobs`, `capture`, `watch`, `make_api` and `main`, plus `if __name__ == "__main__": sys.exit(main(sys.argv[1:]))`.
- [ ] **Step 4:** Run the tests. Expected: all pass. Also run `python3 -I scripts/capture-fixture.py --help` and check the usage text shows.
- [ ] **Step 5:** Smoke-test against a real run (read-only): `python3 -I scripts/capture-fixture.py <URL of any completed ci.yml run> --name smoke --out "$TMPDIR/fx"`. Expected: exit 0, `ci.yml` under `workflows/bojectify/gha-visualisation/.github/workflows/`, and `grep -r "$(gh api user --jq .login)" "$TMPDIR/fx"` finds nothing. Delete the output.
- [ ] **Step 6:** Commit: `Add fixture-capture script for mock pipeline runs (#65)`.

### Task 4: GitHub setup (owner's go-ahead for each item)

**Files (in the new repo `bojectify/gha-mock-shared-workflows`):**
- Create: `README.md`, `.github/workflows/report.yml`

**Interfaces:**
- Produces:
  - `report.yml`: `name: Report`, `on: workflow_call` with inputs `scale`, `randomise` and `fail` (see Shared conventions). Two jobs, `collect` (name `Collect`, key `report/collect`) and `publish` (no `name:`, `needs: collect`, key `report/publish`). Both have `if: ${{ always() }}`.
  - Environments in `bojectify/gha-visualisation`: `mock-develop` and `mock-staging` with no protection rules, and `mock-preprod` and `mock-prod` with `reviewers: [{type: User, id: <owner's id from gh api user>}]` and `prevent_self_review: false`. None has a deployment-branch policy.

- [ ] **Step 1:** Ask the owner to approve the 3 changes below. Then make them:
  - `gh repo create bojectify/gha-mock-shared-workflows --public --description "Mock shared reusable workflows for GHA Visualisation (sleep-only)"`. Push `README.md` (what it's for, that the jobs only sleep, a link to this repo's `docs/mock-pipeline.md`) and `report.yml` to `main` there.
  - Shared repo Actions policy: `gh api -X PUT repos/bojectify/gha-mock-shared-workflows/actions/permissions -F enabled=true -f allowed_actions=selected`, then `gh api -X PUT …/actions/permissions/selected-actions -F github_owned_allowed=false -F verified_allowed=false -f 'patterns_allowed[]='` (so nothing is allowed beyond the org's own).
  - The 4 environments, via `gh api -X PUT repos/bojectify/gha-visualisation/environments/mock-{env}` (with the JSON body above for the gated two).
- [ ] **Step 2:** Verify: `gh api repos/bojectify/gha-visualisation/environments --jq '[.environments[] | {name, rules: [.protection_rules[].type]}]'` shows the 4 environments, with `required_reviewers` only on preprod and prod. `gh api repos/bojectify/gha-mock-shared-workflows/contents/.github/workflows/report.yml --jq .name` prints `report.yml`.

### Task 5: `Mock merge`, stage 1 (checks and component tests)

**Files:**
- Modify: `.github/workflows/mock-merge.yml` (replaces the placeholder)
- Create: `.github/workflows/mock-_component-tests.yml`

**Interfaces:**
- Produces:
  - `mock-merge.yml`: `name: Mock merge` and `run-name: Mock merge ${{ github.sha }}`. Inputs: `scale`, `randomise`, `fail`, `brands` (string, default `aurora,basalt,cobalt`) and `skip` (string, default `""`).
    - `plan` (`name: Plan`) has output `brands`, a compact JSON array built from the `brands` input: split on commas, trim each, drop empties (`jq -cn --arg b "$BRANDS" '$b | split(",") | map(gsub("^\\s+|\\s+$"; "")) | map(select(length > 0))'`). If the array is empty, it prints `::error::brands input is empty` and exits 1.
    - `check-skip-labels` (no `name:`) has outputs `e2e`, `lighthouse` and `load`, each `true`/`false` according to whether the word is in the comma-separated `skip` input.
    - `dictionary` (`name: Fetch dictionary keys (${{ matrix.brand }})`, `needs: plan`, `matrix.brand: ${{ fromJSON(needs.plan.outputs.brands) }}`).
    - `lint`, `typecheck` and `unit` (no `name:`).
    - `component-tests` (`name: Component tests`, `needs: plan`) calls `./.github/workflows/mock-_component-tests.yml`.
  - `mock-_component-tests.yml`: job `storybook`, `name: storybook (${{ matrix.shard }}/8)`, `matrix.shard: [1,2,3,4,5,6,7,8]`.

- [ ] **Step 1:** Write both files following Shared conventions.
- [ ] **Step 2:** If `actionlint` is installed, run `actionlint .github/workflows/mock-*.yml`. Expected: no output. (Ask before `brew install actionlint`. Without it, GitHub's own validation in the next step is the check.)
- [ ] **Step 3:** Commit, push the branch (owner's go-ahead), and dispatch with defaults (see Shared conventions). Expected: the run succeeds with **16 jobs**. The list contains `Plan`, `check-skip-labels`, `lint`, `typecheck`, `unit`, `Fetch dictionary keys (aurora)` and its 2 siblings, and `Component tests / storybook (1/8)` … `(8/8)`.
- [ ] **Step 4:** Dispatch with `-f brands=' , '`. Expected: the run fails at `Plan` with the annotation `brands input is empty`.
- [ ] **Step 5:** Dispatch with `-f fail=storybook/3`. Expected: only `Component tests / storybook (3/8)` fails, and the other 7 shards succeed (fail-fast is off). Then `gh run rerun "$RUN" --failed` and watch: attempt 2 succeeds.

### Task 6: Deploy, environment tests and monitoring (develop, staging)

**Files:**
- Create: `.github/workflows/mock-_deploy.yml`, `mock-_deploy-brand.yml`, `mock-_env-tests.yml`, `mock-_e2e.yml`, `mock-_monitor.yml`
- Modify: `.github/workflows/mock-merge.yml`

**Interfaces:**
- Consumes: `plan.outputs.brands` and `check-skip-labels.outputs.{e2e,lighthouse,load}` (Task 5).
- Produces (all `workflow_call`, all taking `scale`, `randomise`, `fail`, plus what's listed):
  - `mock-_deploy.yml(environment: string, brands: string)`: job `deploy`, `name: deploy (${{ matrix.brand }})`, `matrix.brand: ${{ fromJSON(inputs.brands) }}`. It calls `./.github/workflows/mock-_deploy-brand.yml` with `environment` and `brand`.
  - `mock-_deploy-brand.yml(environment: string, brand: string)`: `apply` (no `name:`, `environment: mock-${{ inputs.environment }}`), then `verify` (no `name:`, `needs: apply`).
  - `mock-_env-tests.yml(environment: string, brands: string, skip_e2e: boolean, skip_lighthouse: boolean, skip_load: boolean)`:
    - `e2e`: `name: e2e (${{ matrix.brand }})`, `if: ${{ !inputs.skip_e2e }}`, `matrix.brand: ${{ fromJSON(inputs.brands) }}`. It calls `./.github/workflows/mock-_e2e.yml` with `environment` and `brand`.
    - `lighthouse`: `name: lighthouse (${{ matrix.brand }}, ${{ matrix.profile }})`, `if: ${{ !inputs.skip_lighthouse }}`. Static matrix `brand: [aurora, basalt, cobalt]` × `profile: ["mobile, slow 4G", desktop]`, `exclude: [{brand: cobalt, profile: desktop}]`, `include: [{brand: aurora, profile: tablet}]`. That's 6 jobs. Key suffix: `desktop`, `tablet`, or `mobile` for the comma value.
    - `load-test`: `name: Load test`, `if: ${{ !inputs.skip_load }}`.
  - `mock-_e2e.yml(environment: string, brand: string)`: job `shard`, `name: e2e (${{ inputs.brand }}, ${{ matrix.shard }}/8)`, `matrix.shard: [1..8]`.
  - `mock-_monitor.yml(environment: string)`:
    - `monitor`: `name: Monitor ${{ inputs.environment }}`.
    - `auto-rollback`: `name: Automatic rollback`, `needs: monitor`, `if: ${{ failure() && needs.monitor.result == 'failure' }}`.
  - Added to `mock-merge.yml`, each passing `brands: ${{ needs.plan.outputs.brands }}` where relevant, and `skip_*: ${{ needs.check-skip-labels.outputs.<x> == 'true' }}`:
    - `deploy-develop` (`name: Deploy develop`), needing every stage-1 job;
    - `test-develop` (`name: Test develop`), needing `deploy-develop` and `check-skip-labels`;
    - `deploy-staging` (needing `test-develop`), then `test-staging`, then `monitor-staging` (`name: Monitor staging`, calling `mock-_monitor.yml`).

- [ ] **Step 1:** Write the 5 files and the new `mock-merge.yml` jobs. Run actionlint if available.
- [ ] **Step 2:** Commit, push, and dispatch with defaults. Expected: success with **16 + 6×2 + 31×2 + 2 = 92 jobs**. They include `Test develop / e2e (basalt) / e2e (basalt, 3/8)`, `Test develop / lighthouse (aurora, mobile, slow 4G)`, `Deploy staging / deploy (cobalt) / apply`, and `Monitor staging / Automatic rollback` with conclusion `skipped`. `gh api repos/bojectify/gha-visualisation/deployments --jq '[.[] | select(.sha == "<head sha>") | .environment] | sort'` shows 3 × `mock-develop` and 3 × `mock-staging`.
- [ ] **Step 3:** Dispatch with `-f fail=monitor/staging`. Expected: `Monitor staging / Automatic rollback` succeeds (it ran).
- [ ] **Step 4:** Dispatch with `-f brands=aurora,cobalt -f skip=e2e,lighthouse`. Expected:
  - deploy jobs only for aurora and cobalt;
  - `Test develop / e2e (…)` appears as one skipped job (record its exact name in the task report; it may contain a literal `${{ matrix.brand }}`);
  - the lighthouse jobs are skipped;
  - `Load test` runs.

### Task 7: Gates, smoke tests and the cross-repo report

**Files:**
- Modify: `.github/workflows/mock-merge.yml`

**Interfaces:**
- Consumes: `mock-_deploy.yml`, `mock-_monitor.yml` (Task 6), and `report.yml` in the shared repo (Task 4).
- Produces, in `mock-merge.yml`:
  - `deploy-preprod` (`name: Deploy preprod`, needs `monitor-staging`), then `smoke-preprod` (`name: smoke (${{ matrix.brand }})`, `needs: [plan, deploy-preprod]`, `matrix.brand: ${{ fromJSON(needs.plan.outputs.brands) }}`), then `monitor-preprod` (`needs: smoke-preprod`);
  - the same three for `prod`;
  - `report` (`name: Report`, `if: ${{ always() }}`, needing every other top-level job) using `bojectify/gha-mock-shared-workflows/.github/workflows/report.yml@main`.

- [ ] **Step 1:** Add the jobs. Run actionlint if available.
- [ ] **Step 2:** Commit, push, and dispatch with defaults. Ask the owner to approve the `mock-preprod` gate, then the `mock-prod` gate, in the GitHub UI. Expected:
  - each gate needs exactly one approval;
  - the run succeeds with **116 jobs**, and the jobs API needs 2 pages;
  - `Report / Collect` and `Report / publish` are present.
- [ ] **Step 3:** If the dispatch is refused because the cross-repo workflow isn't allowed, stop and ask the owner before adding the pattern `bojectify/gha-mock-shared-workflows/.github/workflows/*` to this repo's selected actions. If it's refused for SHA pinning, pin `report.yml` to the shared repo's `main` commit SHA with a `# main` comment.
- [ ] **Step 4:** Dispatch again and cancel while it waits at the preprod gate (`gh run cancel "$RUN"`). Expected: the gated `apply` jobs end `cancelled`, and both `Report` inner jobs still run. If they don't, record what happened in the task report rather than working around it.
- [ ] **Step 5:** `gh api repos/bojectify/gha-visualisation/actions/runs/<run from Step 2> --jq '.referenced_workflows[].path'` lists the 5 local reusable files and the `bojectify/gha-mock-shared-workflows/...report.yml@main` entry.

### Task 8: `Mock rollback` and `Mock after merge`

**Files:**
- Modify: `.github/workflows/mock-rollback.yml` (replaces the placeholder)
- Create: `.github/workflows/mock-after-merge.yml`

**Interfaces:**
- Produces:
  - `mock-rollback.yml`: `name: Mock rollback` and `run-name: Rollback ${{ inputs.environment }} → ${{ inputs.sha }}`. Inputs: `environment` (choice `develop`/`staging`/`preprod`/`prod`), `sha` (string, required), plus `scale`, `randomise` and `fail`. Jobs:
    - `rollback`: `name: rollback (${{ matrix.brand }})`, static `brand: [aurora, basalt, cobalt]`, `environment: mock-${{ inputs.environment }}`;
    - `verify`: `name: verify (${{ matrix.brand }})`, `needs: rollback`, same matrix, key `rollback-verify/{env}/{brand}`.
  - `mock-after-merge.yml`: `name: Mock after merge`, `on: workflow_run: {workflows: [Mock merge], types: [completed], branches: [main]}`. Jobs: `release-notes` (`name: Release notes`), then `notify` (no `name:`).

- [ ] **Step 1:** Write both files. Run actionlint if available.
- [ ] **Step 2:** Commit, push, and dispatch: `gh workflow run mock-rollback.yml --ref chore/65-mock-pipeline -f environment=staging -f sha=0123abc`. Expected: the run's `display_title` is `Rollback staging → 0123abc`, and 6 jobs succeed.
- [ ] **Step 3:** `mock-after-merge.yml` can't run until it's on `main`. It's verified in Task 10.

### Task 9: Docs, then the main PR

**Files:**
- Create: `docs/mock-pipeline.md`
- Modify: `ARCHITECTURE.md` (a short "Mock pipeline" subsection after "Pipelines that span several workflows")

**Interfaces:**
- Produces: `docs/mock-pipeline.md`, covering:
  - what the mock is for;
  - the 4 workflows and the shared repo;
  - the inputs table;
  - the job-key table (copied from Shared conventions);
  - how to dispatch and approve gates;
  - the 20-concurrent-jobs warning (don't start a demo-scale run while a PR needs its checks);
  - how to capture each fixture in Task 10.

  The ARCHITECTURE.md subsection is 2–4 lines pointing at it.

- [ ] **Step 1:** Write the docs. Check every workflow, input and key name against the YAML.
- [ ] **Step 2:** Run `python3 -I -m unittest discover -s scripts/tests -v` (all pass) and `git diff main --stat` (only mock workflows, the script, its tests and docs, with `ci.yml` untouched).
- [ ] **Step 3:** Commit. With the owner's go-ahead, push and open the PR "Mock pipeline and fixture-capture script (#65)", with `Part of #65`. The owner merges.

### Task 10: Capture the first fixtures (from `main`), and update #65

**Files:**
- Create: `crates/core/tests/fixtures/{merge-happy-path,merge-failed-shard,merge-rerun,merge-auto-rollback,merge-gate-cancelled,merge-two-brands-skips,rollback-prod,after-merge}/`

**Interfaces:**
- Consumes: `scripts/capture-fixture.py` (Task 3) and the workflows on `main` (Tasks 5–8).

Run every dispatch on `main` (`--ref main`), at `scale=fixture`, on a new branch `chore/65-mock-fixtures`. Pass `--covers` using the shape names from the spec's "Shapes covered" table.

- [ ] **Step 1: `merge-happy-path`.** Dispatch with defaults. Start `capture-fixture.py <url> --name merge-happy-path --watch --covers …` straight away. The owner approves both gates. Expected: exit 0, and `jobs/snapshots/` has several files. Check `du -sh` of the fixture: if it's over 5 MB, strip `steps` from snapshot files only (in `watch`, with a unit test), record `"snapshots_without_steps": true` in `fixture.json`, and re-capture.
- [ ] **Step 2: `after-merge`.** Find the `Mock after merge` run triggered by Step 1's run: `gh run list --workflow mock-after-merge.yml -L1`. Capture it. Expected: `run.json` has `"event": "workflow_run"`.
- [ ] **Step 3: `merge-failed-shard`.** Dispatch with `fail=e2e/develop/basalt/3` and capture. Expected: one failed shard, and everything from `Deploy staging` onwards is skipped except `Report`.
- [ ] **Step 4: `merge-rerun`.** Run `gh run rerun <Step 3 run> --failed` and approve the gates. Capture with `--name merge-rerun`. Expected: `jobs/attempt-1.json` and `jobs/attempt-2.json`, and the run concludes `success`.
- [ ] **Step 5: the rest.** Capture:
  - `merge-auto-rollback` (`fail=monitor/staging`);
  - `merge-gate-cancelled` (cancel at the preprod gate, using `--watch`);
  - `merge-two-brands-skips` (`brands=aurora,cobalt`, `skip=e2e,lighthouse`);
  - `rollback-prod` (`mock-rollback.yml`, `environment=prod`, `sha=<Step 1's head_sha>`, with the owner approving).
- [ ] **Step 6:** Check redaction across all fixtures: `grep -rlE "$(gh api user --jq '.login + "|" + (.id|tostring)')|@users.noreply" crates/core/tests/fixtures`. Expected: no output. Then list every email address left: `grep -rhoE '[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[a-z]+' crates/core/tests/fixtures | sort -u`. Expected: only `mock-user@example.invalid` (plus addresses that are part of GitHub URLs, if any).
- [ ] **Step 7:** Commit. With the owner's go-ahead, push and open the PR "First mock pipeline fixtures (#65)" with `Closes #65`.
- [ ] **Step 8:** With the owner's go-ahead, rewrite #65's body to the new scope. Use the spec's "Docs and issues to update" for the details: this repo + one shared repo, a single merge pipeline started by hand, no thin callers or PR flow, the done-when list updated to match. Tick its boxes.
