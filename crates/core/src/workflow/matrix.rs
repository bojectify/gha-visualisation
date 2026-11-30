//! Matrices, worked out where the YAML writes them out.
//!
//! A matrix stays on its node rather than being split into copies; #19
//! matches API jobs to its combinations.

use serde::{Deserialize, Serialize};

use super::Value;
use super::file::{DimensionDef, EntriesDef, MatrixDef};

/// GitHub's per-job limit.
pub const MAX_COMBINATIONS: usize = 256;
/// The largest cartesian product built before `exclude`, so a hostile file
/// can't make us allocate millions of combinations.
pub const MAX_PRODUCT: usize = 65_536;
/// A bound on the steps `expand` may take (combinations × keys compared),
/// so a small hostile file can't take seconds or gigabytes. Real matrices
/// use a few thousand.
pub const MAX_WORK: u64 = 4_000_000;

/// One job's matrix values: original dimensions in order, then keys added
/// by `include` in the order first added.
pub type Combination = Vec<(String, Value)>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Matrix {
  None,
  Static(Vec<Combination>),
  /// Some part comes from an expression, so only the run knows the
  /// combinations. Everything written out is kept: #19 needs the keys in
  /// order to predict default names like `id (v1, v2)`.
  RuntimeOnly(RuntimeMatrix),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RuntimeMatrix {
  Whole {
    expression: String,
  },
  Partial {
    dimensions: Vec<(String, DimensionDef)>,
    include: EntriesDef,
    exclude: EntriesDef,
  },
}

/// Why a written-out matrix wasn't worked out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatrixError {
  /// More than [`MAX_COMBINATIONS`] jobs: this many.
  TooMany(usize),
  /// Working it out would take more than [`MAX_PRODUCT`] combinations
  /// before `exclude`, or more than [`MAX_WORK`] steps.
  TooComplex,
}

/// Works out a written-out matrix with GitHub's `exclude` / `include` rules.
pub fn expand(def: Option<&MatrixDef>) -> Result<Matrix, MatrixError> {
  let (dimensions, include, exclude) = match def {
    None => return Ok(Matrix::None),
    Some(MatrixDef::Expression(expression)) => {
      return Ok(Matrix::RuntimeOnly(RuntimeMatrix::Whole {
        expression: expression.clone(),
      }));
    }
    Some(MatrixDef::Map {
      dimensions,
      include,
      exclude,
    }) => (dimensions, include, exclude),
  };

  let written: Option<Vec<(&String, &Vec<Value>)>> = dimensions
    .iter()
    .map(|(key, dim)| match dim {
      DimensionDef::Values(values) => Some((key, values)),
      DimensionDef::Expression(_) => None,
    })
    .collect();
  let (Some(written), EntriesDef::Entries(include), EntriesDef::Entries(exclude)) =
    (written, include, exclude)
  else {
    return Ok(Matrix::RuntimeOnly(RuntimeMatrix::Partial {
      dimensions: dimensions.clone(),
      include: include.clone(),
      exclude: exclude.clone(),
    }));
  };

  // Bound the work before doing any: a few KB of YAML can otherwise ask for
  // gigabytes (a large product, many `exclude` entries, wide `include`s).
  let dims = written.len() as u64;
  let size = written
    .iter()
    .try_fold(1usize, |acc, (_, values)| acc.checked_mul(values.len()))
    .unwrap_or(usize::MAX);
  let exclude_keys: u64 = exclude.iter().map(|e| e.len() as u64).sum();
  if size > MAX_PRODUCT
    || work(&[size as u64, dims.max(1)]) > MAX_WORK
    || work(&[size as u64, exclude_keys, dims]) > MAX_WORK
  {
    return Err(MatrixError::TooComplex);
  }

  // Cartesian product, first dimension outermost. With no dimensions there
  // are no combinations, and each `include` entry becomes one.
  let mut combinations: Vec<Combination> = if written.is_empty() {
    vec![]
  } else {
    vec![vec![]]
  };
  for (key, values) in &written {
    combinations = combinations
      .iter()
      .flat_map(|c| {
        values.iter().map(move |v| {
          let mut next = c.clone();
          next.push(((*key).clone(), v.clone()));
          next
        })
      })
      .collect();
  }

  combinations.retain(|c| !exclude.iter().any(|entry| matches_all(c, entry)));
  // `include` can only add combinations.
  if combinations.len() > MAX_COMBINATIONS {
    return Err(MatrixError::TooMany(combinations.len()));
  }

  let include_keys: u64 = include.iter().map(|e| e.len() as u64).sum();
  if work(&[combinations.len() as u64, include_keys, dims + include_keys]) > MAX_WORK {
    return Err(MatrixError::TooComplex);
  }
  // Entries extend the original combinations (those left after `exclude`)
  // only; one that fits none of them is added as a new combination, which
  // later entries never extend.
  let original = written.len();
  let mut added: Vec<Combination> = Vec::new();
  for entry in include {
    let mut extended = false;
    if original > 0 {
      for c in combinations.iter_mut() {
        // Only the original dimensions block an entry; values added by an
        // earlier entry may be overwritten.
        let conflicts = c[..original]
          .iter()
          .any(|(k, v)| entry.iter().any(|(ek, ev)| ek == k && ev != v));
        if conflicts {
          continue;
        }
        for (ek, ev) in entry {
          match c.iter_mut().find(|(k, _)| k == ek) {
            Some(slot) => slot.1 = ev.clone(),
            None => c.push((ek.clone(), ev.clone())),
          }
        }
        extended = true;
      }
    }
    if !extended {
      added.push(entry.clone());
    }
  }
  combinations.extend(added);

  if combinations.len() > MAX_COMBINATIONS {
    return Err(MatrixError::TooMany(combinations.len()));
  }
  Ok(Matrix::Static(combinations))
}

