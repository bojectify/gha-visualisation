//! Fetching a run's files through a [`Source`], with a per-file cache.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use futures_util::future::join_all;

use super::build::{Loaded, build_graph, root_ref};
use super::{FileRef, Outcome, RepoName, Source, WorkflowError, parse_file};
use crate::github::actions::WorkflowRun;

/// Parse results per file, keyed by `(repository, path, sha)`. A file at a
/// commit always parses the same way, so parse errors are kept too. Fetch
/// failures aren't: access can change. The graph itself isn't cached, because
/// two runs at one `head_sha` can call `@main` at different commits.
#[derive(Debug, Default)]
pub struct WorkflowCache {
  files: Mutex<HashMap<FileRef, Loaded>>,
}

impl WorkflowCache {
  pub fn new() -> Self {
    Self::default()
  }

  pub fn len(&self) -> usize {
    self.lock().len()
  }

  pub fn is_empty(&self) -> bool {
    self.lock().is_empty()
  }

  fn lock(&self) -> MutexGuard<'_, HashMap<FileRef, Loaded>> {
    // Entries are inserted whole, so a poisoned map is still consistent.
    self.files.lock().unwrap_or_else(|e| e.into_inner())
  }
}

/// Builds a run's graph: its own file plus every `referenced_workflows`
/// entry, each at the commit that ran. Files not in `cache` are fetched
/// concurrently. A GitHub-managed run (`dynamic/…`) has no file.
pub async fn load_graph<S: Source + Sync>(
  source: &S,
  cache: &WorkflowCache,
  run: &WorkflowRun,
) -> Result<Outcome, WorkflowError> {
  if run.path.starts_with("dynamic/") {
    return Ok(Outcome::NoWorkflowFile);
  }
  let mut needed = vec![root_ref(run)?];
  for entry in &run.referenced_workflows {
    let Some(location) = entry.location() else {
      continue;
    };
    let file = FileRef {
      repo: RepoName::new(&location.owner, &location.repo),
      path: location.file,
      sha: entry.sha.clone(),
    };
    if !needed.contains(&file) {
      needed.push(file);
    }
  }

  let mut files: HashMap<FileRef, Loaded> = {
    let cached = cache.lock();
    needed
      .iter()
      .filter_map(|f| cached.get(f).map(|loaded| (f.clone(), loaded.clone())))
      .collect()
  };
  let missing: Vec<&FileRef> = needed.iter().filter(|f| !files.contains_key(*f)).collect();
  let fetched = join_all(
    missing
      .iter()
      .map(|f| source.file(&f.repo, &f.path, &f.sha)),
  )
  .await;

  for (file, result) in missing.into_iter().zip(fetched) {
    let loaded = match result {
      Ok(text) => {
        let parsed = match parse_file(file, &text) {
          Ok(wf) => Loaded::Parsed(Arc::new(wf)),
          Err(e) => Loaded::ParseError(e),
        };
        cache.lock().insert(file.clone(), parsed.clone());
        parsed
      }
      Err(e) => Loaded::FetchError(e),
    };
    files.insert(file.clone(), loaded);
  }

  build_graph(run, &files).map(Outcome::Graph)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::workflow::test_support::{RUN_SHA, run};
  use crate::workflow::{
    ErrorKind, MemorySource, NodeKind, RepoName, SourceError, UnresolvedReason, WorkflowGraph,
  };
  use pollster::block_on;

  const ROOT: &str = ".github/workflows/root.yml";
  const DEPLOY: &str = ".github/workflows/d.yml";

  fn repo() -> RepoName {
    RepoName::new("o", "r")
  }

  fn graph(outcome: Outcome) -> WorkflowGraph {
    match outcome {
      Outcome::Graph(graph) => graph,
      Outcome::NoWorkflowFile => panic!("no workflow file"),
    }
  }

  /// A root calling `d.yml` locally, and the run that references it.
  fn deploy_setup() -> (MemorySource, crate::github::actions::WorkflowRun) {
    let mut source = MemorySource::new();
    source.insert(
      &repo(),
      ROOT,
      RUN_SHA,
      "jobs:\n  deploy:\n    uses: ./.github/workflows/d.yml\n",
    );
    let entry = format!("o/r/{DEPLOY}@{RUN_SHA}");
    (source, run(ROOT, &[(entry.as_str(), RUN_SHA)]))
  }

  #[test]
  fn dynamic_path_fetches_nothing() {
    let source = MemorySource::new();
    let run = run("dynamic/dependabot/dependabot-updates", &[]);
    let outcome = block_on(load_graph(&source, &WorkflowCache::new(), &run)).unwrap();
    assert_eq!(outcome, Outcome::NoWorkflowFile);
    assert!(source.requests().is_empty());
  }

  #[test]
  fn remote_fetched_at_entry_sha() {
    let shared = RepoName::new("o", "shared");
    let mut source = MemorySource::new();
    source.insert(
      &repo(),
      ROOT,
      RUN_SHA,
      "jobs:\n  report:\n    uses: o/shared/.github/workflows/r.yml@main\n",
    );
    source.insert(
      &shared,
      ".github/workflows/r.yml",
      "3a5fb8c",
      "jobs:\n  summary: {}\n",
    );
    let run = run(
      ROOT,
      &[("o/shared/.github/workflows/r.yml@main", "3a5fb8c")],
    );

    let graph = graph(block_on(load_graph(&source, &WorkflowCache::new(), &run)).unwrap());
    assert!(graph.find("report/summary").is_some());
    let requests = source.requests();
    assert!(requests.contains(&(shared, ".github/workflows/r.yml".into(), "3a5fb8c".into())));
    assert!(
      requests.iter().all(|(_, _, sha)| sha != "main"),
      "{requests:?}"
    );
  }

  #[test]
  fn cache_hits_skip_fetch() {
    let (mut source, run) = deploy_setup();
    source.insert(&repo(), DEPLOY, RUN_SHA, "jobs:\n  apply: {}\n");
    let cache = WorkflowCache::new();

    block_on(load_graph(&source, &cache, &run)).unwrap();
    assert_eq!(source.requests().len(), 2);
    let again = graph(block_on(load_graph(&source, &cache, &run)).unwrap());
    assert_eq!(source.requests().len(), 2);
    assert_eq!(cache.len(), 2);
    assert!(again.find("deploy/apply").is_some());
  }

  #[test]
  fn fetch_errors_not_cached() {
    let (mut source, run) = deploy_setup();
    source.insert_error(&repo(), DEPLOY, RUN_SHA, SourceError::NoAccess);
    let cache = WorkflowCache::new();

    let first = graph(block_on(load_graph(&source, &cache, &run)).unwrap());
    assert_eq!(
      first.find("deploy").unwrap().kind,
      NodeKind::Unresolved {
        uses: "./.github/workflows/d.yml".into(),
        reason: UnresolvedReason::Fetch(SourceError::NoAccess),
      }
    );
    assert_eq!(cache.len(), 1);

    source.insert(&repo(), DEPLOY, RUN_SHA, "jobs:\n  apply: {}\n");
    let second = graph(block_on(load_graph(&source, &cache, &run)).unwrap());
    assert!(matches!(
      second.find("deploy").unwrap().kind,
      NodeKind::Call(_)
    ));
    let deploy_requests = source
      .requests()
      .iter()
      .filter(|(_, p, _)| p == DEPLOY)
      .count();
    assert_eq!(deploy_requests, 2);
  }

  #[test]
  fn parse_errors_are_cached() {
    let (mut source, run) = deploy_setup();
    source.insert(&repo(), DEPLOY, RUN_SHA, "jobs: {}\n");
    let cache = WorkflowCache::new();
    block_on(load_graph(&source, &cache, &run)).unwrap();
    block_on(load_graph(&source, &cache, &run)).unwrap();
    assert_eq!(source.requests().len(), 2);
  }

  #[test]
  fn top_level_fetch_failure() {
    let source = MemorySource::new();
    let err = block_on(load_graph(&source, &WorkflowCache::new(), &run(ROOT, &[]))).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Fetch(SourceError::NotFound));
  }

  #[test]
  fn load_future_is_send() {
    fn assert_send<T: Send>(_: &T) {}
    let (source, run) = deploy_setup();
    let cache = WorkflowCache::new();
    assert_send(&load_graph(&source, &cache, &run));
  }
}
