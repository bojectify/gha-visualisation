//! Assembling the graph from parsed files. Pure and synchronous: no I/O.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use super::file::{JobDef, WorkflowFile};
use super::graph::{Edge, Node, NodeKind, NodePath, UnresolvedReason, WorkflowGraph};
use super::inputs::{Bindings, bind, substitute};
use super::matrix::{Matrix, MatrixError, expand};
use super::{ErrorKind, FileRef, RepoName, SourceError, WorkflowError};
use crate::github::actions::{ReferencedWorkflow, WorkflowRun};

/// How deep reusable workflow calls may nest before the innermost becomes an
/// unresolved node. Stops a file that calls itself from looping.
pub const MAX_DEPTH: usize = 10;
/// The most nodes one graph may hold, calls included. Stops a file that
/// calls itself many times per level from building an exponential tree.
pub const MAX_NODES: usize = 5_000;

#[cfg(test)]
thread_local! {
  pub(crate) static CHECKS: Cell<usize> = const { Cell::new(0) };
}

/// One file, as the loader found it.
#[derive(Debug, Clone)]
pub enum Loaded {
  Parsed(Arc<WorkflowFile>),
  ParseError(WorkflowError),
  FetchError(SourceError),
}

/// The file a run executed: its repository, `path` and `head_sha`.
pub(crate) fn root_ref(run: &WorkflowRun) -> Result<FileRef, WorkflowError> {
  let full_name = &run.repository.full_name;
  let file = |repo| FileRef {
    repo,
    path: run.path.clone(),
    sha: run.head_sha.clone(),
  };
  RepoName::parse(full_name)
    .map(file)
    .ok_or_else(|| WorkflowError {
      file: file(RepoName::new(full_name, "")),
      line: None,
      kind: ErrorKind::Fetch(SourceError::Other("invalid repository name".into())),
    })
}

/// Builds a run's graph from its files. The run's own file must be in
/// `files`; a called file that's missing counts as not found.
pub fn build_graph(
  run: &WorkflowRun,
  files: &HashMap<FileRef, Loaded>,
) -> Result<WorkflowGraph, WorkflowError> {
  let root = root_ref(run)?;
  let fetch_error = |e: &SourceError| WorkflowError {
    file: root.clone(),
    line: None,
    kind: ErrorKind::Fetch(e.clone()),
  };
  let context = Context {
    refs: &run.referenced_workflows,
    files,
    nodes: Cell::new(0),
    checked: RefCell::new(HashMap::new()),
  };
  match files.get(&root) {
    Some(Loaded::Parsed(wf)) => context.build(&root, wf, None, &Bindings::new(), 0),
    Some(Loaded::ParseError(e)) => Err(e.clone()),
    Some(Loaded::FetchError(e)) => Err(fetch_error(e)),
    None => Err(fetch_error(&SourceError::NotFound)),
  }
}

struct Context<'a> {
  refs: &'a [ReferencedWorkflow],
  files: &'a HashMap<FileRef, Loaded>,
  /// Nodes built so far, across every file.
  nodes: Cell<usize>,
  /// Each file's checks and matrices, worked out once however often it's
  /// called: they don't depend on inputs.
  checked: RefCell<HashMap<FileRef, Checked>>,
}

type Checked = Result<Rc<[Matrix]>, WorkflowError>;

