"""Tests for scripts/capture-fixture.py.

Run with: python3 -I -m unittest discover -s scripts/tests -v
"""

import copy
import importlib.util
import pathlib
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


if __name__ == "__main__":
    unittest.main()
