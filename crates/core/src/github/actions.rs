//! Typed GitHub Actions REST responses.
//!
//! Each type mirrors only the fields the core reads. Unknown fields are
//! ignored, so GitHub adding a field breaks nothing. Removing, renaming or
//! retyping a field we use fails `tests/github_contract.rs`, which
//! deserializes real responses captured from the mock pipeline.
//!
//! Timestamps are ISO 8601 strings for now; they're parsed where durations are
//! calculated (timeline work).

use serde::{Deserialize, Serialize};

/// `status` of a run, job or step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
  Queued,
  InProgress,
  Completed,
  Waiting,
  Requested,
  Pending,
  /// A value GitHub added after these types were written.
  #[serde(other)]
  Unknown,
}

/// `conclusion` of a finished run, job or step (`null` until it finishes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Conclusion {
  Success,
  Failure,
  Cancelled,
  Skipped,
  Neutral,
  TimedOut,
  ActionRequired,
  Stale,
  StartupFailure,
  /// A value GitHub added after these types were written.
  #[serde(other)]
  Unknown,
}

/// The `repository` object on a run (only the name is used).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Repository {
  pub full_name: String,
}

/// One entry of a run's `referenced_workflows`: a reusable workflow the run
/// called, local or in another repo, pinned to the commit that ran.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReferencedWorkflow {
  /// `{owner}/{repo}/{file}@{ref}`, e.g.
  /// `bojectify/gha-mock-shared-workflows/.github/workflows/report.yml@main`.
  pub path: String,
  pub sha: String,
  /// GitHub's `ref`: the ref of the run that made the call (e.g.
  /// `refs/heads/main`), **not** the ref written after the `@` in `uses:`
  /// (that's [`WorkflowLocation::uses_ref`]).
  #[serde(rename = "ref", default)]
  pub git_ref: Option<String>,
}

/// A referenced workflow's `path`, split into its parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowLocation {
  pub owner: String,
  pub repo: String,
  pub file: String,
  /// The ref after the `@` in `path`: what `uses:` pinned (a branch, tag or
  /// SHA). Local reusable workflows are pinned to the run's own commit.
  pub uses_ref: String,
}

impl ReferencedWorkflow {
  /// Splits `path` at the first `@` after `.yml`/`.yaml` (a ref may contain
  /// `/` and `@`, e.g. `dependabot/npm_and_yarn/@types/node-20`), then the
  /// location into owner, repo and file. `None` if any part is missing or
  /// empty.
  pub fn location(&self) -> Option<WorkflowLocation> {
    let split = [".yml@", ".yaml@"]
      .iter()
      .filter_map(|ext| self.path.find(ext).map(|i| i + ext.len() - 1))
      .min()?;
    let (location, uses_ref) = (&self.path[..split], &self.path[split + 1..]);
    let mut parts = location.splitn(3, '/');
    let (owner, repo, file) = (parts.next()?, parts.next()?, parts.next()?);
    if [owner, repo, file, uses_ref].iter().any(|s| s.is_empty()) {
      return None;
    }
    Some(WorkflowLocation {
      owner: owner.into(),
      repo: repo.into(),
      file: file.into(),
      uses_ref: uses_ref.into(),
    })
  }
}

/// `GET /repos/{owner}/{repo}/actions/runs/{run_id}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkflowRun {
  pub id: u64,
  pub name: String,
  pub display_title: String,
  pub event: String,
  pub status: Status,
  pub conclusion: Option<Conclusion>,
  pub head_sha: String,
  pub head_branch: Option<String>,
  pub path: String,
  pub run_attempt: u32,
  pub run_number: u64,
  pub created_at: String,
  pub run_started_at: Option<String>,
  pub updated_at: String,
  pub html_url: String,
  #[serde(default)]
  pub referenced_workflows: Vec<ReferencedWorkflow>,
  pub repository: Repository,
}

/// One step of a job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
  pub name: String,
  pub number: u32,
  pub status: Status,
  pub conclusion: Option<Conclusion>,
  pub started_at: Option<String>,
  pub completed_at: Option<String>,
}

/// One job, as listed by `GET …/runs/{run_id}/attempts/{n}/jobs`.
///
/// Jobs in reusable workflows are named `caller / inner`, and matrix jobs
/// carry their matrix values, e.g. `Test develop / e2e (basalt) / e2e (basalt, 3/8)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Job {
  pub id: u64,
  pub run_id: u64,
  pub run_attempt: u32,
  pub name: String,
  /// The run's name (its `run-name`), not the workflow file's `name:`.
  pub workflow_name: Option<String>,
  pub head_sha: String,
  pub status: Status,
  pub conclusion: Option<Conclusion>,
  pub created_at: String,
  pub started_at: Option<String>,
  pub completed_at: Option<String>,
  pub html_url: Option<String>,
  #[serde(default)]
  pub steps: Vec<Step>,
}

