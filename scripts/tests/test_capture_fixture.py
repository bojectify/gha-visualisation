"""Tests for scripts/capture-fixture.py.

Run with: python3 -I -m unittest discover -s scripts/tests -v
"""

import copy
import importlib.util
import json
import pathlib
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).resolve().parent.parent / "capture-fixture.py"


def load_script():
    spec = importlib.util.spec_from_file_location("capture_fixture", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


cf = load_script()


class ParseRunUrlTest(unittest.TestCase):
    def test_parse_run_url_plain(self):
        ref = cf.parse_run_url("https://github.com/bojectify/gha-visualisation/actions/runs/123")
        self.assertEqual(ref, cf.RunRef("bojectify", "gha-visualisation", 123))

    def test_parse_run_url_attempt_suffix(self):
        ref = cf.parse_run_url(
            "https://github.com/bojectify/gha-visualisation/actions/runs/123/attempts/2"
        )
        self.assertEqual(ref, cf.RunRef("bojectify", "gha-visualisation", 123))

    def test_parse_run_url_job_suffix_and_query(self):
        ref = cf.parse_run_url(
            "https://github.com/bojectify/gha-visualisation/actions/runs/123/job/456?pr=7"
        )
        self.assertEqual(ref, cf.RunRef("bojectify", "gha-visualisation", 123))

    def test_parse_run_url_rejects(self):
        for bad in ("https://github.com/bojectify/gha-visualisation/pull/5", "123"):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                cf.parse_run_url(bad)


def run_with_refs(*referenced):
    return {
        "repository": {"full_name": "bojectify/gha-visualisation"},
        "path": ".github/workflows/mock-merge.yml",
        "head_sha": "aaa",
        "referenced_workflows": list(referenced),
    }


DEPLOY_REF = {
    "path": "bojectify/gha-visualisation/.github/workflows/mock-_deploy.yml@refs/heads/x",
    "sha": "aaa",
    "ref": "refs/heads/x",
}
REPORT_REF = {
    "path": "bojectify/gha-mock-shared-workflows/.github/workflows/report.yml@main",
    "sha": "bbb",
}


class WorkflowRefsTest(unittest.TestCase):
    def test_workflow_refs_entry_first_then_referenced(self):
        refs = cf.workflow_refs(run_with_refs(DEPLOY_REF, REPORT_REF))
        self.assertEqual(
            refs,
            [
                cf.WorkflowRef(
                    "bojectify", "gha-visualisation", ".github/workflows/mock-merge.yml", "aaa"
                ),
                cf.WorkflowRef(
                    "bojectify", "gha-visualisation", ".github/workflows/mock-_deploy.yml", "aaa"
                ),
                cf.WorkflowRef(
                    "bojectify", "gha-mock-shared-workflows", ".github/workflows/report.yml", "bbb"
                ),
            ],
        )

    def test_workflow_refs_strips_ref_suffix_from_entry_path(self):
        run = run_with_refs()
        run["path"] = ".github/workflows/mock-merge.yml@refs/heads/main"
        refs = cf.workflow_refs(run)
        self.assertEqual(refs[0].path, ".github/workflows/mock-merge.yml")

    def test_workflow_refs_dedupes(self):
        refs = cf.workflow_refs(run_with_refs(DEPLOY_REF, DEPLOY_REF))
        self.assertEqual(len(refs), 2)

    def test_out_path(self):
        ref = cf.WorkflowRef(
            "bojectify", "gha-mock-shared-workflows", ".github/workflows/report.yml", "bbb"
        )
        self.assertEqual(
            ref.out_path, "workflows/bojectify/gha-mock-shared-workflows/.github/workflows/report.yml"
        )


def user(login="someone", id_=42):
    return {
        "login": login,
        "id": id_,
        "node_id": "U_x",
        "type": "User",
        "avatar_url": "https://avatars.example/u/42",
        "html_url": "https://github.com/someone",
        "site_admin": False,
    }


class RedactTest(unittest.TestCase):
    def test_redact_user(self):
        out = cf.redact(user())
        self.assertEqual(out["login"], "mock-user")
        self.assertEqual(out["id"], 0)
        self.assertEqual(out["node_id"], "MOCK_USER")
        self.assertEqual(out["avatar_url"], "")
        self.assertEqual(out["html_url"], "")
        self.assertEqual(out["type"], "User")
        self.assertIs(out["site_admin"], False)

    def test_redact_nested_and_git_identity(self):
        run = {
            "actor": user(),
            "triggering_actor": user("other", 7),
            "head_commit": {
                "id": "aaa",
                "author": {"name": "Some One", "email": "a@b.c"},
                "committer": {"name": "GitHub", "email": "noreply@github.com"},
            },
            "jobs": [{"steps": [{"name": "Run"}]}],
        }
        original = copy.deepcopy(run)
        out = cf.redact(run)
        self.assertEqual(out["actor"]["login"], "mock-user")
        self.assertEqual(out["triggering_actor"]["login"], "mock-user")
        self.assertEqual(out["triggering_actor"]["id"], 0)
        self.assertEqual(
            out["head_commit"]["author"], {"name": "mock-user", "email": "mock-user@example.invalid"}
        )
        self.assertEqual(out["head_commit"]["committer"]["email"], "mock-user@example.invalid")
        self.assertEqual(out["head_commit"]["id"], "aaa")
        self.assertEqual(out["jobs"], [{"steps": [{"name": "Run"}]}])
        self.assertEqual(run, original, "input must not be mutated")

    def test_redact_keeps_org_and_bot(self):
        org = {"login": "bojectify", "id": 99, "type": "Organization", "html_url": "https://github.com/bojectify"}
        bot = {"login": "github-actions[bot]", "id": 41898282, "type": "Bot"}
        out = cf.redact({"repository": {"owner": org}, "bot": bot})
        self.assertEqual(out["repository"]["owner"], org)
        self.assertEqual(out["bot"], bot)


class Seq:
    """A response that changes on each call: returns the items in order, then repeats the last."""

    def __init__(self, *items):
        self.items = list(items)

    def next(self):
        return self.items.pop(0) if len(self.items) > 1 else self.items[0]


class FakeApi:
    """Answers from a dict of path -> response; a missing path raises GhError."""

    def __init__(self, responses):
        self.responses = responses
        self.calls = []

    def _answer(self, kind, path):
        self.calls.append((kind, path))
        if path not in self.responses:
            raise cf.GhError(f"HTTP 404: {path}")
        value = self.responses[path]
        value = value.next() if isinstance(value, Seq) else value
        if isinstance(value, Exception):
            raise value
        return value

    def get(self, path):
        return self._answer("get", path)

    def get_pages(self, path):
        return self._answer("pages", path)

    def get_raw(self, path):
        return self._answer("raw", path)


REPO = "repos/bojectify/gha-visualisation"
RUN_PATH = f"{REPO}/actions/runs/123"
REF = cf.RunRef("bojectify", "gha-visualisation", 123)


def jobs_path(attempt):
    return f"{RUN_PATH}/attempts/{attempt}/jobs?per_page=100"


def job(i, status="completed"):
    return {"id": i, "name": f"job {i}", "status": status, "conclusion": None, "steps": []}


def fake_run(status="completed", attempt=1):
    run = run_with_refs(REPORT_REF)
    run.update(
        {
            "id": 123,
            "status": status,
            "conclusion": "success" if status == "completed" else None,
            "run_attempt": attempt,
            "actor": user(),
        }
    )
    return run


def full_responses(run):
    responses = {
        RUN_PATH: run,
        f"{RUN_PATH}/approvals": [{"state": "approved", "user": user(), "environments": [{"name": "mock-prod"}]}],
        f"{REPO}/contents/.github/workflows/mock-merge.yml?ref=aaa": b"name: Mock merge\n",
        "repos/bojectify/gha-mock-shared-workflows/contents/.github/workflows/report.yml?ref=bbb": b"name: Report\n",
    }
    for n in range(1, run["run_attempt"] + 1):
        responses[jobs_path(n)] = [{"total_count": 1, "jobs": [job(n)]}]
    return responses


def read_json(path):
    return json.loads(path.read_text())


class FetchJobsTest(unittest.TestCase):
    def test_fetch_jobs_merges_pages(self):
        page1 = {"total_count": 116, "jobs": [job(i) for i in range(100)]}
        page2 = {"total_count": 116, "jobs": [job(i) for i in range(100, 116)]}
        api = FakeApi({jobs_path(1): [page1, page2]})
        doc = cf.fetch_jobs(api, REF, 1)
        self.assertEqual(doc["total_count"], 116)
        self.assertEqual(len(doc["jobs"]), 116)
        self.assertEqual([j["id"] for j in doc["jobs"]], list(range(116)))


class CaptureTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.out = pathlib.Path(self.tmp.name) / "fx"

    def tearDown(self):
        self.tmp.cleanup()

    def capture(self, run):
        cf.capture(
            FakeApi(full_responses(run)),
            REF,
            self.out,
            source_url="https://github.com/bojectify/gha-visualisation/actions/runs/123",
            covers=["approval gate"],
            captured_at="2026-11-28T12:00:00Z",
        )

    def test_capture_writes_expected_tree(self):
        self.capture(fake_run(attempt=2))
        for rel in ("run.json", "jobs/attempt-1.json", "jobs/attempt-2.json", "approvals.json", "fixture.json"):
            self.assertTrue((self.out / rel).is_file(), rel)
        self.assertEqual(
            (self.out / "workflows/bojectify/gha-visualisation/.github/workflows/mock-merge.yml").read_bytes(),
            b"name: Mock merge\n",
        )
        self.assertEqual(
            (self.out / "workflows/bojectify/gha-mock-shared-workflows/.github/workflows/report.yml").read_bytes(),
            b"name: Report\n",
        )
        self.assertEqual(read_json(self.out / "jobs/attempt-2.json")["jobs"][0]["id"], 2)
        self.assertEqual(read_json(self.out / "approvals.json")[0]["user"]["login"], "mock-user")
        self.assertEqual(read_json(self.out / "run.json")["actor"]["login"], "mock-user")
        fixture = read_json(self.out / "fixture.json")
        self.assertIs(fixture["redacted"], True)
        self.assertEqual(fixture["covers"], ["approval gate"])
        self.assertEqual(fixture["run_id"], 123)
        self.assertTrue((self.out / "run.json").read_text().endswith("}\n"))

    def test_capture_no_workflows_skips_files(self):
        api = FakeApi(full_responses(fake_run()))
        cf.capture(
            api,
            REF,
            self.out,
            source_url="https://github.com/bojectify/gha-visualisation/actions/runs/123",
            covers=[],
            captured_at="2026-11-28T12:00:00Z",
            include_workflows=False,
        )
        self.assertFalse((self.out / "workflows").exists())
        self.assertEqual([c for c in api.calls if c[0] == "raw"], [])
        self.assertIs(read_json(self.out / "fixture.json")["workflows_included"], False)
        self.assertTrue((self.out / "run.json").is_file())

    def test_capture_in_progress_records_status(self):
        self.capture(fake_run(status="in_progress"))
        self.assertEqual(read_json(self.out / "fixture.json")["run_status"], "in_progress")


class WatchTest(unittest.TestCase):
    def test_watch_writes_only_on_change(self):
        doc_a = {"total_count": 1, "jobs": [job(1, "queued")]}
        doc_b = {"total_count": 2, "jobs": [job(1), job(2)]}
        api = FakeApi(
            {
                RUN_PATH: Seq(fake_run("in_progress"), fake_run("in_progress"), fake_run("in_progress"), fake_run()),
                jobs_path(1): Seq([doc_a], [doc_a], [doc_b], [doc_b]),
            }
        )
        sleeps = []
        with tempfile.TemporaryDirectory() as tmp:
            out = pathlib.Path(tmp)
            written = cf.watch(api, REF, out, interval=5, sleep=sleeps.append)
            snapshots = sorted((out / "jobs/snapshots").iterdir())
            self.assertEqual(written, 2)
            self.assertEqual([p.name for p in snapshots], ["0001.json", "0002.json"])
            self.assertEqual(read_json(snapshots[0]), doc_a)
            self.assertEqual(read_json(snapshots[1]), doc_b)
        self.assertEqual(sleeps, [5, 5, 5])


class WatchRetryTest(unittest.TestCase):
    def test_watch_retries_transient_api_error(self):
        doc = {"total_count": 1, "jobs": [job(1)]}
        api = FakeApi({RUN_PATH: Seq(cf.GhError("HTTP 502"), fake_run()), jobs_path(1): [doc]})
        sleeps = []
        with tempfile.TemporaryDirectory() as tmp:
            written = cf.watch(api, REF, pathlib.Path(tmp), interval=5, sleep=sleeps.append)
        self.assertEqual(written, 1)
        self.assertEqual(len(sleeps), 1)

    def test_watch_gives_up_after_repeated_errors(self):
        api = FakeApi({RUN_PATH: cf.GhError("HTTP 502")})
        sleeps = []
        with tempfile.TemporaryDirectory() as tmp, self.assertRaises(cf.GhError):
            cf.watch(api, REF, pathlib.Path(tmp), interval=5, sleep=sleeps.append)
        self.assertEqual(len(sleeps), cf.WATCH_RETRIES)


class RedactTrailersTest(unittest.TestCase):
    def test_redact_commit_message_trailers(self):
        message = (
            "Fix the thing\n\nBody mentions nobody.\n\n"
            "Co-authored-by: Real Name <real@example.com>\n"
            "Signed-off-by: A B <a@b.c>"
        )
        out = cf.redact({"head_commit": {"message": message}})
        self.assertEqual(
            out["head_commit"]["message"],
            "Fix the thing\n\nBody mentions nobody.\n\n"
            "Co-authored-by: mock-user <mock-user@example.invalid>\n"
            "Signed-off-by: mock-user <mock-user@example.invalid>",
        )


class MainTest(unittest.TestCase):
    URL = "https://github.com/bojectify/gha-visualisation/actions/runs/123"

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)
        self.saved_make_api = cf.make_api
        self.fake = FakeApi(full_responses(fake_run()))
        cf.make_api = lambda: self.fake

    def tearDown(self):
        cf.make_api = self.saved_make_api
        self.tmp.cleanup()

    def test_main_refuses_existing_dir(self):
        existing = self.root / "fx"
        existing.mkdir()
        (existing / "old.json").write_text("{}")
        self.assertEqual(cf.main([self.URL, "--name", "fx", "--out", str(self.root)]), 2)
        self.assertEqual([p.name for p in existing.iterdir()], ["old.json"])
        self.assertEqual(self.fake.calls, [])

    def test_main_force_replaces_existing_dir(self):
        existing = self.root / "fx"
        existing.mkdir()
        (existing / "old.json").write_text("{}")
        self.assertEqual(cf.main([self.URL, "--name", "fx", "--out", str(self.root), "--force"]), 0)
        self.assertFalse((existing / "old.json").exists())
        self.assertTrue((existing / "run.json").is_file())

    def test_main_rejects_unsafe_names(self):
        keep = self.root / "keep.json"
        keep.write_text("{}")
        for name in ("", ".", "..", "a/b", str(self.root)):
            with self.subTest(name=name):
                self.assertEqual(
                    cf.main([self.URL, "--name", name, "--out", str(self.root), "--force"]), 2
                )
                self.assertTrue(keep.exists())
        self.assertEqual(self.fake.calls, [])

    def test_main_no_workflows_flag(self):
        self.assertEqual(
            cf.main([self.URL, "--name", "fx", "--out", str(self.root), "--no-workflows"]), 0
        )
        self.assertFalse((self.root / "fx" / "workflows").exists())

    def test_main_bad_url_returns_2(self):
        self.assertEqual(cf.main(["https://example.com/x", "--name", "fx", "--out", str(self.root)]), 2)

    def test_main_api_error_returns_1(self):
        del self.fake.responses[f"{RUN_PATH}/approvals"]
        self.assertEqual(cf.main([self.URL, "--name", "fx", "--out", str(self.root)]), 1)


if __name__ == "__main__":
    unittest.main()
