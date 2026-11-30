//! The job graph: plain, serialisable data for #19 (matching) and #38 (layout).

use serde::{Deserialize, Serialize};

use super::{Matrix, RepoName, SourceError, WorkflowError};

/// One workflow file at one commit.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FileRef {
  pub repo: RepoName,
  pub path: String,
  pub sha: String,
}

/// A node's id: the YAML job ids from the top, joined with `/`, e.g.
/// `test-develop/e2e/shard`. Display names are never used, so two jobs with
/// the same `name:` stay distinct.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodePath(String);

impl NodePath {
  pub fn root(job_id: &str) -> Self {
    Self(job_id.into())
  }

  pub fn child(&self, job_id: &str) -> Self {
    Self(format!("{}/{job_id}", self.0))
  }

  pub fn as_str(&self) -> &str {
    &self.0
  }
}

/// One workflow file's jobs, with called files nested inside their callers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkflowGraph {
  pub file: FileRef,
  /// The workflow's `name:`, as written.
  pub name: Option<String>,
  /// In file order.
  pub nodes: Vec<Node>,
  pub edges: Vec<Edge>,
}

impl WorkflowGraph {
  /// Finds a node by its full path, looking inside call groups.
  pub fn find(&self, path: &str) -> Option<&Node> {
    self.nodes.iter().find_map(|node| {
      if node.id.as_str() == path {
        return Some(node);
      }
      let inside = path
        .strip_prefix(node.id.as_str())
        .is_some_and(|rest| rest.starts_with('/'));
      match &node.kind {
        NodeKind::Call(graph) if inside => graph.find(path),
        _ => None,
      }
    })
  }
}

/// One YAML job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
  pub id: NodePath,
  pub job_id: String,
  /// The line of the job id in its file.
  pub line: Option<u64>,
  /// As written, with plain inputs filled in. `None` when absent: #19 falls
  /// back to the id.
  pub name: Option<String>,
  /// The `if:` text, as written. The UI shows "conditional".
  pub condition: Option<String>,
  /// Only a *possible* approval gate: the YAML can't say whether the
  /// environment requires a reviewer. Plain inputs filled in.
  pub environment: Option<String>,
  /// On a calling job, this is the group's matrix.
  pub matrix: Matrix,
  pub kind: NodeKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum NodeKind {
  Job,
  /// A reusable workflow call: a group holding the called file's graph. Each
  /// call gets its own copy, with its own inputs.
  Call(Box<WorkflowGraph>),
  /// A call that can't be drawn. The rest of the run still builds.
  Unresolved {
    uses: String,
    reason: UnresolvedReason,
  },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum UnresolvedReason {
  /// No `referenced_workflows` entry matches the `uses:`.
  NotReferenced,
  /// More than one entry matches, at different commits.
  Ambiguous,
  Fetch(SourceError),
  /// The called file, or one it calls, is broken, or nesting is too deep.
  Invalid(Box<WorkflowError>),
}

/// `from` is the job needed, `to` the job that needs it. Both are nodes of
/// the same graph. A `needs` on a calling job means "after that whole group".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edge {
  pub from: NodePath,
  pub to: NodePath,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Outcome {
  Graph(WorkflowGraph),
  /// A GitHub-managed run (`dynamic/…`, e.g. Dependabot) has no file to read.
  NoWorkflowFile,
}
