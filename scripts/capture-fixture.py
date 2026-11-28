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
           [--out crates/core/tests/fixtures] [--force]

Exit status: 0 on success, 1 if a GitHub API call fails, 2 on a usage error
(bad URL, or the fixture directory exists and --force wasn't given).
"""

import copy
import re
from dataclasses import dataclass
from typing import Any

PLACEHOLDER_LOGIN = "mock-user"
PLACEHOLDER_EMAIL = "mock-user@example.invalid"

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
        for child in value.values():
            _redact_in_place(child)
    elif isinstance(value, list):
        for child in value:
            _redact_in_place(child)
