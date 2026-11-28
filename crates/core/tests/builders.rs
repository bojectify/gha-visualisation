//! Tests for the test builders in `gha_core_testing`, checked against the
//! real captures in `tests/fixtures/`.

use std::collections::HashSet;

use gha_core::github::actions::{Conclusion, Job, JobsPage, Status};
use gha_core_testing::{job, mock_merge_job_names, pages, run, skipped_matrix_caller};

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
fn in_progress_job_has_no_conclusion() {
  let j = job("e2e").in_progress().build();
  assert_eq!(j.status, Status::InProgress);
  assert_eq!(j.conclusion, None);
  assert_eq!(j.completed_at, None);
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
  let j = skipped_matrix_caller("Test develop", "e2e (${{ matrix.brand }})");
  assert_eq!(j.name, "Test develop / e2e (${{ matrix.brand }})");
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
  assert_eq!(r.referenced_workflows[0].sha, "abc");
}
