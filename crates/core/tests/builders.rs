//! Tests for the test builders in `gha_core_testing`, checked against the
//! real captures in `tests/fixtures/`.

use std::collections::HashSet;

use gha_core::github::actions::{Conclusion, Job, JobsPage, Status};
use gha_core_testing::{job, mock_merge_job_names, pages, rerun_copy, run, skipped_matrix_caller};

#[test]
fn job_defaults() {
  let j = job("lint").build();
  assert_eq!(j.name, "lint");
  assert_eq!(j.status, Status::Completed);
  assert_eq!(j.conclusion, Some(Conclusion::Success));
  assert_eq!(j.run_attempt, 1);
  let steps: Vec<&str> = j.steps.iter().map(|s| s.name.as_str()).collect();
  assert_eq!(steps, ["Set up job", "Run", "Complete job"]);
  assert!(
    j.html_url
      .as_deref()
      .unwrap()
      .ends_with(&format!("/job/{}", j.id))
  );
}

#[test]
fn failed_job_marks_run_step() {
  let j = job("e2e").failed().build();
  assert_eq!(j.conclusion, Some(Conclusion::Failure));
  assert_eq!(j.steps[1].conclusion, Some(Conclusion::Failure));
}

#[test]
fn in_progress_job_lists_only_steps_begun() {
  // Real running jobs list the steps begun so far; most often
  // [completed, in_progress] (190 of 243 snapshots of runs 46156467562 and
  // 46156526629).
  let j = job("e2e").in_progress().build();
  assert_eq!(j.status, Status::InProgress);
  assert_eq!(j.conclusion, None);
  assert!(j.started_at.is_some());
  assert_eq!(j.completed_at, None);
  let statuses: Vec<Status> = j.steps.iter().map(|s| s.status).collect();
  assert_eq!(statuses, [Status::Completed, Status::InProgress]);
  assert_eq!(j.steps[1].completed_at, None);
}

#[test]
fn queued_and_waiting_jobs_match_capture() {
  // Every queued (330) and waiting (9) job in the snapshots had
  // started_at == created_at and no steps.
  for (j, status) in [
    (job("x").queued().build(), Status::Queued),
    (job("x").waiting().build(), Status::Waiting),
  ] {
    assert_eq!(j.status, status);
    assert_eq!(j.conclusion, None);
    assert_eq!(j.started_at.as_deref(), Some(j.created_at.as_str()));
    assert_eq!(j.completed_at, None);
    assert!(j.steps.is_empty());
  }
}

#[test]
fn cancelled_job_matches_gate_cancel() {
  // All 16 cancelled jobs in run 46156526629 (cancelled at the preprod gate)
  // had no steps and started_at == created_at.
  let j = job("Deploy preprod / deploy (aurora) / apply")
    .cancelled()
    .build();
  assert_eq!(j.status, Status::Completed);
  assert_eq!(j.conclusion, Some(Conclusion::Cancelled));
  assert!(j.steps.is_empty());
  assert_eq!(j.started_at.as_deref(), Some(j.created_at.as_str()));
  assert!(j.completed_at.is_some());
}

#[test]
fn skipped_job_has_no_steps() {
  let j = job("Monitor staging / Automatic rollback")
    .skipped()
    .build();
  assert_eq!(j.conclusion, Some(Conclusion::Skipped));
  assert!(j.steps.is_empty());
  assert_eq!(j.started_at, j.completed_at);
}

#[test]
fn attempt_sets_run_attempt() {
  assert_eq!(job("unit").attempt(2).build().run_attempt, 2);
}

#[test]
fn ids_are_unique() {
  let ids: HashSet<u64> = (0..50).map(|_| job("x").build().id).collect();
  assert_eq!(ids.len(), 50);
}

#[test]
fn built_job_round_trips_through_json() {
  let j = job("Test develop / e2e (basalt) / e2e (basalt, 3/8)")
    .failed()
    .attempt(2)
    .build();
  let back: Job = serde_json::from_str(&serde_json::to_string(&j).unwrap()).unwrap();
  assert_eq!(back, j);
}

