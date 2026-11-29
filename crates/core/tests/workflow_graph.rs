//! The workflow graph (#18), end to end on the mock pipeline: the captured
//! happy-path run, and the repo's own `.github/workflows/mock-*.yml`, so a
//! change to the mock files that breaks the parser fails CI.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gha_core::github::actions::WorkflowRun;
use gha_core::workflow::{
  FileRef, Loaded, Matrix, MemorySource, NodeKind, Outcome, RepoName, WorkflowCache, WorkflowGraph,
  build_graph, load_graph, parse_file,
};
use gha_core_testing::run;
use pollster::block_on;

const RUN_SHA: &str = "601cb91858f0ca62551b695e9744f5cdc635fc51";
const REPORT_SHA: &str = "3a5fb8c3f3c5f15c0cfdbf9c13ed4192a8888fc3";
const REPORT_REF: &str = "bojectify/gha-mock-shared-workflows/.github/workflows/report.yml@main";

fn fixtures() -> PathBuf {
  Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/merge-happy-path")
}

fn workspace_root() -> PathBuf {
  Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn this_repo() -> RepoName {
  RepoName::new("bojectify", "gha-visualisation")
}

fn shared_repo() -> RepoName {
  RepoName::new("bojectify", "gha-mock-shared-workflows")
}

/// The captured `report.yml`, at the commit the happy-path run used.
fn add_captured_report(source: &mut MemorySource) {
  let root = fixtures().join("workflows/bojectify/gha-mock-shared-workflows");
  source
    .load_repo_dir(&shared_repo(), REPORT_SHA, &root)
    .unwrap();
}

fn graph(outcome: Outcome) -> WorkflowGraph {
  match outcome {
    Outcome::Graph(graph) => graph,
    Outcome::NoWorkflowFile => panic!("no workflow file"),
  }
}

/// Every unresolved node, anywhere in the graph, as `path: reason`.
fn unresolved(graph: &WorkflowGraph) -> Vec<String> {
  graph
    .nodes
    .iter()
    .flat_map(|node| match &node.kind {
      NodeKind::Job => vec![],
      NodeKind::Call(inner) => unresolved(inner),
      NodeKind::Unresolved { reason, .. } => vec![format!("{}: {reason:?}", node.id.as_str())],
    })
    .collect()
}

fn combinations(graph: &WorkflowGraph, path: &str) -> usize {
  match &graph.find(path).unwrap().matrix {
    Matrix::Static(combinations) => combinations.len(),
    other => panic!("{path} matrix is {other:?}"),
  }
}

fn is_runtime_only(graph: &WorkflowGraph, path: &str) -> bool {
  matches!(graph.find(path).unwrap().matrix, Matrix::RuntimeOnly(_))
}

#[test]
fn captured_happy_path_builds() {
  let text = std::fs::read_to_string(fixtures().join("run.json")).unwrap();
  let run: WorkflowRun = serde_json::from_str(&text).unwrap();
  let mut source = MemorySource::new();
  let ours = fixtures().join("workflows/bojectify/gha-visualisation");
  source.load_repo_dir(&this_repo(), RUN_SHA, &ours).unwrap();
  add_captured_report(&mut source);

  let graph = graph(block_on(load_graph(&source, &WorkflowCache::new(), &run)).unwrap());

  let top: Vec<&str> = graph.nodes.iter().map(|n| n.id.as_str()).collect();
  assert_eq!(
    top,
    [
      "plan",
      "check-skip-labels",
      "dictionary",
      "lint",
      "typecheck",
      "unit",
      "component-tests",
      "deploy-develop",
      "test-develop",
      "deploy-staging",
      "test-staging",
      "monitor-staging",
      "deploy-preprod",
      "smoke-preprod",
      "monitor-preprod",
      "deploy-prod",
      "smoke-prod",
      "monitor-prod",
      "report",
    ]
  );
  assert_eq!(unresolved(&graph), Vec::<String>::new());

  for env in ["develop", "staging", "preprod", "prod"] {
    let apply = graph.find(&format!("deploy-{env}/deploy/apply")).unwrap();
    assert_eq!(apply.environment, Some(format!("mock-{env}")), "{env}");
  }

  assert_eq!(combinations(&graph, "test-develop/lighthouse"), 6);
  for path in ["dictionary", "smoke-prod", "test-develop/e2e"] {
    assert!(is_runtime_only(&graph, path), "{path}");
  }
  assert_eq!(combinations(&graph, "test-develop/e2e/shard"), 8);
  assert_eq!(
    graph
      .find("test-develop/e2e/shard")
      .unwrap()
      .name
      .as_deref(),
    Some("e2e (${{ inputs.brand }}, ${{ matrix.shard }}/8)")
  );

  assert_eq!(
    graph
      .find("monitor-staging/monitor")
      .unwrap()
      .name
      .as_deref(),
    Some("Monitor staging")
  );
  assert!(
    graph
      .find("monitor-staging/auto-rollback")
      .unwrap()
      .condition
      .is_some()
  );

  match &graph.find("report").unwrap().kind {
    NodeKind::Call(report) => {
      assert_eq!(report.file.repo, shared_repo());
      assert_eq!(report.file.sha, REPORT_SHA);
    }
    other => panic!("report is {other:?}"),
  }
  let smoke = |path| graph.find(path).unwrap();
  assert_ne!(smoke("smoke-preprod").id, smoke("smoke-prod").id);
  assert_eq!(smoke("smoke-preprod").name, smoke("smoke-prod").name);

  let into_report = graph
    .edges
    .iter()
    .filter(|e| e.to.as_str() == "report")
    .count();
  assert_eq!(into_report, 18);
}

/// The repo's own `mock-*.yml` files, by file name.
fn repo_mock_files() -> Vec<(String, String)> {
  let dir = workspace_root().join(".github/workflows");
  let mut files: Vec<(String, String)> = std::fs::read_dir(&dir)
    .unwrap()
    .map(|entry| entry.unwrap().file_name().into_string().unwrap())
    .filter(|name| name.starts_with("mock-") && name.ends_with(".yml"))
    .map(|name| {
      let text = std::fs::read_to_string(dir.join(&name)).unwrap();
      (name, text)
    })
    .collect();
  files.sort();
  files
}

#[test]
fn repo_mock_files_parse_each() {
  let files = repo_mock_files();
  assert!(files.len() >= 9, "found {}", files.len());
  for (name, text) in files {
    let path = format!(".github/workflows/{name}");
    let file = FileRef {
      repo: this_repo(),
      path: path.clone(),
      sha: RUN_SHA.into(),
    };
    let parsed = parse_file(&file, &text).unwrap_or_else(|e| panic!("{e}"));
    let one = HashMap::from([(file, Loaded::Parsed(Arc::new(parsed)))]);
    // Calls may be unresolved here: only this file is loaded.
    build_graph(&run().path(&path).build(), &one).unwrap_or_else(|e| panic!("{e}"));
  }
}

#[test]
fn repo_mock_merge_and_rollback_build_fully() {
  let mut source = MemorySource::new();
  let head_sha = run().build().head_sha;
  source
    .load_repo_dir(&this_repo(), &head_sha, &workspace_root())
    .unwrap();
  add_captured_report(&mut source);

  let mut builder = run().referencing(REPORT_REF, REPORT_SHA);
  for (name, _) in repo_mock_files() {
    if name.starts_with("mock-_") {
      let entry = format!("bojectify/gha-visualisation/.github/workflows/{name}@{head_sha}");
      builder = builder.referencing(&entry, &head_sha);
    }
  }

  for path in [
    ".github/workflows/mock-merge.yml",
    ".github/workflows/mock-rollback.yml",
  ] {
    let run = builder.clone().path(path).build();
    let graph = graph(block_on(load_graph(&source, &WorkflowCache::new(), &run)).unwrap());
    assert_eq!(unresolved(&graph), Vec::<String>::new(), "{path}");
    assert!(!graph.nodes.is_empty(), "{path}");
  }
}