impl Context<'_> {
  /// Builds `wf`, which sits `depth` calls below the run's own file.
  fn build(
    &self,
    file: &FileRef,
    wf: &WorkflowFile,
    prefix: Option<&NodePath>,
    bindings: &Bindings,
    depth: usize,
  ) -> Result<WorkflowGraph, WorkflowError> {
    let checked = self.checked.borrow().get(file).cloned();
    let matrices = match checked {
      Some(checked) => checked,
      None => {
        let checked = check_file(file, wf).map(Rc::from);
        self
          .checked
          .borrow_mut()
          .insert(file.clone(), checked.clone());
        checked
      }
    }?;
    self.nodes.set(self.nodes.get() + wf.jobs.len());
    Ok(assemble(
      file,
      wf,
      &matrices,
      prefix,
      bindings,
      &mut |caller, node_id, job, caller_bindings| {
        self.call(caller, node_id, job, caller_bindings, depth)
      },
    ))
  }

  /// The kind of a calling job in a file `depth` calls deep.
  fn call(
    &self,
    caller: &FileRef,
    node_id: &NodePath,
    job: &JobDef,
    bindings: &Bindings,
    depth: usize,
  ) -> NodeKind {
    let uses = job.uses.clone().unwrap_or_default();
    let invalid = |kind| {
      UnresolvedReason::Invalid(Box::new(WorkflowError {
        file: caller.clone(),
        line: job.line,
        kind,
      }))
    };
    let reason = if depth + 1 > MAX_DEPTH {
      invalid(ErrorKind::NestingTooDeep { limit: MAX_DEPTH })
    } else {
      match resolve_uses(&uses, caller, self.refs) {
        Err(reason) => reason,
        Ok(target) => match self.files.get(&target) {
          Some(Loaded::Parsed(callee)) if self.nodes.get() + callee.jobs.len() > MAX_NODES => {
            invalid(ErrorKind::TooManyJobs { limit: MAX_NODES })
          }
          Some(Loaded::Parsed(callee)) => {
            let bound = bind(&job.with, bindings, &callee.input_defaults);
            match self.build(&target, callee, Some(node_id), &bound, depth + 1) {
              Ok(graph) => return NodeKind::Call(Box::new(graph)),
              Err(e) => UnresolvedReason::Invalid(Box::new(e)),
            }
          }
          Some(Loaded::ParseError(e)) => UnresolvedReason::Invalid(Box::new(e.clone())),
          Some(Loaded::FetchError(e)) => UnresolvedReason::Fetch(e.clone()),
          None => UnresolvedReason::Fetch(SourceError::NotFound),
        },
      }
    };
    NodeKind::Unresolved { uses, reason }
  }
}

/// The file a `uses:` points at, from the run's `referenced_workflows`,
/// which lists every call (nested ones too) at the commit that ran.
///
/// - Local (`./…`): the entry for the same file in the caller's repository.
/// - Remote (`owner/repo/path@ref`): the entry whose `path` is the `uses:`.
pub(crate) fn resolve_uses(
  uses: &str,
  from: &FileRef,
  refs: &[ReferencedWorkflow],
) -> Result<FileRef, UnresolvedReason> {
  let local = uses.strip_prefix("./");
  let mut found: Vec<FileRef> = Vec::new();
  for entry in refs {
    let Some(location) = entry.location() else {
      continue;
    };
    let matches = match local {
      Some(file) => {
        location.owner.eq_ignore_ascii_case(&from.repo.owner)
          && location.repo.eq_ignore_ascii_case(&from.repo.repo)
          && location.file == file
      }
      None => entry.path == uses,
    };
    let candidate = FileRef {
      repo: RepoName::new(&location.owner, &location.repo),
      path: location.file,
      sha: entry.sha.clone(),
    };
    if matches && !found.contains(&candidate) {
      found.push(candidate);
    }
  }
  match found.len() {
    0 => Err(UnresolvedReason::NotReferenced),
    1 => Ok(found.remove(0)),
    _ => Err(UnresolvedReason::Ambiguous),
  }
}

/// Builds one file's graph. Node ids start with `prefix` (the calling
/// node's id) when the file is called. `resolve_call` gives the kind of each
/// job with `uses:`, from the calling file, the node's id, the job and this
/// file's bindings.
#[cfg(test)]
pub(crate) fn build_file(
  file: &FileRef,
  wf: &WorkflowFile,
  prefix: Option<&NodePath>,
  bindings: &Bindings,
  resolve_call: &mut dyn FnMut(&FileRef, &NodePath, &JobDef, &Bindings) -> NodeKind,
) -> Result<WorkflowGraph, WorkflowError> {
  let matrices = check_file(file, wf)?;
  Ok(assemble(
    file,
    wf,
    &matrices,
    prefix,
    bindings,
    resolve_call,
  ))
}

