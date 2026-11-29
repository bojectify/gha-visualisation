//! Workflow YAML → job graph (#18).
//!
//! The jobs API has no `needs:` edges and only lists jobs once they're
//! scheduled, so the graph comes from the workflow files themselves, at the
//! exact commits the run used. See
//! `docs/superpowers/specs/2026-11-29-workflow-graph-design.md`.

// A `WorkflowError` carries its `FileRef` (~160 bytes). Errors are rare and
// off the hot path, so boxing every one isn't worth the noise.
#![allow(clippy::result_large_err)]

pub mod build;
pub mod error;
pub mod file;
pub mod graph;
pub mod inputs;
pub mod load;
pub mod matrix;
pub mod source;
pub mod value;

pub use build::{Loaded, MAX_DEPTH, MAX_NODES, build_graph};
pub use error::{ErrorKind, WorkflowError};
pub use file::{DimensionDef, EntriesDef, MAX_FILE_BYTES, parse_file};
pub use graph::{
  Edge, FileRef, Node, NodeKind, NodePath, Outcome, UnresolvedReason, WorkflowGraph,
};
pub use load::{WorkflowCache, load_graph};
pub use matrix::{Combination, MAX_COMBINATIONS, Matrix, RuntimeMatrix};
pub use source::{MemorySource, RepoName, Source, SourceError};
pub use value::{ScalarKind, Value};

/// Runs for unit tests. `gha-core-testing`'s builders give a different copy
/// of `gha-core`'s types inside this crate's own tests, so they serve only
/// the integration tests.
#[cfg(test)]
pub(crate) mod test_support {
  use crate::github::actions::{Conclusion, ReferencedWorkflow, Repository, Status, WorkflowRun};

  pub const RUN_SHA: &str = "runsha";

  /// A completed run of `path` in `o/r` at [`RUN_SHA`], with
  /// `referenced_workflows` entries of `(path@ref, sha)`.
  pub fn run(path: &str, refs: &[(&str, &str)]) -> WorkflowRun {
    WorkflowRun {
      id: 1,
      name: "t".into(),
      display_title: "t".into(),
      event: "push".into(),
      status: Status::Completed,
      conclusion: Some(Conclusion::Success),
      head_sha: RUN_SHA.into(),
      head_branch: Some("main".into()),
      path: path.into(),
      run_attempt: 1,
      run_number: 1,
      created_at: "2026-11-29T00:00:00Z".into(),
      run_started_at: None,
      updated_at: "2026-11-29T00:00:00Z".into(),
      html_url: "https://github.com/o/r/actions/runs/1".into(),
      referenced_workflows: refs
        .iter()
        .map(|(path, sha)| ReferencedWorkflow {
          path: path.to_string(),
          sha: sha.to_string(),
          git_ref: None,
        })
        .collect(),
      repository: Repository {
        full_name: "o/r".into(),
      },
    }
  }
}
