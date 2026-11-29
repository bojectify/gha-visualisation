//! Builders for the types in [`gha_core::github::actions`]. Defaults and
//! state shapes are copied from the real mock pipeline runs: the happy path
//! (46156467562) and the `--watch` snapshots of it and of the gate-cancelled
//! run (46156526629).

use std::sync::atomic::{AtomicU64, Ordering};

use gha_core::github::actions::{
  Approval, Conclusion, EnvironmentRef, Job, JobsPage, ReferencedWorkflow, Repository, Status,
  Step, WorkflowRun,
};

const REPO: &str = "bojectify/gha-visualisation";
const HEAD_SHA: &str = "601cb91858f0ca62551b695e9744f5cdc635fc51";
const CREATED_AT: &str = "2026-11-28T14:47:34Z";
const STARTED_AT: &str = "2026-11-28T14:47:36Z";
const COMPLETED_AT: &str = "2026-11-28T14:47:42Z";

static NEXT_JOB_ID: AtomicU64 = AtomicU64::new(1000);

fn next_job_id() -> u64 {
  NEXT_JOB_ID.fetch_add(1, Ordering::Relaxed)
}

fn job_url(run_id: u64, job_id: u64) -> String {
  format!("https://github.com/{REPO}/actions/runs/{run_id}/job/{job_id}")
}

fn step(number: u32, name: &str, status: Status, conclusion: Option<Conclusion>) -> Step {
  Step {
    name: name.into(),
    number,
    status,
    conclusion,
    started_at: Some(STARTED_AT.into()),
    completed_at: (status == Status::Completed).then(|| COMPLETED_AT.into()),
  }
}

/// The three steps every mock job has, with the middle one ("Run") ending in
/// `run_conclusion`.
fn finished_steps(run_conclusion: Conclusion) -> Vec<Step> {
  vec![
    step(
      1,
      "Set up job",
      Status::Completed,
      Some(Conclusion::Success),
    ),
    step(2, "Run", Status::Completed, Some(run_conclusion)),
    step(
      3,
      "Complete job",
      Status::Completed,
      Some(Conclusion::Success),
    ),
  ]
}

/// A job named `name`, by default completed successfully on attempt 1.
pub fn job(name: &str) -> JobBuilder {
  JobBuilder {
    job: Job {
      id: next_job_id(),
      run_id: 1,
      run_attempt: 1,
      name: name.into(),
      workflow_name: Some(format!("Mock merge {HEAD_SHA}")),
      head_sha: HEAD_SHA.into(),
      status: Status::Completed,
      conclusion: Some(Conclusion::Success),
      created_at: CREATED_AT.into(),
      started_at: Some(STARTED_AT.into()),
      completed_at: Some(COMPLETED_AT.into()),
      html_url: None,
      steps: finished_steps(Conclusion::Success),
    },
  }
}

/// Builds a [`Job`]; see [`job`].
#[derive(Debug, Clone)]
pub struct JobBuilder {
  job: Job,
}

impl JobBuilder {
  fn finished(mut self, conclusion: Conclusion) -> Self {
    self.job.status = Status::Completed;
    self.job.conclusion = Some(conclusion);
    self.job.started_at = Some(STARTED_AT.into());
    self.job.completed_at = Some(COMPLETED_AT.into());
    self.job.steps = finished_steps(conclusion);
    self
  }

  /// Not running yet. GitHub still sets `started_at` (to `created_at`) and
  /// lists no steps: every queued (330) and waiting (9) job in the snapshots
  /// looked like this.
  fn not_started(mut self, status: Status) -> Self {
    self.job.status = status;
    self.job.conclusion = None;
    self.job.started_at = Some(self.job.created_at.clone());
    self.job.completed_at = None;
    self.job.steps = Vec::new();
    self
  }

  /// Waiting for a runner.
  pub fn queued(self) -> Self {
    self.not_started(Status::Queued)
  }

  /// Paused at an environment approval gate.
  pub fn waiting(self) -> Self {
    self.not_started(Status::Waiting)
  }

  /// Running: "Set up job" done and "Run" in progress. GitHub lists only the
  /// steps begun so far; this was the most common running shape (190 of 243)
  /// in the snapshots.
  pub fn in_progress(mut self) -> Self {
    self.job.status = Status::InProgress;
    self.job.conclusion = None;
    self.job.started_at = Some(STARTED_AT.into());
    self.job.completed_at = None;
    self.job.steps = vec![
      step(
        1,
        "Set up job",
        Status::Completed,
        Some(Conclusion::Success),
      ),
      step(2, "Run", Status::InProgress, None),
    ];
    self
  }

  pub fn succeeded(self) -> Self {
    self.finished(Conclusion::Success)
  }

  /// Failed in its "Run" step.
  pub fn failed(self) -> Self {
    self.finished(Conclusion::Failure)
  }

  /// Cancelled before it started, e.g. while waiting at an approval gate: no
  /// steps, and `started_at` equals `created_at`. All 16 cancelled jobs of run
  /// 46156526629 looked like this. (No mid-step cancel has been captured.)
  pub fn cancelled(mut self) -> Self {
    self.job.status = Status::Completed;
    self.job.conclusion = Some(Conclusion::Cancelled);
    self.job.started_at = Some(self.job.created_at.clone());
    self.job.completed_at = Some(COMPLETED_AT.into());
    self.job.steps = Vec::new();
    self
  }

  /// Skipped by an `if:` or a failed `needs:`: no steps, and it "starts" and
  /// "finishes" at the same moment.
  pub fn skipped(mut self) -> Self {
    self.job.status = Status::Completed;
    self.job.conclusion = Some(Conclusion::Skipped);
    self.job.started_at = Some(self.job.created_at.clone());
    self.job.completed_at = Some(self.job.created_at.clone());
    self.job.steps = Vec::new();
    self
  }