#[test]
fn pages_split_and_edge_cases() {
  let jobs = |n: usize| -> Vec<Job> { (0..n).map(|i| job(&format!("job {i}")).build()).collect() };
  let lengths = |p: &[JobsPage]| -> Vec<usize> { p.iter().map(|p| p.jobs.len()).collect() };

  let split = pages(&jobs(116), 100);
  assert_eq!(lengths(&split), [100, 16]);
  assert!(split.iter().all(|p| p.total_count == 116));

  assert_eq!(lengths(&pages(&jobs(100), 100)), [100]);

  let empty = pages(&[], 100);
  assert_eq!(lengths(&empty), [0]);
  assert_eq!(empty[0].total_count, 0);
}

#[test]
fn skipped_matrix_caller_keeps_literal_name() {
  let j = skipped_matrix_caller("smoke (${{ matrix.brand }})");
  assert_eq!(j.name, "smoke (${{ matrix.brand }})");
  assert_eq!(j.conclusion, Some(Conclusion::Skipped));
}

#[test]
fn mock_merge_names_match_real_capture() {
  let path = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/merge-happy-path/jobs/attempt-1.json"
  );
  let page: JobsPage = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
  let mut real: Vec<String> = page.jobs.into_iter().map(|j| j.name).collect();
  let mut built = mock_merge_job_names(&["aurora", "basalt", "cobalt"]);
  real.sort();
  built.sort();
  assert_eq!(built.len(), 116);
  assert_eq!(built, real);
}

#[test]
fn mock_merge_names_two_brands() {
  // checks 5 + 2 + 8, deploys 4 × 2 × 2, env tests 2 × (16 + 6 + 1),
  // monitors 6, smoke 4, report 2.
  assert_eq!(mock_merge_job_names(&["aurora", "cobalt"]).len(), 89);
}

#[test]
fn run_referencing_parses() {
  let r = run()
    .referencing(
      "bojectify/gha-mock-shared-workflows/.github/workflows/report.yml@main",
      "abc",
    )
    .build();
  let loc = r.referenced_workflows[0].location().unwrap();
  assert_eq!(loc.repo, "gha-mock-shared-workflows");
  assert_eq!(loc.uses_ref, "main");
  assert_eq!(r.referenced_workflows[0].sha, "abc");
  // GitHub's `ref` is the calling run's ref, not the one after the `@`.
  assert_eq!(
    r.referenced_workflows[0].git_ref.as_deref(),
    Some("refs/heads/main")
  );
}

#[test]
fn run_name_is_the_run_name() {
  // A run's `name` is its run-name (with the SHA), like `display_title`.
  let r = run().build();
  assert_eq!(r.name, r.display_title);
  assert!(r.name.starts_with("Mock merge "));
}

#[test]
fn run_id_sets_html_url() {
  let r = run().id(46156492446).build();
  assert_eq!(r.id, 46156492446);
  assert!(r.html_url.ends_with("/actions/runs/46156492446"));
}

#[test]
fn rerun_copy_keeps_timestamps_with_new_id() {
  let first = job("unit").build();
  let copy = rerun_copy(&first, 2);
  assert_ne!(copy.id, first.id);
  assert_eq!(copy.run_attempt, 2);
  assert_eq!(copy.name, first.name);
  assert_eq!(copy.started_at, first.started_at);
  assert_eq!(copy.completed_at, first.completed_at);
}

#[test]
fn built_rerun_has_the_captured_invariants() {
  // The same invariants tests/github_contract.rs checks on the real re-run.
  let first = [job("unit").build(), job("e2e").failed().build()];
  let second = [
    rerun_copy(&first[0], 2),
    job("e2e")
      .attempt(2)
      .times(
        "2026-11-28T14:52:17Z",
        "2026-11-28T14:52:19Z",
        "2026-11-28T14:52:30Z",
      )
      .build(),
  ];
  assert!(second.iter().all(|j| j.run_attempt == 2));
  assert!(second.iter().all(|j| first.iter().all(|f| f.id != j.id)));
  let kept = second
    .iter()
    .filter(|j| {
      first
        .iter()
        .any(|f| f.name == j.name && f.started_at == j.started_at)
    })
    .count();
  assert_eq!(kept, 1);
}
