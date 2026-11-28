#!/usr/bin/env python3
"""Capture a GitHub Actions run as a test fixture for crates/core.

Given the URL of a run (normally of the mock pipeline, see
docs/mock-pipeline.md), this script saves what #18 and #19 need to work
offline, exactly as GitHub returned it apart from redacted identities:

  1. the run (`run.json`),
  2. its jobs for every attempt, all pages merged (`jobs/attempt-N.json`),
  3. the workflow files at the commit that ran: the entry workflow and every
     reusable workflow in `referenced_workflows`, including ones in other
     repos (`workflows/{owner}/{repo}/{path}`),
  4. the environment approvals (`approvals.json`),
  5. `fixture.json`: where it came from, when, and which shapes it covers.

With --watch it first polls the run until it completes, writing a snapshot
of the jobs list (`jobs/snapshots/NNNN.json`) each time it changes. Those
are the in-between states, with jobs not yet scheduled.

Every user identity (`type: "User"` objects and git name/email pairs) is
replaced with `mock-user`. Repo and org names are kept.

Needs only the standard library and a signed-in `gh` CLI (>= 2.48).

usage: python3 -I scripts/capture-fixture.py <run-url> --name NAME
           [--covers a,b] [--watch] [--interval 5]
           [--out crates/core/tests/fixtures] [--force] [--no-workflows]

Exit status: 0 on success, 1 if a GitHub API call fails, 2 on a usage error
(bad URL, or the fixture directory exists and --force wasn't given).
"""

import argparse
import copy
import datetime
import json
import pathlib
import re
import shutil
import subprocess
import sys
import time
from dataclasses import dataclass
from typing import Any, Callable, Protocol

PLACEHOLDER_LOGIN = "mock-user"
PLACEHOLDER_EMAIL = "mock-user@example.invalid"
WATCH_RETRIES = 3  # consecutive failed polls tolerated by --watch before giving up

_SAFE_NAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
_TRAILER = re.compile(r"(?im)^((?:co-authored-by|signed-off-by):[ \t]*).*$")

_RUN_URL = re.compile(
    r"^https://github\.com/(?P<owner>[^/]+)/(?P<repo>[^/]+)/actions/runs/(?P<id>\d+)"
    r"(?:/attempts/\d+|/job/\d+)?/?(?:\?.*)?$"
)


@dataclass(frozen=True)
class RunRef:
    owner: str
    repo: str
    run_id: int


@dataclass(frozen=True)
class WorkflowRef:
    owner: str
    repo: str
    path: str
    sha: str

    @property
    def out_path(self) -> str:
        return f"workflows/{self.owner}/{self.repo}/{self.path}"


def parse_run_url(url: str) -> RunRef:
    match = _RUN_URL.match(url)
    if not match:
        raise ValueError(f"not a GitHub Actions run URL: {url!r}")
    return RunRef(match["owner"], match["repo"], int(match["id"]))


def workflow_refs(run: dict) -> list[WorkflowRef]:
    """The entry workflow first, then each referenced workflow, without duplicates."""
    owner, repo = run["repository"]["full_name"].split("/", 1)
    entry_path = run["path"].split("@", 1)[0]
    refs = [WorkflowRef(owner, repo, entry_path, run["head_sha"])]
    for entry in run.get("referenced_workflows") or []:
        location = entry["path"].rsplit("@", 1)[0]
        ref_owner, ref_repo, path = location.split("/", 2)
        ref = WorkflowRef(ref_owner, ref_repo, path, entry["sha"])
        if ref not in refs:
            refs.append(ref)
    return refs


def redact(value: Any) -> Any:
    """A deep copy of `value` with user identities replaced by placeholders."""
    value = copy.deepcopy(value)
    _redact_in_place(value)
    return value


def _redact_in_place(value: Any) -> None:
    if isinstance(value, dict):
        if "login" in value and value.get("type") == "User":
            value["login"] = PLACEHOLDER_LOGIN
            value["id"] = 0
            value["node_id"] = "MOCK_USER"
            for key in value:
                if key.endswith("url"):
                    value[key] = ""
        if "name" in value and "email" in value:
            value["name"] = PLACEHOLDER_LOGIN
            value["email"] = PLACEHOLDER_EMAIL
        if isinstance(value.get("message"), str):
            value["message"] = _TRAILER.sub(
                rf"\1{PLACEHOLDER_LOGIN} <{PLACEHOLDER_EMAIL}>", value["message"]
            )
        for child in value.values():
            _redact_in_place(child)
    elif isinstance(value, list):
        for child in value:
            _redact_in_place(child)


class GhError(Exception):
    """A `gh api` call failed."""


class Api(Protocol):
    def get(self, path: str) -> Any: ...

    def get_pages(self, path: str) -> list[Any]: ...

    def get_raw(self, path: str) -> bytes: ...


class GhApi:
    """Calls the GitHub REST API through the signed-in `gh` CLI."""

    def _run(self, args: list[str]) -> bytes:
        result = subprocess.run(["gh", "api", *args], capture_output=True)
        if result.returncode != 0:
            raise GhError(result.stderr.decode(errors="replace").strip())
        return result.stdout

    def get(self, path: str) -> Any:
        return json.loads(self._run([path]))

    def get_pages(self, path: str) -> list[Any]:
        return json.loads(self._run(["--paginate", "--slurp", path]))

    def get_raw(self, path: str) -> bytes:
        return self._run(["-H", "Accept: application/vnd.github.raw", path])


