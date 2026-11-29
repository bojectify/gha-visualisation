//! Errors for one workflow file, as sentences the UI can show as they are.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::{FileRef, SourceError};

/// Something wrong with one workflow file. "No workflow file" (a `dynamic/`
/// run) isn't an error: see [`super::Outcome::NoWorkflowFile`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkflowError {
  pub file: FileRef,
  pub line: Option<u64>,
  pub kind: ErrorKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ErrorKind {
  /// Syntax, wrong shapes, duplicate keys, and the parser's size budget.
  InvalidYaml {
    message: String,
  },
  TooLarge {
    bytes: usize,
    limit: usize,
  },
  NoJobs,
  UnknownNeeds {
    job: String,
    needs: String,
  },
  Cycle {
    jobs: Vec<String>,
  },
  MatrixTooLarge {
    job: String,
    combinations: usize,
  },
  /// Working the matrix out would take more than the limits allow.
  MatrixTooComplex {
    job: String,
  },
  NestingTooDeep {
    limit: usize,
  },
  /// The whole graph, calls included, would pass this many nodes.
  TooManyJobs {
    limit: usize,
  },
  Fetch(SourceError),
}

impl fmt::Display for WorkflowError {
  fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
    let path = &self.file.path;
    match &self.kind {
      ErrorKind::InvalidYaml { message } => write!(f, "{path} isn't valid: {message}")?,
      ErrorKind::TooLarge { bytes, limit } => write!(
        f,
        "{path} is {bytes} bytes, more than the {limit}-byte limit"
      )?,
      ErrorKind::NoJobs => write!(f, "{path} has no jobs")?,
      ErrorKind::UnknownNeeds { job, needs } => write!(
        f,
        "Job `{job}` in {path} needs `{needs}`, which isn't a job in that file"
      )?,
      ErrorKind::Cycle { jobs } if jobs.len() == 1 => {
        write!(f, "Job `{}` in {path} needs itself", jobs[0])?
      }
      ErrorKind::Cycle { jobs } => {
        let list: Vec<String> = jobs.iter().map(|j| format!("`{j}`")).collect();
        write!(
          f,
          "Jobs {} in {path} need each other in a loop",
          list.join(", ")
        )?
      }
      ErrorKind::MatrixTooLarge { job, combinations } => write!(
        f,
        "Job `{job}`'s matrix in {path} makes {combinations} jobs; GitHub allows at most 256"
      )?,
      ErrorKind::MatrixTooComplex { job } => write!(
        f,
        "Job `{job}`'s matrix in {path} is too large to work out before the run"
      )?,
      ErrorKind::NestingTooDeep { limit } => write!(
        f,
        "Reusable workflows called from {path} are nested more than {limit} deep"
      )?,
      ErrorKind::TooManyJobs { limit } => write!(
        f,
        "Reusable workflows called from {path} make more than {limit} jobs"
      )?,
      ErrorKind::Fetch(SourceError::NotFound) => {
        let sha: String = self.file.sha.chars().take(7).collect();
        write!(f, "{path} wasn't found at {sha}")?
      }
      ErrorKind::Fetch(SourceError::NoAccess) => {
        write!(f, "No access to {path} in {}", self.file.repo.full_name())?
      }
      ErrorKind::Fetch(SourceError::Other(m)) => write!(f, "Couldn't read {path}: {m}")?,
    }
    if let Some(line) = self.line {
      write!(f, " (line {line})")?;
    }
    f.write_str(".")
  }
}

impl std::error::Error for WorkflowError {}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::workflow::{FileRef, RepoName, SourceError};

  fn err(line: Option<u64>, kind: ErrorKind) -> String {
    WorkflowError {
      file: FileRef {
        repo: RepoName::new("o", "r"),
        path: ".github/workflows/t.yml".into(),
        sha: "abc1234567".into(),
      },
      line,
      kind,
    }
    .to_string()
  }

  #[test]
  fn display_sentences() {
    let p = ".github/workflows/t.yml";
    let invalid = ErrorKind::InvalidYaml {
      message: "bad".into(),
    };
    assert_eq!(
      err(Some(4), invalid),
      format!("{p} isn't valid: bad (line 4).")
    );
    assert_eq!(
      err(
        None,
        ErrorKind::TooLarge {
          bytes: 10,
          limit: 5
        }
      ),
      format!("{p} is 10 bytes, more than the 5-byte limit.")
    );
    assert_eq!(err(None, ErrorKind::NoJobs), format!("{p} has no jobs."));
    assert_eq!(
      err(
        Some(7),
        ErrorKind::UnknownNeeds {
          job: "b".into(),
          needs: "nope".into()
        }
      ),
      format!("Job `b` in {p} needs `nope`, which isn't a job in that file (line 7).")
    );
    assert_eq!(
      err(
        None,
        ErrorKind::Cycle {
          jobs: vec!["a".into()]
        }
      ),
      format!("Job `a` in {p} needs itself.")
    );
    assert_eq!(
      err(
        None,
        ErrorKind::Cycle {
          jobs: vec!["a".into(), "b".into()]
        }
      ),
      format!("Jobs `a`, `b` in {p} need each other in a loop.")
    );
    assert_eq!(
      err(
        None,
        ErrorKind::MatrixTooLarge {
          job: "m".into(),
          combinations: 300
        }
      ),
      format!("Job `m`'s matrix in {p} makes 300 jobs; GitHub allows at most 256.")
    );
    assert_eq!(
      err(None, ErrorKind::MatrixTooComplex { job: "m".into() }),
      format!("Job `m`'s matrix in {p} is too large to work out before the run.")
    );
    assert_eq!(
      err(None, ErrorKind::NestingTooDeep { limit: 10 }),
      format!("Reusable workflows called from {p} are nested more than 10 deep.")
    );
    assert_eq!(
      err(None, ErrorKind::TooManyJobs { limit: 5000 }),
      format!("Reusable workflows called from {p} make more than 5000 jobs.")
    );
    assert_eq!(
      err(None, ErrorKind::Fetch(SourceError::NotFound)),
      format!("{p} wasn't found at abc1234.")
    );
    assert_eq!(
      err(None, ErrorKind::Fetch(SourceError::NoAccess)),
      format!("No access to {p} in o/r.")
    );
    assert_eq!(
      err(None, ErrorKind::Fetch(SourceError::Other("timeout".into()))),
      format!("Couldn't read {p}: timeout.")
    );
  }
}
