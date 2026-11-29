//! Contract tests: the typed GitHub Actions models must deserialize the real
//! responses captured from the mock pipeline (see docs/mock-pipeline.md). If
//! GitHub changes a field the core relies on, one of these fails and the fix
//! is in `gha_core::github::actions`.
//!
//! The captures were taken with `scripts/capture-fixture.py` from runs
//! 46156467562 (happy path) and 46156492446 (failed shard, then re-run).

use std::collections::{HashMap, HashSet};

use gha_core::github::actions::{Approval, Conclusion, JobsPage, Status, WorkflowRun};
use serde::de::DeserializeOwned;

fn load<T: DeserializeOwned>(path: &str) -> T {
  let full = format!("{}/tests/fixtures/{path}", env!("CARGO_MANIFEST_DIR"));
  let text = std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("reading {full}: {e}"));
  serde_json::from_str(&text).unwrap_or_else(|e| panic!("parsing {full}: {e}"))
}

#[test]
fn happy_path_run() {
  let run: WorkflowRun = load("merge-happy-path/run.json");
  assert_eq!(run.id, 46156467562);
  assert_eq!(run.status, Status::Completed);
  assert_eq!(run.conclusion, Some(Conclusion::Success));
  assert_eq!(run.run_attempt, 1);
  assert_eq!(run.event, "workflow_dispatch");
  assert!(run.display_title.starts_with("Mock merge "));
  assert_eq!(run.name, run.display_title, "a run's name is its run-name");
  assert_eq!(run.repository.full_name, "bojectify/gha-visualisation");
  assert_eq!(run.referenced_workflows.len(), 7);

  let shared: Vec<_> = run
    .referenced_workflows
    .iter()
    .filter_map(|r| r.location())
    .filter(|l| l.repo == "gha-mock-shared-workflows")
    .collect();
  assert_eq!(shared.len(), 1);
  assert_eq!(shared[0].owner, "bojectify");
  assert_eq!(shared[0].file, ".github/workflows/report.yml");
  assert_eq!(shared[0].uses_ref, "main");

  // `ref` is the calling run's ref for every entry; local reusable workflows
  // are pinned (after the `@`) to the run's own commit.
  for r in &run.referenced_workflows {
    assert_eq!(r.git_ref.as_deref(), Some("refs/heads/main"), "{}", r.path);
    let loc = r.location().unwrap();
    if loc.repo == "gha-visualisation" {
      assert_eq!(loc.uses_ref, run.head_sha, "{}", r.path);
    }
  }
}

#[test]
fn happy_path_jobs() {
  let page: JobsPage = load("merge-happy-path/jobs/attempt-1.json");
  assert_eq!(page.total_count, 116);
  assert_eq!(page.jobs.len(), 116);
  assert!(
    page
      .jobs
      .iter()
      .any(|j| j.name == "Test develop / lighthouse (aurora, mobile, slow 4G)")
  );
  // Skipped jobs have no steps; Plan and check-skip-labels have an extra
  // step that writes their outputs; every other mock job has 3.
  for j in &page.jobs {
    let expected = match (j.conclusion, j.name.as_str()) {
      (Some(Conclusion::Skipped), _) => 0,
      (_, "Plan" | "check-skip-labels") => 4,
      _ => 3,
    };
    assert_eq!(j.steps.len(), expected, "{}", j.name);
  }

  let skipped: Vec<_> = page
    .jobs
    .iter()
    .filter(|j| j.conclusion == Some(Conclusion::Skipped))
    .collect();
  assert_eq!(skipped.len(), 3);
  assert!(
    skipped
      .iter()
      .all(|j| j.name.ends_with(" / Automatic rollback"))
  );

  let smoke_aurora = page
    .jobs
    .iter()
    .filter(|j| j.name == "smoke (aurora)")
    .count();
  assert_eq!(smoke_aurora, 2, "preprod and prod smoke jobs share a name");
}

#[test]
fn happy_path_approvals() {
  let approvals: Vec<Approval> = load("merge-happy-path/approvals.json");
  assert_eq!(approvals.len(), 2);
  assert!(approvals.iter().all(|a| a.state == "approved"));
  let mut envs: Vec<Vec<&str>> = approvals.iter().map(|a| a.environment_names()).collect();
  envs.sort();
  assert_eq!(envs, vec![vec!["mock-preprod"], vec!["mock-prod"]]);
}

#[test]
fn rerun_attempts() {
  let run: WorkflowRun = load("merge-rerun/run.json");
  assert_eq!(run.run_attempt, 2);
  assert_eq!(run.conclusion, Some(Conclusion::Success));
  // A re-run keeps the run's created_at but moves run_started_at on.
  assert!(run.run_started_at.as_deref().unwrap() > run.created_at.as_str());

  let first: JobsPage = load("merge-rerun/jobs/attempt-1.json");
  assert_eq!(first.jobs.len(), 64);
  let failed: Vec<_> = first
    .jobs
    .iter()
    .filter(|j| j.conclusion == Some(Conclusion::Failure))
    .map(|j| j.name.as_str())
    .collect();
  assert_eq!(
    failed,
    vec!["Test develop / e2e (basalt) / e2e (basalt, 3/8)"]
  );

  // Jobs skipped because something they need failed: reusable-workflow
  // callers are listed once by the caller's name, and a skipped matrix job
  // once with its name template unexpanded (twice here: preprod and prod).
  let mut skipped: Vec<&str> = first
    .jobs
    .iter()
    .filter(|j| j.conclusion == Some(Conclusion::Skipped))
    .map(|j| j.name.as_str())
    .collect();
  skipped.sort();
  assert_eq!(
    skipped,
    [
      "Deploy preprod",
      "Deploy prod",
      "Deploy staging",
      "Monitor preprod",
      "Monitor prod",
      "Monitor staging",
      "Test staging",
      "smoke (${{ matrix.brand }})",
      "smoke (${{ matrix.brand }})",
    ]
  );

  // A re-run attempt lists every job again, each with a new id and the new
  // attempt number. Jobs that weren't re-run keep attempt 1's timestamps.
  let second: JobsPage = load("merge-rerun/jobs/attempt-2.json");
  assert_eq!(second.jobs.len(), 116);
  assert!(second.jobs.iter().all(|j| j.run_attempt == 2));
  let first_ids: HashSet<u64> = first.jobs.iter().map(|j| j.id).collect();
  assert!(second.jobs.iter().all(|j| !first_ids.contains(&j.id)));
  let first_started: HashMap<&str, &Option<String>> = first
    .jobs
    .iter()
    .map(|j| (j.name.as_str(), &j.started_at))
    .collect();
  let kept = second
    .jobs
    .iter()
    .filter(|j| first_started.get(j.name.as_str()) == Some(&&j.started_at))
    .count();
  assert_eq!(kept, 52);
}