  pub fn attempt(mut self, n: u32) -> Self {
    self.job.run_attempt = n;
    self
  }

  pub fn run_id(mut self, id: u64) -> Self {
    self.job.run_id = id;
    self
  }

  pub fn id(mut self, id: u64) -> Self {
    self.job.id = id;
    self
  }

  /// Sets `created_at`, `started_at` and `completed_at` (ISO 8601), e.g. for
  /// a job that ran again in a later attempt. Call it after any state method.
  pub fn times(mut self, created_at: &str, started_at: &str, completed_at: &str) -> Self {
    self.job.created_at = created_at.into();
    self.job.started_at = Some(started_at.into());
    self.job.completed_at = Some(completed_at.into());
    self
  }

  pub fn build(mut self) -> Job {
    self.job.html_url = Some(job_url(self.job.run_id, self.job.id));
    self.job
  }
}

/// A Mock merge run, by default completed successfully on attempt 1.
pub fn run() -> RunBuilder {
  RunBuilder {
    run: WorkflowRun {
      id: 1,
      // A run's `name` is its run-name, the same as `display_title`.
      name: format!("Mock merge {HEAD_SHA}"),
      display_title: format!("Mock merge {HEAD_SHA}"),
      event: "workflow_dispatch".into(),
      status: Status::Completed,
      conclusion: Some(Conclusion::Success),
      head_sha: HEAD_SHA.into(),
      head_branch: Some("main".into()),
      path: ".github/workflows/mock-merge.yml".into(),
      run_attempt: 1,
      run_number: 1,
      created_at: CREATED_AT.into(),
      run_started_at: Some(CREATED_AT.into()),
      updated_at: COMPLETED_AT.into(),
      html_url: format!("https://github.com/{REPO}/actions/runs/1"),
      referenced_workflows: Vec::new(),
      repository: Repository {
        full_name: REPO.into(),
      },
    },
  }
}

/// Builds a [`WorkflowRun`]; see [`run`].
#[derive(Debug, Clone)]
pub struct RunBuilder {
  run: WorkflowRun,
}

impl RunBuilder {
  pub fn id(mut self, id: u64) -> Self {
    self.run.id = id;
    self.run.html_url = format!("https://github.com/{REPO}/actions/runs/{id}");
    self
  }

  pub fn attempt(mut self, n: u32) -> Self {
    self.run.run_attempt = n;
    self
  }

  pub fn in_progress(mut self) -> Self {
    self.run.status = Status::InProgress;
    self.run.conclusion = None;
    self
  }

  pub fn failed(mut self) -> Self {
    self.run.status = Status::Completed;
    self.run.conclusion = Some(Conclusion::Failure);
    self
  }

  /// Sets the workflow file the run executed, e.g. `.github/workflows/mock-rollback.yml`.
  pub fn path(mut self, path: &str) -> Self {
    self.run.path = path.into();
    self
  }

  /// Adds a `referenced_workflows` entry. `path_at_ref` is
  /// `{owner}/{repo}/{file}@{ref}`, as GitHub writes it. Its `ref` is the
  /// run's own branch (`refs/heads/main`), as in the real capture.
  pub fn referencing(mut self, path_at_ref: &str, sha: &str) -> Self {
    let branch = self.run.head_branch.as_deref().unwrap_or("main");
    let git_ref = Some(format!("refs/heads/{branch}"));
    self.run.referenced_workflows.push(ReferencedWorkflow {
      path: path_at_ref.into(),
      sha: sha.into(),
      git_ref,
    });
    self
  }

  pub fn build(self) -> WorkflowRun {
    self.run
  }
}

/// An approval of `environment`.
pub fn approval(environment: &str) -> Approval {
  Approval {
    state: "approved".into(),
    comment: String::new(),
    environments: vec![EnvironmentRef {
      name: environment.into(),
    }],
  }
}

/// Splits `jobs` into pages the way the jobs API does: every page carries the
/// total count, and there's always at least one page (empty if no jobs).
pub fn pages(jobs: &[Job], per_page: usize) -> Vec<JobsPage> {
  let total_count = jobs.len() as u64;
  if jobs.is_empty() {
    return vec![JobsPage {
      total_count,
      jobs: Vec::new(),
    }];
  }
  jobs
    .chunks(per_page)
    .map(|chunk| JobsPage {
      total_count,
      jobs: chunk.to_vec(),
    })
    .collect()
}

/// A matrix job (or a reusable-workflow caller with a matrix) that was
/// skipped. GitHub lists it **once**, not once per matrix value, and keeps the
/// `name:` template unexpanded, e.g. `smoke (${{ matrix.brand }})` or
/// `Test develop / e2e (${{ matrix.brand }})`.
///
/// In the kept capture `merge-rerun` (attempt 1 of run 46156492446),
/// `smoke (${{ matrix.brand }})` appears twice (preprod and prod); see
/// `crates/core/tests/github_contract.rs`. Also seen with
/// `skip=e2e,lighthouse` in run 46156514849.
pub fn skipped_matrix_caller(name_template: &str) -> Job {
  job(name_template).skipped().build()
}

/// `job` as listed in a later attempt when it wasn't re-run: a new id and the
/// new attempt number, but the original timestamps and result. A re-run
/// attempt lists every job again; checked against run 46156492446 in
/// `crates/core/tests/github_contract.rs`.
pub fn rerun_copy(job: &Job, attempt: u32) -> Job {
  let id = next_job_id();
  Job {
    id,
    run_attempt: attempt,
    html_url: Some(job_url(job.run_id, id)),
    ..job.clone()
  }
}