/// One page of `GET …/runs/{run_id}/attempts/{n}/jobs?per_page=100`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobsPage {
  /// Jobs in the whole attempt, not just this page.
  pub total_count: u64,
  pub jobs: Vec<Job>,
}

/// An environment named in an approval.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EnvironmentRef {
  pub name: String,
}

/// One entry of `GET …/runs/{run_id}/approvals`. Who approved is left out on
/// purpose: the app doesn't show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Approval {
  pub state: String,
  #[serde(default)]
  pub comment: String,
  /// One entry per job released, so the same environment can repeat.
  pub environments: Vec<EnvironmentRef>,
}

impl Approval {
  /// The environment names, without repeats, in first-seen order.
  pub fn environment_names(&self) -> Vec<&str> {
    let mut names: Vec<&str> = Vec::new();
    for env in &self.environments {
      if !names.contains(&env.name.as_str()) {
        names.push(&env.name);
      }
    }
    names
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn unknown_status_and_conclusion_deserialize_to_unknown() {
    assert_eq!(
      serde_json::from_str::<Status>("\"expected\"").unwrap(),
      Status::Unknown
    );
    assert_eq!(
      serde_json::from_str::<Conclusion>("\"brand_new\"").unwrap(),
      Conclusion::Unknown
    );
  }

  #[test]
  fn known_values_use_snake_case() {
    assert_eq!(
      serde_json::from_str::<Status>("\"in_progress\"").unwrap(),
      Status::InProgress
    );
    assert_eq!(
      serde_json::from_str::<Conclusion>("\"startup_failure\"").unwrap(),
      Conclusion::StartupFailure
    );
    assert_eq!(
      serde_json::to_string(&Status::InProgress).unwrap(),
      "\"in_progress\""
    );
  }

  fn location(path: &str) -> Option<WorkflowLocation> {
    ReferencedWorkflow {
      path: path.into(),
      sha: "abc".into(),
      git_ref: None,
    }
    .location()
  }

  #[test]
  fn location_local_and_cross_repo() {
    let local =
      location("bojectify/gha-visualisation/.github/workflows/mock-_e2e.yml@601cb91").unwrap();
    assert_eq!(
      local,
      WorkflowLocation {
        owner: "bojectify".into(),
        repo: "gha-visualisation".into(),
        file: ".github/workflows/mock-_e2e.yml".into(),
        uses_ref: "601cb91".into(),
      }
    );
    let shared =
      location("bojectify/gha-mock-shared-workflows/.github/workflows/report.yml@main").unwrap();
    assert_eq!(shared.repo, "gha-mock-shared-workflows");
    assert_eq!(shared.uses_ref, "main");
  }

  #[test]
  fn location_ref_with_slash() {
    let loc = location("o/r/.github/workflows/x.yml@refs/heads/feature/y").unwrap();
    assert_eq!(loc.file, ".github/workflows/x.yml");
    assert_eq!(loc.uses_ref, "refs/heads/feature/y");
  }

  #[test]
  fn location_ref_with_at_sign() {
    let loc =
      location("o/r/.github/workflows/x.yml@dependabot/npm_and_yarn/@types/node-20").unwrap();
    assert_eq!(loc.file, ".github/workflows/x.yml");
    assert_eq!(loc.uses_ref, "dependabot/npm_and_yarn/@types/node-20");
    let yaml = location("o/r/.github/workflows/x.yaml@v1@x").unwrap();
    assert_eq!(
      (yaml.file.as_str(), yaml.uses_ref.as_str()),
      (".github/workflows/x.yaml", "v1@x")
    );
  }

  #[test]
  fn location_malformed_is_none() {
    for bad in ["no-at-sign", "o/r@main", "@main", "o/r/x.yml@"] {
      assert_eq!(location(bad), None, "{bad}");
    }
  }

  #[test]
  fn environment_names_dedupes() {
    let env = || EnvironmentRef {
      name: "mock-prod".into(),
    };
    let approval = Approval {
      state: "approved".into(),
      comment: String::new(),
      environments: vec![env(), env(), env()],
    };
    assert_eq!(approval.environment_names(), vec!["mock-prod"]);
  }
}