/// The product of `factors`, saturating.
fn work(factors: &[u64]) -> u64 {
  factors.iter().fold(1u64, |acc, f| acc.saturating_mul(*f))
}

/// Every key/value of `entry` is in `combination`.
fn matches_all(combination: &Combination, entry: &[(String, Value)]) -> bool {
  entry
    .iter()
    .all(|(ek, ev)| combination.iter().any(|(k, v)| k == ek && v == ev))
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::workflow::file::{DimensionDef, MatrixDef};
  use crate::workflow::{FileRef, RepoName, ScalarKind, Value, parse_file};

  fn fr() -> FileRef {
    FileRef {
      repo: RepoName::new("o", "r"),
      path: "t.yml".into(),
      sha: "s".into(),
    }
  }

  /// The matrix of job `a`, written as a flow map or an expression.
  fn matrix(yaml: &str) -> MatrixDef {
    let text = format!("jobs:\n  a:\n    strategy:\n      matrix: {yaml}\n");
    let mut file = parse_file(&fr(), &text).unwrap();
    file.jobs.swap_remove("a").unwrap().matrix.unwrap()
  }

  fn statics(def: &MatrixDef) -> Vec<Combination> {
    match expand(Some(def)).unwrap() {
      Matrix::Static(combinations) => combinations,
      other => panic!("{other:?}"),
    }
  }

  /// Each combination as `key=text` pairs.
  fn texts(combinations: &[Combination]) -> Vec<Vec<String>> {
    combinations
      .iter()
      .map(|c| {
        c.iter()
          .map(|(k, v)| format!("{k}={}", v.scalar_text().unwrap()))
          .collect()
      })
      .collect()
  }

  #[test]
  fn lighthouse_matrix() {
    let text = include_str!("../../../../.github/workflows/mock-_env-tests.yml");
    let mut file = parse_file(&fr(), text).unwrap();
    let def = file.jobs.swap_remove("lighthouse").unwrap().matrix.unwrap();
    let pairs: Vec<(String, String)> = statics(&def)
      .iter()
      .map(|c| {
        assert_eq!(c.len(), 2);
        (
          c[0].1.scalar_text().unwrap().into(),
          c[1].1.scalar_text().unwrap().into(),
        )
      })
      .collect();
    // The order of LIGHTHOUSE in crates/core-testing/src/mock_merge.rs, from the real run.
    let expected = [
      ("aurora", "mobile, slow 4G"),
      ("aurora", "desktop"),
      ("basalt", "mobile, slow 4G"),
      ("basalt", "desktop"),
      ("cobalt", "mobile, slow 4G"),
      ("aurora", "tablet"),
    ];
    assert_eq!(pairs, expected.map(|(b, p)| (b.to_string(), p.to_string())));
  }

  #[test]
  fn include_extends_matching() {
    let combinations = statics(&matrix("{os: [a, b], include: [{os: a, extra: x}]}"));
    assert_eq!(
      texts(&combinations),
      [vec!["os=a", "extra=x"], vec!["os=b"]]
    );
  }

  #[test]
  fn include_can_overwrite_added_values() {
    let combinations = statics(&matrix("{os: [a], include: [{color: red}, {color: blue}]}"));
    assert_eq!(texts(&combinations), [vec!["os=a", "color=blue"]]);
  }

  #[test]
  fn include_only() {
    let combinations = statics(&matrix("{include: [{k: 1}, {k: 2}]}"));
    assert_eq!(texts(&combinations), [vec!["k=1"], vec!["k=2"]]);
  }

  #[test]
  fn exclude_partial_match() {
    let combinations = statics(&matrix("{a: [1, 2], b: [x, y], exclude: [{a: 1}]}"));
    assert_eq!(
      texts(&combinations),
      [vec!["a=2", "b=x"], vec!["a=2", "b=y"]]
    );
  }

  #[test]
  fn shard_matrix() {
    let combinations = statics(&matrix("{shard: [1, 2, 3, 4, 5, 6, 7, 8]}"));
    let shards: Vec<_> = combinations.iter().map(|c| c[0].1.clone()).collect();
    let expected: Vec<_> = (1..=8)
      .map(|n| Value::Scalar {
        kind: ScalarKind::Number,
        text: n.to_string(),
      })
      .collect();
    assert_eq!(shards, expected);
  }

  #[test]
  fn runtime_partial_keeps_written_parts() {
    let def = matrix("{brand: '${{ fromJSON(x) }}', node: [18, 20]}");
    let number = |n: &str| Value::Scalar {
      kind: ScalarKind::Number,
      text: n.into(),
    };
    assert_eq!(
      expand(Some(&def)),
      Ok(Matrix::RuntimeOnly(RuntimeMatrix::Partial {
        dimensions: vec![
          (
            "brand".into(),
            DimensionDef::Expression("${{ fromJSON(x) }}".into())
          ),
          (
            "node".into(),
            DimensionDef::Values(vec![number("18"), number("20")])
          ),
        ],
        include: EntriesDef::Entries(vec![]),
        exclude: EntriesDef::Entries(vec![]),
      }))
    );
  }

  #[test]
  fn runtime_whole() {
    assert_eq!(
      expand(Some(&matrix("${{ fromJSON(x) }}"))),
      Ok(Matrix::RuntimeOnly(RuntimeMatrix::Whole {
        expression: "${{ fromJSON(x) }}".into()
      }))
    );
  }

  fn values(n: usize) -> String {
    let items: Vec<String> = (0..n).map(|i| i.to_string()).collect();
    format!("[{}]", items.join(", "))
  }

  #[test]
  fn too_many_after_include() {
    let def = matrix(&format!("{{a: {}, b: {}}}", values(16), values(17)));
    assert_eq!(expand(Some(&def)), Err(MatrixError::TooMany(272)));
  }

  #[test]
  fn huge_product_rejected_early() {
    let dims: Vec<String> = (0..5).map(|d| format!("d{d}: {}", values(20))).collect();
    let def = matrix(&format!("{{{}}}", dims.join(", ")));
    assert_eq!(expand(Some(&def)), Err(MatrixError::TooComplex));
  }

  #[test]
  fn github_docs_include_example() {
    // "Expanding or adding matrix configurations" in GitHub's workflow syntax docs.
    let def = matrix(
      "{fruit: [apple, pear], animal: [cat, dog], include: [{color: green}, {color: pink, animal: cat}, {fruit: apple, shape: circle}, {fruit: banana}, {fruit: banana, animal: cat}]}",
    );
    assert_eq!(
      texts(&statics(&def)),
      [
        vec!["fruit=apple", "animal=cat", "color=pink", "shape=circle"],
        vec!["fruit=apple", "animal=dog", "color=green", "shape=circle"],
        vec!["fruit=pear", "animal=cat", "color=pink"],
        vec!["fruit=pear", "animal=dog", "color=green"],
        vec!["fruit=banana"],
        vec!["fruit=banana", "animal=cat"],
      ]
    );
  }

  #[test]
  fn include_never_merges_into_added_combinations() {
    let def = matrix("{os: [a], include: [{os: b, x: 1}, {os: b, y: 2}]}");
    assert_eq!(
      texts(&statics(&def)),
      [vec!["os=a"], vec!["os=b", "x=1"], vec!["os=b", "y=2"]]
    );
    let def = matrix("{os: [linux], node: [18], include: [{os: mac}, {extra: x}]}");
    assert_eq!(
      texts(&statics(&def)),
      [vec!["os=linux", "node=18", "extra=x"], vec!["os=mac"]]
    );
  }

  #[test]
  fn too_many_after_exclude_rejected_before_include() {
    let keys: Vec<String> = (0..1000).map(|k| format!("k{k}: x")).collect();
    let def = matrix(&format!(
      "{{a: {}, b: {}, include: [{{{}}}]}}",
      values(256),
      values(256),
      keys.join(", ")
    ));
    assert_eq!(expand(Some(&def)), Err(MatrixError::TooMany(65_536)));
  }

  #[test]
  fn exclude_work_is_bounded() {
    // 65,536 combinations checked against 255 entries, to leave 256.
    let entries: Vec<String> = (1..256).map(|k| format!("{{a: {k}}}")).collect();
    let def = matrix(&format!(
      "{{a: {}, b: {}, exclude: [{}]}}",
      values(256),
      values(256),
      entries.join(", ")
    ));
    assert_eq!(expand(Some(&def)), Err(MatrixError::TooComplex));
  }

  #[test]
  fn include_work_is_bounded() {
    let keys: Vec<String> = (0..1000).map(|k| format!("k{k}: x")).collect();
    let def = matrix(&format!(
      "{{a: {}, b: {}, include: [{{{}}}]}}",
      values(16),
      values(16),
      keys.join(", ")
    ));
    assert_eq!(expand(Some(&def)), Err(MatrixError::TooComplex));
  }

  #[test]
  fn none() {
    assert_eq!(expand(None), Ok(Matrix::None));
  }
}
