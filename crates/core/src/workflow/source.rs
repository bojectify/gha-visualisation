//! Where workflow files come from: "give me this file at this SHA".
//!
//! #15 adds the GitHub version. [`MemorySource`] serves tests and fixture
//! mode (#72), so it ships in `gha-core` rather than `gha-core-testing`.

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// A repository, as `owner/repo`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RepoName {
  pub owner: String,
  pub repo: String,
}

impl RepoName {
  pub fn new(owner: &str, repo: &str) -> Self {
    Self {
      owner: owner.into(),
      repo: repo.into(),
    }
  }

  /// Parses `owner/repo`. `None` unless there's exactly one `/` with text on
  /// both sides.
  pub fn parse(full_name: &str) -> Option<Self> {
    let (owner, repo) = full_name.split_once('/')?;
    if owner.is_empty() || repo.is_empty() || repo.contains('/') {
      return None;
    }
    Some(Self::new(owner, repo))
  }

  pub fn full_name(&self) -> String {
    format!("{}/{}", self.owner, self.repo)
  }
}

/// Why a file couldn't be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceError {
  NotFound,
  NoAccess,
  Other(String),
}

/// Reads one file from one repository at one commit.
pub trait Source {
  fn file(
    &self,
    repo: &RepoName,
    path: &str,
    sha: &str,
  ) -> impl Future<Output = Result<String, SourceError>> + Send;
}

type Key = (RepoName, String, String);

/// Files held in memory, keyed by `(repo, path, sha)`. Records every request,
/// so tests can check what was asked for.
#[derive(Debug, Default)]
pub struct MemorySource {
  files: HashMap<Key, Result<String, SourceError>>,
  requests: Mutex<Vec<Key>>,
}

impl MemorySource {
  pub fn new() -> Self {
    Self::default()
  }

  pub fn insert(&mut self, repo: &RepoName, path: &str, sha: &str, text: impl Into<String>) {
    self.files.insert(key(repo, path, sha), Ok(text.into()));
  }

  pub fn insert_error(&mut self, repo: &RepoName, path: &str, sha: &str, error: SourceError) {
    self.files.insert(key(repo, path, sha), Err(error));
  }

  /// Inserts every `.yml` / `.yaml` directly in `<root>/.github/workflows/`
  /// as path `.github/workflows/<name>`. Returns how many were loaded.
  pub fn load_repo_dir(
    &mut self,
    repo: &RepoName,
    sha: &str,
    root: &Path,
  ) -> std::io::Result<usize> {
    let mut count = 0;
    for entry in std::fs::read_dir(root.join(".github/workflows"))? {
      let entry = entry?;
      let name = entry.file_name();
      let Some(name) = name.to_str() else { continue };
      if !(name.ends_with(".yml") || name.ends_with(".yaml")) || !entry.file_type()?.is_file() {
        continue;
      }
      let text = std::fs::read_to_string(entry.path())?;
      self.insert(repo, &format!(".github/workflows/{name}"), sha, text);
      count += 1;
    }
    Ok(count)
  }

  /// Every `(repo, path, sha)` asked for so far, in call order.
  pub fn requests(&self) -> Vec<(RepoName, String, String)> {
    self.log().clone()
  }

  fn log(&self) -> std::sync::MutexGuard<'_, Vec<Key>> {
    // A poisoned log is still a valid list of requests.
    self.requests.lock().unwrap_or_else(|e| e.into_inner())
  }
}

impl Source for MemorySource {
  fn file(
    &self,
    repo: &RepoName,
    path: &str,
    sha: &str,
  ) -> impl Future<Output = Result<String, SourceError>> + Send {
    let key = key(repo, path, sha);
    let result = self
      .files
      .get(&key)
      .cloned()
      .unwrap_or(Err(SourceError::NotFound));
    self.log().push(key);
    std::future::ready(result)
  }
}

fn key(repo: &RepoName, path: &str, sha: &str) -> Key {
  (repo.clone(), path.into(), sha.into())
}

#[cfg(test)]
mod tests {
  use super::*;
  use pollster::block_on;

  #[test]
  fn repo_name_parse() {
    let name = RepoName::parse("bojectify/gha-visualisation").unwrap();
    assert_eq!(name, RepoName::new("bojectify", "gha-visualisation"));
    assert_eq!(name.full_name(), "bojectify/gha-visualisation");
    for bad in ["a", "a/", "/b", "a/b/c", ""] {
      assert_eq!(RepoName::parse(bad), None, "{bad}");
    }
  }

  #[test]
  fn memory_source_returns_inserted_and_errors() {
    let repo = RepoName::new("o", "r");
    let mut source = MemorySource::new();
    source.insert(&repo, "a.yml", "s1", "text");
    source.insert_error(&repo, "b.yml", "s1", SourceError::NoAccess);

    assert_eq!(
      block_on(source.file(&repo, "a.yml", "s1")),
      Ok("text".into())
    );
    assert_eq!(
      block_on(source.file(&repo, "b.yml", "s1")),
      Err(SourceError::NoAccess)
    );
    assert_eq!(
      block_on(source.file(&repo, "a.yml", "s2")),
      Err(SourceError::NotFound)
    );
    let asked = |path: &str, sha: &str| (repo.clone(), path.to_string(), sha.to_string());
    assert_eq!(
      source.requests(),
      vec![
        asked("a.yml", "s1"),
        asked("b.yml", "s1"),
        asked("a.yml", "s2")
      ]
    );
  }

  #[test]
  fn load_repo_dir_reads_repo_workflows() {
    let repo = RepoName::new("bojectify", "gha-visualisation");
    let root = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
    let mut source = MemorySource::new();
    let count = source.load_repo_dir(&repo, "local", root).unwrap();
    assert!(count >= 10, "loaded {count}");
    let text = block_on(source.file(&repo, ".github/workflows/mock-merge.yml", "local")).unwrap();
    assert!(text.contains("name: Mock merge"));
  }
}
