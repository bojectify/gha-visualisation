//! Builders for the types in [`gha_core::github::actions`]. Defaults are copied
//! from the real mock pipeline capture (run 46156467562).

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

fn step(number: u32, name: &str, status: Status, conclusion: Option<Conclusion>) -> Step {
  let done = status == Status::Completed;
  Step {
    name: name.into(),
    number,
    status,
    conclusion,
    started_at: (status != Status::Pending).then(|| STARTED_AT.into()),
    completed_at: done.then(|| COMPLETED_AT.into()),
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
      id: NEXT_JOB_ID.fetch_add(1, Ordering::Relaxed),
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

  fn not_started(mut self, status: Status) -> Self {
    self.job.status = status;
    self.job.conclusion = None;
    self.job.started_at = None;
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

  /// Running: the "Run" step is in progress.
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
      step(3, "Complete job", Status::Pending, None),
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

  pub fn cancelled(self) -> Self {
    self.finished(Conclusion::Cancelled)
  }

  /// Skipped by an `if:` or a failed `needs:`: no steps, and it "starts" and
  /// "finishes" at the same moment.
  pub fn skipped(mut self) -> Self {
    self.job.status = Status::Completed;
    self.job.conclusion = Some(Conclusion::Skipped);
    self.job.started_at = Some(CREATED_AT.into());
    self.job.completed_at = Some(CREATED_AT.into());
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

  pub fn build(mut self) -> Job {
    self.job.html_url = Some(format!(
      "https://github.com/{REPO}/actions/runs/{}/job/{}",
      self.job.run_id, self.job.id
    ));
    self.job
  }
}

/// A Mock merge run, by default completed successfully on attempt 1.
pub fn run() -> RunBuilder {
  RunBuilder {
    run: WorkflowRun {
      id: 1,
      name: "Mock merge".into(),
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

  /// Adds a `referenced_workflows` entry. `path_at_ref` is
  /// `{owner}/{repo}/{file}@{ref}`, as GitHub writes it.
  pub fn referencing(mut self, path_at_ref: &str, sha: &str) -> Self {
    let git_ref = path_at_ref.rsplit_once('@').map(|(_, r)| r.to_string());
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

/// A matrix job (or a reusable-workflow caller with a matrix) skipped by its
/// `if:`. GitHub lists it **once**, not once per matrix value, and keeps the
/// `name:` template unexpanded, e.g. `Test develop / e2e (${{ matrix.brand }})`.
///
/// Seen in run 46156514849 (Mock merge with `skip=e2e,lighthouse`):
/// <https://github.com/bojectify/gha-visualisation/actions/runs/46156514849>
pub fn skipped_matrix_caller(prefix: &str, name_template: &str) -> Job {
  job(&format!("{prefix} / {name_template}"))
    .skipped()
    .build()
}