def make_api() -> Api:
    return GhApi()


def _run_path(ref: RunRef) -> str:
    return f"repos/{ref.owner}/{ref.repo}/actions/runs/{ref.run_id}"


def fetch_jobs(api: Api, ref: RunRef, attempt: int) -> dict:
    """Every job of one attempt, all pages merged into one jobs-list document."""
    pages = api.get_pages(f"{_run_path(ref)}/attempts/{attempt}/jobs?per_page=100")
    jobs = [job for page in pages for job in page["jobs"]]
    return {"total_count": pages[0]["total_count"] if pages else 0, "jobs": jobs}


def _write_json(path: pathlib.Path, value: Any) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2) + "\n")


def capture(
    api: Api,
    ref: RunRef,
    out_dir: pathlib.Path,
    *,
    source_url: str,
    covers: list[str],
    captured_at: str,
    include_workflows: bool = True,
) -> None:
    run = api.get(_run_path(ref))
    _write_json(out_dir / "run.json", redact(run))
    for attempt in range(1, run["run_attempt"] + 1):
        _write_json(out_dir / f"jobs/attempt-{attempt}.json", redact(fetch_jobs(api, ref, attempt)))
    _write_json(out_dir / "approvals.json", redact(api.get(f"{_run_path(ref)}/approvals")))
    for wf in workflow_refs(run) if include_workflows else []:
        target = out_dir / wf.out_path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(api.get_raw(f"repos/{wf.owner}/{wf.repo}/contents/{wf.path}?ref={wf.sha}"))
    _write_json(
        out_dir / "fixture.json",
        {
            "source": source_url,
            "run_id": run["id"],
            "run_status": run["status"],
            "run_conclusion": run["conclusion"],
            "captured_at": captured_at,
            "covers": covers,
            "redacted": True,
            "workflows_included": include_workflows,
        },
    )


def watch(
    api: Api,
    ref: RunRef,
    out_dir: pathlib.Path,
    *,
    interval: float,
    sleep: Callable[[float], None] = time.sleep,
) -> int:
    """Poll until the run completes, writing a jobs snapshot whenever it changes.

    Up to WATCH_RETRIES failed polls in a row are retried after `interval`, so
    one API blip doesn't lose the snapshots of a long run.
    """
    written = 0
    last = None
    failures = 0
    while True:
        try:
            run = api.get(_run_path(ref))
            doc = redact(fetch_jobs(api, ref, run["run_attempt"]))
        except GhError as err:
            failures += 1
            if failures > WATCH_RETRIES:
                raise
            print(f"warning: poll failed ({err}); retrying", file=sys.stderr)
            sleep(interval)
            continue
        failures = 0
        if doc != last:
            written += 1
            _write_json(out_dir / f"jobs/snapshots/{written:04d}.json", doc)
            last = doc
        if run["status"] == "completed":
            return written
        sleep(interval)


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(
        description="Capture a GitHub Actions run as a fixture (see the module docstring)."
    )
    parser.add_argument("run_url", help="https://github.com/{owner}/{repo}/actions/runs/{id}")
    parser.add_argument("--name", required=True, help="fixture directory name")
    parser.add_argument("--covers", default="", help="comma-separated shapes this fixture covers")
    parser.add_argument("--watch", action="store_true", help="snapshot the jobs list until the run completes")
    parser.add_argument("--interval", type=float, default=5, help="seconds between --watch polls")
    parser.add_argument("--out", default="crates/core/tests/fixtures", help="parent directory for fixtures")
    parser.add_argument("--force", action="store_true", help="replace an existing fixture directory")
    parser.add_argument(
        "--no-workflows",
        action="store_true",
        help="don't save the workflow files (when another fixture already has them at the same commit)",
    )
    args = parser.parse_args(argv)

    try:
        ref = parse_run_url(args.run_url)
    except ValueError as err:
        print(f"error: {err}", file=sys.stderr)
        return 2
    if not _SAFE_NAME.match(args.name):
        print(
            f"error: --name must be a single directory name (letters, digits, . _ -), got {args.name!r}",
            file=sys.stderr,
        )
        return 2
    out_dir = pathlib.Path(args.out) / args.name
    if out_dir.exists():
        if not args.force:
            print(f"error: {out_dir} already exists (use --force to replace it)", file=sys.stderr)
            return 2
        shutil.rmtree(out_dir)

    api = make_api()
    covers = [c.strip() for c in args.covers.split(",") if c.strip()]
    try:
        if args.watch:
            count = watch(api, ref, out_dir, interval=args.interval)
            print(f"wrote {count} snapshot(s)", file=sys.stderr)
        capture(
            api,
            ref,
            out_dir,
            source_url=args.run_url,
            covers=covers,
            include_workflows=not args.no_workflows,
            captured_at=datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        )
    except GhError as err:
        print(f"error: GitHub API call failed: {err}", file=sys.stderr)
        print(f"partial output left in {out_dir} (re-run with --force)", file=sys.stderr)
        return 1
    print(f"captured {out_dir}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