/// Checks one file and works out its matrices, one per job. Checks, in
/// order: unknown `needs`, cycles, matrix sizes.
fn check_file(file: &FileRef, wf: &WorkflowFile) -> Result<Vec<Matrix>, WorkflowError> {
  #[cfg(test)]
  CHECKS.with(|c| c.set(c.get() + 1));
  let error = |line, kind| WorkflowError {
    file: file.clone(),
    line,
    kind,
  };

  for (id, job) in &wf.jobs {
    if let Some(missing) = job.needs.iter().find(|n| !wf.jobs.contains_key(*n)) {
      return Err(error(
        job.line,
        ErrorKind::UnknownNeeds {
          job: id.clone(),
          needs: missing.clone(),
        },
      ));
    }
  }

  if let Some(cycle) = first_cycle(wf) {
    let line = wf.jobs[cycle[0]].line;
    let jobs = cycle
      .iter()
      .filter_map(|&i| wf.jobs.get_index(i).map(|(id, _)| id.clone()))
      .collect();
    return Err(error(line, ErrorKind::Cycle { jobs }));
  }

  let mut matrices = Vec::with_capacity(wf.jobs.len());
  for (id, job) in &wf.jobs {
    let matrix = expand(job.matrix.as_ref()).map_err(|e| {
      let job_id = id.clone();
      let kind = match e {
        MatrixError::TooMany(combinations) => ErrorKind::MatrixTooLarge {
          job: job_id,
          combinations,
        },
        MatrixError::TooComplex => ErrorKind::MatrixTooComplex { job: job_id },
      };
      error(job.line, kind)
    })?;
    matrices.push(matrix);
  }
  Ok(matrices)
}

/// One file's nodes and edges, from its checked `matrices`.
fn assemble(
  file: &FileRef,
  wf: &WorkflowFile,
  matrices: &[Matrix],
  prefix: Option<&NodePath>,
  bindings: &Bindings,
  resolve_call: &mut dyn FnMut(&FileRef, &NodePath, &JobDef, &Bindings) -> NodeKind,
) -> WorkflowGraph {
  let path = |id: &str| match prefix {
    Some(prefix) => prefix.child(id),
    None => NodePath::root(id),
  };
  let mut nodes = Vec::with_capacity(wf.jobs.len());
  let mut edges = Vec::new();
  for ((id, job), matrix) in wf.jobs.iter().zip(matrices.iter().cloned()) {
    let node_id = path(id);
    let kind = match &job.uses {
      Some(_) => resolve_call(file, &node_id, job, bindings),
      None => NodeKind::Job,
    };
    edges.extend(job.needs.iter().map(|need| Edge {
      from: path(need),
      to: node_id.clone(),
    }));
    nodes.push(Node {
      id: node_id,
      job_id: id.clone(),
      line: job.line,
      name: job.name.as_deref().map(|n| substitute(n, bindings)),
      condition: job.condition.clone(),
      environment: job.environment.as_deref().map(|e| substitute(e, bindings)),
      matrix,
      kind,
    });
  }

  WorkflowGraph {
    file: file.clone(),
    name: wf.name.clone(),
    nodes,
    edges,
  }
}

/// The jobs in the first `needs` cycle found, searching from jobs in file
/// order, as indexes in file order. Iterative, so a long chain of jobs can't
/// overflow the stack. Assumes every `needs` names a job.
fn first_cycle(wf: &WorkflowFile) -> Option<Vec<usize>> {
  #[derive(Clone, Copy, PartialEq)]
  enum Mark {
    New,
    OnPath,
    Done,
  }
  let needs: Vec<Vec<usize>> = wf
    .jobs
    .values()
    .map(|job| {
      job
        .needs
        .iter()
        .filter_map(|n| wf.jobs.get_index_of(n))
        .collect()
    })
    .collect();
  let mut marks = vec![Mark::New; needs.len()];
  for start in 0..needs.len() {
    if marks[start] != Mark::New {
      continue;
    }
    // (job, index of the next need to visit)
    let mut path: Vec<(usize, usize)> = vec![(start, 0)];
    marks[start] = Mark::OnPath;
    while let Some(&mut (job, ref mut next)) = path.last_mut() {
      let Some(&need) = needs[job].get(*next) else {
        marks[job] = Mark::Done;
        path.pop();
        continue;
      };
      *next += 1;
      match marks[need] {
        Mark::New => {
          marks[need] = Mark::OnPath;
          path.push((need, 0));
        }
        Mark::OnPath => {
          let from = path.iter().position(|&(j, _)| j == need).unwrap_or(0);
          let mut cycle: Vec<usize> = path[from..].iter().map(|&(j, _)| j).collect();
          cycle.sort_unstable();
          return Some(cycle);
        }
        Mark::Done => {}
      }
    }
  }
  None
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::workflow::graph::UnresolvedReason;
  use crate::workflow::{ErrorKind, Matrix, RepoName, parse_file};

  fn fr() -> FileRef {
    FileRef {
      repo: RepoName::new("o", "r"),
      path: ".github/workflows/t.yml".into(),
      sha: "s".into(),
    }
  }

  fn build_with(
    yaml: &str,
    prefix: Option<&NodePath>,
    bindings: &Bindings,
  ) -> Result<WorkflowGraph, WorkflowError> {
    let wf = parse_file(&fr(), yaml).unwrap();
    build_file(&fr(), &wf, prefix, bindings, &mut |_, _, _, _| {
      panic!("no calls expected")
    })
  }

  fn build(yaml: &str) -> WorkflowGraph {
    build_with(yaml, None, &Bindings::new()).unwrap()
  }

  fn build_err(yaml: &str) -> WorkflowError {
    build_with(yaml, None, &Bindings::new()).unwrap_err()
  }

  fn ids(graph: &WorkflowGraph) -> Vec<&str> {
    graph.nodes.iter().map(|n| n.id.as_str()).collect()
  }

  fn edges(graph: &WorkflowGraph) -> Vec<String> {
    graph
      .edges
      .iter()
      .map(|e| format!("{}->{}", e.from.as_str(), e.to.as_str()))
      .collect()
  }

  #[test]
  fn chain_and_fan_in() {
    let graph = build("jobs:\n  a: {}\n  b:\n    needs: a\n  c:\n    needs: [a, b]\n");
    assert_eq!(ids(&graph), ["a", "b", "c"]);
    assert_eq!(edges(&graph), ["a->b", "a->c", "b->c"]);
    assert!(graph.nodes.iter().all(|n| n.kind == NodeKind::Job));
  }

  #[test]
  fn duplicate_and_empty_needs() {
    let graph = build("jobs:\n  a: {}\n  b:\n    needs: [a, a]\n  c:\n    needs: []\n");
    assert_eq!(edges(&graph), ["a->b"]);
  }

  #[test]
  fn ids_not_names() {
    let graph = build(
      "jobs:\n  smoke-preprod:\n    name: smoke (${{ matrix.brand }})\n  smoke-prod:\n    name: smoke (${{ matrix.brand }})\n",
    );
    assert_eq!(ids(&graph), ["smoke-preprod", "smoke-prod"]);
    for node in &graph.nodes {
      assert_eq!(node.name.as_deref(), Some("smoke (${{ matrix.brand }})"));
    }
  }

  #[test]
  fn prefix_paths() {
    let prefix = NodePath::root("test-develop").child("e2e");
    let graph = build_with(
      "jobs:\n  shard: {}\n  after:\n    needs: shard\n",
      Some(&prefix),
      &Bindings::new(),
    )
    .unwrap();
    assert_eq!(
      ids(&graph),
      ["test-develop/e2e/shard", "test-develop/e2e/after"]
    );
    assert_eq!(graph.nodes[0].job_id, "shard");
    assert_eq!(
      edges(&graph),
      ["test-develop/e2e/shard->test-develop/e2e/after"]
    );
  }

  #[test]
  fn unknown_needs_error() {
    let err = build_err("jobs:\n  a: {}\n  b:\n    needs: [a, nope]\n");
    assert_eq!(
      err.kind,
      ErrorKind::UnknownNeeds {
        job: "b".into(),
        needs: "nope".into()
      }
    );
    assert_eq!(err.line, Some(3));
  }

  #[test]
  fn cycle_errors() {
    let err = build_err("jobs:\n  z: {}\n  a:\n    needs: b\n  b:\n    needs: a\n");
    assert_eq!(
      err.kind,
      ErrorKind::Cycle {
        jobs: vec!["a".into(), "b".into()]
      }
    );
    assert_eq!(err.line, Some(3));
    let own = build_err("jobs:\n  a:\n    needs: a\n");
    assert_eq!(
      own.kind,
      ErrorKind::Cycle {
        jobs: vec!["a".into()]
      }
    );
  }

  #[test]
  fn matrix_too_large_error() {
    let values = |n: usize| {
      let items: Vec<String> = (0..n).map(|i| i.to_string()).collect();
      format!("[{}]", items.join(", "))
    };
    let yaml = format!(
      "jobs:\n  m:\n    strategy:\n      matrix:\n        a: {}\n        b: {}\n",
      values(16),
      values(17)
    );
    let err = build_err(&yaml);
    assert_eq!(
      err.kind,
      ErrorKind::MatrixTooLarge {
        job: "m".into(),
        combinations: 272
      }
    );
    assert_eq!(err.line, Some(2));
  }

  #[test]
  fn condition_and_environment() {
    let bindings: Bindings = [("environment".to_string(), "prod".to_string())].into();
    let graph = build_with(
      "jobs:\n  a:\n    if: ${{ failure() && needs.monitor.result == 'failure' }}\n    environment: mock-${{ inputs.environment }}\n    name: Deploy ${{ inputs.environment }}\n",
      None,
      &bindings,
    )
    .unwrap();
    let a = &graph.nodes[0];
    assert_eq!(
      a.condition.as_deref(),
      Some("${{ failure() && needs.monitor.result == 'failure' }}")
    );
    assert_eq!(a.environment.as_deref(), Some("mock-prod"));
    assert_eq!(a.name.as_deref(), Some("Deploy prod"));
    assert_eq!(a.line, Some(2));
  }

  #[test]
  fn graph_serialises() {
    let wf = parse_file(
      &fr(),
      "name: CI\njobs:\n  a:\n    strategy:\n      matrix:\n        n: [1, x]\n  b:\n    needs: a\n    uses: o/x/.github/workflows/y.yml@main\n",
    )
    .unwrap();
    let graph = build_file(&fr(), &wf, None, &Bindings::new(), &mut |_, _, job, _| {
      NodeKind::Unresolved {
        uses: job.uses.clone().unwrap(),
        reason: UnresolvedReason::NotReferenced,
      }
    })
    .unwrap();
    assert!(matches!(graph.nodes[0].matrix, Matrix::Static(_)));
    let json = serde_json::to_string(&graph).unwrap();
    let back: WorkflowGraph = serde_json::from_str(&json).unwrap();
    assert_eq!(back, graph);
    assert_eq!(graph.find("b").unwrap().job_id, "b");
  }

  // Calls (Task 7).

  use crate::workflow::SourceError;
  use crate::workflow::test_support::{RUN_SHA, run};
  use std::collections::HashMap;
  use std::sync::Arc;

  const ROOT: &str = ".github/workflows/root.yml";

  fn local(path: &str) -> FileRef {
    FileRef {
      repo: RepoName::new("o", "r"),
      path: path.into(),
      sha: RUN_SHA.into(),
    }
  }

  fn wf(path: &str) -> String {
    format!(".github/workflows/{path}")
  }

  /// `o/r/.github/workflows/<file>@runsha` at the run's SHA.
  fn local_ref(file: &str) -> (String, String) {
    (format!("o/r/{}@{RUN_SHA}", wf(file)), RUN_SHA.into())
  }

  struct Files(HashMap<FileRef, Loaded>);

  impl Files {
    fn new(root: &str) -> Self {
      Files(HashMap::new()).with(ROOT, root)
    }
    fn with(mut self, path: &str, yaml: &str) -> Self {
      let file = local(path);
      let parsed = parse_file(&file, yaml).unwrap();
      self.0.insert(file, Loaded::Parsed(Arc::new(parsed)));
      self
    }
    fn set(mut self, path: &str, loaded: Loaded) -> Self {
      self.0.insert(local(path), loaded);
      self
    }
  }

  fn graph(files: &Files, refs: &[(String, String)]) -> Result<WorkflowGraph, WorkflowError> {
    let refs: Vec<(&str, &str)> = refs.iter().map(|(p, s)| (p.as_str(), s.as_str())).collect();
    build_graph(&run(ROOT, &refs), &files.0)
  }

  fn reason(graph: &WorkflowGraph, path: &str) -> UnresolvedReason {
    match &graph.find(path).unwrap().kind {
      NodeKind::Unresolved { reason, .. } => reason.clone(),
      other => panic!("{path} is {other:?}"),
    }
  }

  #[test]
  fn resolve_uses_local_and_remote() {
    let entries = [
      local_ref("b.yml"),
      (
        "o/shared/.github/workflows/r.yml@main".into(),
        "3a5fb8c".into(),
      ),
      (format!("o/r/{}@{RUN_SHA}", wf("dup.yml")), "s1".into()),
      (format!("o/r/{}@{RUN_SHA}", wf("dup.yml")), "s2".into()),
    ];
    let refs: Vec<(&str, &str)> = entries
      .iter()
      .map(|(p, s)| (p.as_str(), s.as_str()))
      .collect();
    let refs = run(ROOT, &refs).referenced_workflows;
    let root = local(ROOT);

    assert_eq!(
      resolve_uses("./.github/workflows/b.yml", &root, &refs),
      Ok(local(&wf("b.yml")))
    );
    assert_eq!(
      resolve_uses("o/shared/.github/workflows/r.yml@main", &root, &refs),
      Ok(FileRef {
        repo: RepoName::new("o", "shared"),
        path: ".github/workflows/r.yml".into(),
        sha: "3a5fb8c".into(),
      })
    );
    assert_eq!(
      resolve_uses("./.github/workflows/none.yml", &root, &refs),
      Err(UnresolvedReason::NotReferenced)
    );
    assert_eq!(
      resolve_uses("./.github/workflows/dup.yml", &root, &refs),
      Err(UnresolvedReason::Ambiguous)
    );
  }

  const DEPLOY: &str = "jobs:\n  apply:\n    environment: mock-${{ inputs.environment }}\n";

  #[test]
  fn call_becomes_group_with_inputs() {
    let files = Files::new(
      "jobs:\n  deploy:\n    uses: ./.github/workflows/d.yml\n    with: {environment: prod}\n",
    )
    .with(&wf("d.yml"), DEPLOY);
    let graph = graph(&files, &[local_ref("d.yml")]).unwrap();
    assert!(matches!(
      graph.find("deploy").unwrap().kind,
      NodeKind::Call(_)
    ));
    assert_eq!(
      graph.find("deploy/apply").unwrap().environment.as_deref(),
      Some("mock-prod")
    );
  }

  #[test]
  fn same_file_twice_independent() {
    let files = Files::new(
      "jobs:\n  deploy-develop:\n    uses: ./.github/workflows/d.yml\n    with: {environment: develop}\n  deploy-prod:\n    needs: deploy-develop\n    uses: ./.github/workflows/d.yml\n    with: {environment: prod}\n",
    )
    .with(&wf("d.yml"), DEPLOY);
    let graph = graph(&files, &[local_ref("d.yml")]).unwrap();
    let env = |path| graph.find(path).unwrap().environment.clone().unwrap();
    assert_eq!(env("deploy-develop/apply"), "mock-develop");
    assert_eq!(env("deploy-prod/apply"), "mock-prod");
    assert_eq!(graph.edges.len(), 1);
  }

  #[test]
  fn checks_each_file_once() {
    let callers: Vec<String> = (0..3)
      .map(|i| {
        format!("  d{i}:\n    uses: ./.github/workflows/d.yml\n    with: {{environment: e{i}}}\n")
      })
      .collect();
    let files = Files::new(&format!("jobs:\n{}", callers.concat())).with(&wf("d.yml"), DEPLOY);
    CHECKS.with(|c| c.set(0));
    let graph = graph(&files, &[local_ref("d.yml")]).unwrap();
    // The root and d.yml, not d.yml once per call.
    assert_eq!(CHECKS.with(|c| c.get()), 2);
    assert_eq!(
      graph.find("d2/apply").unwrap().environment.as_deref(),
      Some("mock-e2")
    );
  }

  #[test]
  fn passthrough_two_levels() {
    let files = Files::new(
      "jobs:\n  a:\n    uses: ./.github/workflows/a.yml\n    with: {environment: prod}\n",
    )
    .with(
      &wf("a.yml"),
      "jobs:\n  b:\n    uses: ./.github/workflows/b.yml\n    with:\n      environment: ${{ inputs.environment }}\n",
    )
    .with(
      &wf("b.yml"),
      "jobs:\n  monitor:\n    name: Monitor ${{ inputs.environment }}\n",
    );
    let graph = graph(&files, &[local_ref("a.yml"), local_ref("b.yml")]).unwrap();
    assert_eq!(
      graph.find("a/b/monitor").unwrap().name.as_deref(),
      Some("Monitor prod")
    );
  }

  #[test]
  fn unresolved_reasons() {
    let parse_error = WorkflowError {
      file: local(&wf("broken.yml")),
      line: Some(1),
      kind: ErrorKind::NoJobs,
    };
    let files = Files::new(
      "jobs:\n  missing:\n    uses: ./.github/workflows/missing.yml\n  broken:\n    uses: ./.github/workflows/broken.yml\n  unlisted:\n    uses: ./.github/workflows/unlisted.yml\n  bad-needs:\n    uses: ./.github/workflows/bad.yml\n  plain: {}\n",
    )
    .set(&wf("missing.yml"), Loaded::FetchError(SourceError::NotFound))
    .set(&wf("broken.yml"), Loaded::ParseError(parse_error.clone()))
    .with(&wf("bad.yml"), "jobs:\n  x:\n    needs: nope\n");
    let refs = [
      local_ref("missing.yml"),
      local_ref("broken.yml"),
      local_ref("bad.yml"),
    ];
    let graph = graph(&files, &refs).unwrap();

    assert_eq!(
      reason(&graph, "missing"),
      UnresolvedReason::Fetch(SourceError::NotFound)
    );
    assert_eq!(
      reason(&graph, "broken"),
      UnresolvedReason::Invalid(Box::new(parse_error))
    );
    assert_eq!(reason(&graph, "unlisted"), UnresolvedReason::NotReferenced);
    match reason(&graph, "bad-needs") {
      UnresolvedReason::Invalid(e) => assert!(matches!(e.kind, ErrorKind::UnknownNeeds { .. })),
      other => panic!("{other:?}"),
    }
    assert_eq!(graph.find("plain").unwrap().kind, NodeKind::Job);
  }

  #[test]
  fn referenced_but_not_loaded_is_not_found() {
    let files = Files::new("jobs:\n  c:\n    uses: ./.github/workflows/c.yml\n");
    let graph = graph(&files, &[local_ref("c.yml")]).unwrap();
    assert_eq!(
      reason(&graph, "c"),
      UnresolvedReason::Fetch(SourceError::NotFound)
    );
  }

  #[test]
  fn self_call_stops_at_depth() {
    let again = "jobs:\n  again:\n    uses: ./.github/workflows/root.yml\n";
    let files = Files::new(again);
    let refs = [(format!("o/r/{ROOT}@{RUN_SHA}"), RUN_SHA.to_string())];
    let graph = graph(&files, &refs).unwrap();

    let mut path = String::from("again");
    for _ in 0..MAX_DEPTH {
      assert!(
        matches!(graph.find(&path).unwrap().kind, NodeKind::Call(_)),
        "{path}"
      );
      path.push_str("/again");
    }
    match reason(&graph, &path) {
      UnresolvedReason::Invalid(e) => {
        assert_eq!(e.kind, ErrorKind::NestingTooDeep { limit: MAX_DEPTH })
      }
      other => panic!("{other:?}"),
    }
  }

  #[test]
  fn fan_out_is_capped() {
    // Ten self-calls per level, ten levels deep, would be 10^10 nodes.
    let jobs: Vec<String> = (0..10)
      .map(|i| format!("  j{i}:\n    uses: ./.github/workflows/root.yml\n"))
      .collect();
    let files = Files::new(&format!("jobs:\n{}", jobs.concat()));
    let refs = [(format!("o/r/{ROOT}@{RUN_SHA}"), RUN_SHA.to_string())];
    let graph = graph(&files, &refs).unwrap();

    fn count(graph: &WorkflowGraph) -> usize {
      graph
        .nodes
        .iter()
        .map(|n| match &n.kind {
          NodeKind::Call(inner) => 1 + count(inner),
          _ => 1,
        })
        .sum()
    }
    assert!(count(&graph) <= MAX_NODES, "{}", count(&graph));
    let capped = matches!(
      reason(&graph, "j9"),
      UnresolvedReason::Invalid(e) if e.kind == ErrorKind::TooManyJobs { limit: MAX_NODES }
    );
    assert!(capped);
  }

  #[test]
  fn root_errors() {
    let parse_error = WorkflowError {
      file: local(ROOT),
      line: Some(2),
      kind: ErrorKind::NoJobs,
    };
    let files = Files(HashMap::new()).set(ROOT, Loaded::ParseError(parse_error.clone()));
    assert_eq!(graph(&files, &[]), Err(parse_error));

    let missing = graph(&Files(HashMap::new()), &[]).unwrap_err();
    assert_eq!(missing.kind, ErrorKind::Fetch(SourceError::NotFound));
    assert_eq!(missing.file, local(ROOT));

    let mut bad_repo = run(ROOT, &[]);
    bad_repo.repository.full_name = "no-slash".into();
    let err = build_graph(&bad_repo, &HashMap::new()).unwrap_err();
    assert!(
      matches!(err.kind, ErrorKind::Fetch(SourceError::Other(_))),
      "{err:?}"
    );
  }
}
