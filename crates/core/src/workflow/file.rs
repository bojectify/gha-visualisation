//! Reading one workflow file into typed structs.
//!
//! Only what the graph reads; unknown keys are ignored. Fields that can take
//! several shapes (`needs`, `environment`, `with`, `strategy`, `on`) are read
//! as span-carrying [`RawValue`]s and converted here, because
//! `serde-saphyr` 2.2's untagged enums fail on sequence variants.

use std::fmt;

use std::collections::HashSet;

use indexmap::{IndexMap, IndexSet};
use serde::Deserialize;
use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde_saphyr::Spanned;

use super::value::{RawValue, is_expression, resolve, source_text};
use super::{ErrorKind, FileRef, Value, WorkflowError};

/// Larger files are rejected before parsing.
pub const MAX_FILE_BYTES: usize = 1_048_576;

#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowFile {
  pub name: Option<String>,
  /// In file order.
  pub jobs: IndexMap<String, JobDef>,
  /// `on.workflow_call.inputs.<id>.default`; `None` for an input without one.
  pub input_defaults: IndexMap<String, Option<Value>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct JobDef {
  /// The line of the job's id.
  pub line: Option<u64>,
  pub name: Option<String>,
  /// In written order, duplicates removed.
  pub needs: Vec<String>,
  /// `if:` as text; a YAML bool becomes `true` / `false`.
  pub condition: Option<String>,
  pub uses: Option<String>,
  pub with: IndexMap<String, Value>,
  /// `strategy.matrix`.
  pub matrix: Option<MatrixDef>,
  /// A string, or the `name` of the map.
  pub environment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, Deserialize)]
pub enum MatrixDef {
  /// The whole `matrix:` is one expression.
  Expression(String),
  Map {
    /// In key order.
    dimensions: Vec<(String, DimensionDef)>,
    include: EntriesDef,
    exclude: EntriesDef,
  },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, Deserialize)]
pub enum DimensionDef {
  Values(Vec<Value>),
  Expression(String),
}

/// `include` or `exclude`. Absent is `Entries(vec![])`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, Deserialize)]
pub enum EntriesDef {
  Entries(Vec<Vec<(String, Value)>>),
  Expression(String),
}

#[derive(Deserialize)]
struct RawFile {
  name: Option<String>,
  on: Option<Spanned<RawValue>>,
  jobs: Option<RawJobs>,
}

#[derive(Deserialize)]
struct RawJob {
  name: Option<String>,
  needs: Option<Spanned<RawValue>>,
  #[serde(rename = "if")]
  condition: Option<String>,
  uses: Option<String>,
  with: Option<Spanned<RawValue>>,
  strategy: Option<Spanned<RawValue>>,
  environment: Option<Spanned<RawValue>>,
}

/// `jobs`, keeping file order and the line of each job id.
struct RawJobs(Vec<(Spanned<String>, RawJob)>);

impl<'de> Deserialize<'de> for RawJobs {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    struct JobsVisitor;
    impl<'de> Visitor<'de> for JobsVisitor {
      type Value = RawJobs;
      fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a map of jobs")
      }
      fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<RawJobs, A::Error> {
        let mut jobs: Vec<(Spanned<String>, RawJob)> = Vec::new();
        let mut seen = HashSet::new();
        while let Some(id) = map.next_key::<Spanned<String>>()? {
          // serde-saphyr rejects duplicate keys already; this keeps it so.
          if !seen.insert(id.value.clone()) {
            return Err(de::Error::custom(format!(
              "duplicate job id `{}`",
              id.value
            )));
          }
          jobs.push((id, map.next_value()?));
        }
        Ok(RawJobs(jobs))
      }
    }
    deserializer.deserialize_map(JobsVisitor)
  }
}

/// Parses one workflow file. Checks only what reading needs; `needs`,
/// cycles and matrix sizes are checked when the graph is built.
pub fn parse_file(file: &FileRef, text: &str) -> Result<WorkflowFile, WorkflowError> {
  let error = |line, kind| WorkflowError {
    file: file.clone(),
    line,
    kind,
  };
  if text.len() > MAX_FILE_BYTES {
    return Err(error(
      None,
      ErrorKind::TooLarge {
        bytes: text.len(),
        limit: MAX_FILE_BYTES,
      },
    ));
  }
  let raw: RawFile = serde_saphyr::from_str(text).map_err(|e| {
    error(
      e.location().map(|l| l.line()),
      ErrorKind::InvalidYaml {
        message: yaml_message(&e.to_string()),
      },
    )
  })?;
  let invalid = |shape: Shape| {
    error(
      Some(shape.line),
      ErrorKind::InvalidYaml {
        message: shape.message,
      },
    )
  };

  let mut jobs = IndexMap::new();
  for (id, job) in raw.jobs.map(|j| j.0).unwrap_or_default() {
    let def = job_def(id.referenced.line(), job, text).map_err(invalid)?;
    jobs.insert(id.value, def);
  }
  if jobs.is_empty() {
    return Err(error(None, ErrorKind::NoJobs));
  }
  Ok(WorkflowFile {
    name: raw.name,
    jobs,
    input_defaults: raw
      .on
      .map(|on| input_defaults(&on, text))
      .unwrap_or_default(),
  })
}

/// The first line of a parser error, without its `error:` and position
/// prefixes (the line is reported separately).
fn yaml_message(full: &str) -> String {
  let first = full.lines().next().unwrap_or_default();
  let first = first.strip_prefix("error: ").unwrap_or(first);
  let without_position = first
    .strip_prefix("line ")
    .and_then(|rest| rest.split_once(": "))
    .filter(|(position, _)| position.contains("column"))
    .map(|(_, message)| message);
  let message = without_position.unwrap_or(first);
  // Advice to the developer calling the parser, not to the reader.
  let message = message
    .split_once(", set DuplicateKeyPolicy")
    .map_or(message, |(m, _)| m);
  message.trim().to_string()
}

/// A value with the wrong shape, and where it is.
struct Shape {
  line: u64,
  message: String,
}

fn shape(raw: &Spanned<RawValue>, message: &str) -> Shape {
  Shape {
    line: raw.referenced.line(),
    message: message.into(),
  }
}

fn job_def(line: u64, job: RawJob, src: &str) -> Result<JobDef, Shape> {
  Ok(JobDef {
    line: Some(line),
    name: job.name,
    needs: job
      .needs
      .as_ref()
      .map(|n| needs(n, src))
      .transpose()?
      .unwrap_or_default(),
    condition: job.condition,
    uses: job.uses,
    with: job
      .with
      .as_ref()
      .map(|w| with(w, src))
      .transpose()?
      .unwrap_or_default(),
    matrix: job
      .strategy
      .as_ref()
      .map(|s| matrix(s, src))
      .transpose()?
      .flatten(),
    environment: job
      .environment
      .as_ref()
      .map(|e| environment(e, src))
      .transpose()?
      .flatten(),
  })
}

/// The text of a scalar other than null, as written: `y` and `on` are job
/// ids to GitHub, not YAML 1.1 bools, and `0x10` isn't `16`.
fn text(raw: &Spanned<RawValue>, src: &str) -> Option<String> {
  match &raw.value {
    RawValue::Str(s) => Some(s.clone()),
    RawValue::Number(parsed) => Some(source_text(raw, src).unwrap_or(parsed).to_string()),
    RawValue::Bool(b) => Some(source_text(raw, src).map_or_else(|| b.to_string(), str::to_string)),
    _ => None,
  }
}

fn needs(raw: &Spanned<RawValue>, src: &str) -> Result<Vec<String>, Shape> {
  const MESSAGE: &str = "`needs` must be a job id or a list of job ids";
  let ids = match &raw.value {
    RawValue::Null => vec![],
    RawValue::Seq(items) => items
      .iter()
      .map(|i| text(i, src).ok_or_else(|| shape(i, MESSAGE)))
      .collect::<Result<_, _>>()?,
    _ => vec![text(raw, src).ok_or_else(|| shape(raw, MESSAGE))?],
  };
  let ids: IndexSet<String> = ids.into_iter().collect();
  Ok(ids.into_iter().collect())
}

fn environment(raw: &Spanned<RawValue>, src: &str) -> Result<Option<String>, Shape> {
  const MESSAGE: &str = "`environment` must be a name or a map with a `name`";
  match &raw.value {
    RawValue::Null => Ok(None),
    RawValue::Map(entries) => entries
      .iter()
      .find(|(k, _)| k == "name")
      .and_then(|(_, v)| text(v, src))
      .map(Some)
      .ok_or_else(|| shape(raw, MESSAGE)),
    _ => text(raw, src).map(Some).ok_or_else(|| shape(raw, MESSAGE)),
  }
}

fn with(raw: &Spanned<RawValue>, src: &str) -> Result<IndexMap<String, Value>, Shape> {
  match &raw.value {
    RawValue::Null => Ok(IndexMap::new()),
    RawValue::Map(entries) => Ok(
      entries
        .iter()
        .map(|(k, v)| (k.clone(), resolve(v, src)))
        .collect(),
    ),
    _ => Err(shape(raw, "`with` must be a map")),
  }
}

fn entry<'a>(raw: &'a Spanned<RawValue>, key: &str) -> Option<&'a Spanned<RawValue>> {
  match &raw.value {
    RawValue::Map(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
    _ => None,
  }
}

/// `strategy.matrix`, if there is one.
fn matrix(strategy: &Spanned<RawValue>, src: &str) -> Result<Option<MatrixDef>, Shape> {
  if !matches!(strategy.value, RawValue::Map(_) | RawValue::Null) {
    return Err(shape(strategy, "`strategy` must be a map"));
  }
  let Some(raw) = entry(strategy, "matrix") else {
    return Ok(None);
  };
  match &raw.value {
    RawValue::Null => Ok(None),
    RawValue::Str(s) if is_expression(s) => Ok(Some(MatrixDef::Expression(s.clone()))),
    RawValue::Map(keys) => {
      let mut dimensions = Vec::new();
      let mut include = EntriesDef::Entries(vec![]);
      let mut exclude = EntriesDef::Entries(vec![]);
      for (key, value) in keys {
        match key.as_str() {
          "include" => include = entries(value, src)?,
          "exclude" => exclude = entries(value, src)?,
          _ => dimensions.push((key.clone(), dimension(value, src)?)),
        }
      }
      Ok(Some(MatrixDef::Map {
        dimensions,
        include,
        exclude,
      }))
    }
    _ => Err(shape(raw, "`matrix` must be a map or an expression")),
  }
}

fn dimension(raw: &Spanned<RawValue>, src: &str) -> Result<DimensionDef, Shape> {
  match &raw.value {
    RawValue::Seq(items) => Ok(DimensionDef::Values(
      items.iter().map(|i| resolve(i, src)).collect(),
    )),
    RawValue::Str(s) if is_expression(s) => Ok(DimensionDef::Expression(s.clone())),
    _ => Err(shape(
      raw,
      "a matrix dimension must be a list or an expression",
    )),
  }
}

fn entries(raw: &Spanned<RawValue>, src: &str) -> Result<EntriesDef, Shape> {
  const MESSAGE: &str = "`include` and `exclude` must be lists of maps, or an expression";
  match &raw.value {
    RawValue::Null => Ok(EntriesDef::Entries(vec![])),
    RawValue::Str(s) if is_expression(s) => Ok(EntriesDef::Expression(s.clone())),
    RawValue::Seq(items) => items
      .iter()
      .map(|item| match &item.value {
        RawValue::Map(pairs) => Ok(
          pairs
            .iter()
            .map(|(k, v)| (k.clone(), resolve(v, src)))
            .collect(),
        ),
        _ => Err(shape(item, MESSAGE)),
      })
      .collect::<Result<_, _>>()
      .map(EntriesDef::Entries),
    _ => Err(shape(raw, MESSAGE)),
  }
}

/// `on.workflow_call.inputs.<id>.default`. Any other shape of `on` has none.
fn input_defaults(on: &Spanned<RawValue>, src: &str) -> IndexMap<String, Option<Value>> {
  let inputs = entry(on, "workflow_call").and_then(|call| entry(call, "inputs"));
  let Some(Spanned {
    value: RawValue::Map(inputs),
    ..
  }) = inputs
  else {
    return IndexMap::new();
  };
  inputs
    .iter()
    .map(|(id, def)| (id.clone(), entry(def, "default").map(|d| resolve(d, src))))
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::workflow::{ErrorKind, RepoName, ScalarKind, Value};

  fn fr() -> FileRef {
    FileRef {
      repo: RepoName::new("o", "r"),
      path: ".github/workflows/t.yml".into(),
      sha: "abc1234567".into(),
    }
  }

  fn parse(text: &str) -> WorkflowFile {
    parse_file(&fr(), text).unwrap()
  }

  fn parse_err(text: &str) -> WorkflowError {
    parse_file(&fr(), text).unwrap_err()
  }

  fn job(text: &str) -> JobDef {
    parse(text).jobs.swap_remove("a").unwrap()
  }

  fn sc(kind: ScalarKind, text: &str) -> Value {
    Value::Scalar {
      kind,
      text: text.into(),
    }
  }

  #[test]
  fn scalars_keep_source_text() {
    let a = job(
      "jobs:\n  a:\n    strategy:\n      matrix:\n        v: [3.10, '3.10', 0x1F, true, \"a, b\", ~]\n",
    );
    let values = vec![
      sc(ScalarKind::Number, "3.10"),
      sc(ScalarKind::String, "3.10"),
      sc(ScalarKind::Number, "0x1F"),
      sc(ScalarKind::Bool, "true"),
      sc(ScalarKind::String, "a, b"),
      sc(ScalarKind::Null, "~"),
    ];
    assert_eq!(
      a.matrix,
      Some(MatrixDef::Map {
        dimensions: vec![("v".into(), DimensionDef::Values(values))],
        include: EntriesDef::Entries(vec![]),
        exclude: EntriesDef::Entries(vec![]),
      })
    );
  }

  #[test]
  fn alias_scalar_keeps_anchor_text() {
    let a = job("jobs:\n  a:\n    uses: ./x.yml\n    with: {a: &x 1.50, b: *x}\n");
    assert_eq!(a.with["a"], sc(ScalarKind::Number, "1.50"));
    assert_eq!(a.with["b"], sc(ScalarKind::Number, "1.50"));
  }

  #[test]
  fn crlf_file_parses_like_lf() {
    let lf = "name: CI\njobs:\n  a:\n    name: First\n    environment: dev\n  b:\n    needs: [a]\n    if: ${{ always() }}\n    strategy:\n      matrix:\n        n: [1.0, x]\n";
    let crlf = lf.replace('\n', "\r\n");
    assert_eq!(parse(&crlf), parse(lf));
  }

  #[test]
  fn needs_string_list_and_duplicates() {
    assert_eq!(job("jobs:\n  a:\n    needs: b\n").needs, vec!["b"]);
    assert_eq!(
      job("jobs:\n  a:\n    needs: [b, c, b]\n").needs,
      vec!["b", "c"]
    );
    assert_eq!(
      job("jobs:\n  a:\n    needs: []\n").needs,
      Vec::<String>::new()
    );
    let err = parse_err("jobs:\n  a:\n    needs: {b: 1}\n");
    assert!(matches!(err.kind, ErrorKind::InvalidYaml { .. }), "{err:?}");
    assert_eq!(err.line, Some(3));
  }

  #[test]
  fn if_bool_is_text() {
    assert_eq!(
      job("jobs:\n  a:\n    if: true\n").condition.as_deref(),
      Some("true")
    );
  }

  #[test]
  fn environment_string_and_map() {
    assert_eq!(
      job("jobs:\n  a:\n    environment: dev\n")
        .environment
        .as_deref(),
      Some("dev")
    );
    let map = job("jobs:\n  a:\n    environment: {name: prod, url: https://x}\n");
    assert_eq!(map.environment.as_deref(), Some("prod"));
  }

  #[test]
  fn matrix_shapes() {
    let whole = job("jobs:\n  a:\n    strategy:\n      matrix: ${{ fromJSON(x) }}\n");
    assert_eq!(
      whole.matrix,
      Some(MatrixDef::Expression("${{ fromJSON(x) }}".into()))
    );

    let mixed = job(
      "jobs:\n  a:\n    strategy:\n      matrix:\n        os: [linux]\n        brand: ${{ fromJSON(b) }}\n        include:\n          - os: mac\n        exclude: ${{ e }}\n",
    );
    assert_eq!(
      mixed.matrix,
      Some(MatrixDef::Map {
        dimensions: vec![
          (
            "os".into(),
            DimensionDef::Values(vec![Value::string("linux")])
          ),
          (
            "brand".into(),
            DimensionDef::Expression("${{ fromJSON(b) }}".into())
          ),
        ],
        include: EntriesDef::Entries(vec![vec![("os".into(), Value::string("mac"))]]),
        exclude: EntriesDef::Expression("${{ e }}".into()),
      })
    );
  }

  #[test]
  fn input_defaults_read_from_workflow_call() {
    let file = parse(
      "on: {workflow_call: {inputs: {scale: {type: string, default: fixture}, env: {type: string, required: true}}}}\njobs:\n  a: {}\n",
    );
    assert_eq!(file.input_defaults["scale"], Some(Value::string("fixture")));
    assert_eq!(file.input_defaults["env"], None);
    assert_eq!(file.input_defaults.len(), 2);
    assert!(
      parse("on: push\njobs:\n  a: {}\n")
        .input_defaults
        .is_empty()
    );
  }

  #[test]
  fn anchors_resolve() {
    let file = parse(
      "jobs:\n  a:\n    steps:\n      - &sleep\n        name: Sleep\n        run: sleep 1\n  b:\n    needs: a\n    steps:\n      - *sleep\n",
    );
    assert_eq!(file.jobs.keys().collect::<Vec<_>>(), ["a", "b"]);
    assert_eq!(file.jobs["a"].line, Some(2));
    assert_eq!(file.jobs["b"].line, Some(7));
  }

  #[test]
  fn invalid_yaml_has_line() {
    let err = parse_err("jobs:\n  a: [\n");
    assert!(matches!(err.kind, ErrorKind::InvalidYaml { .. }), "{err:?}");
    assert_eq!(err.line, Some(2));
  }

  #[test]
  fn duplicate_job_ids_rejected() {
    let err = parse_err("jobs:\n  a: {}\n  a: {}\n");
    assert_eq!(err.line, Some(3));
    match err.kind {
      // The parser's advice is for developers, not for someone reading the UI.
      ErrorKind::InvalidYaml { message } => assert_eq!(message, "duplicate mapping key: a"),
      other => panic!("{other:?}"),
    }
  }

  #[test]
  fn bool_like_ids_keep_their_text() {
    let file =
      parse("jobs:\n  y: {}\n  on: {}\n  a:\n    needs: [y, on, 0x10]\n    environment: on\n");
    assert_eq!(file.jobs["a"].needs, ["y", "on", "0x10"]);
    assert_eq!(file.jobs["a"].environment.as_deref(), Some("on"));
    assert!(file.jobs.contains_key("on"));
  }

  #[test]
  fn many_jobs_and_needs_parse_in_linear_time() {
    let n = 40_000;
    let mut text = String::from("jobs:\n");
    for i in 0..n {
      text.push_str(&format!("  j{i}: {{}}\n"));
    }
    let needs: Vec<String> = (0..n).map(|i| format!("j{i}")).collect();
    text.push_str(&format!("  last:\n    needs: [{}]\n", needs.join(", ")));
    let started = std::time::Instant::now();
    let file = parse(&text);
    assert_eq!(file.jobs.len(), n + 1);
    assert_eq!(file.jobs["last"].needs.len(), n);
    // Quadratic checks take tens of seconds here; linear ones well under one.
    assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
  }

  #[test]
  fn no_jobs() {
    assert_eq!(parse_err("name: x\n").kind, ErrorKind::NoJobs);
    assert_eq!(parse_err("jobs: {}\n").kind, ErrorKind::NoJobs);
  }

  #[test]
  fn too_large() {
    let text = "#".repeat(MAX_FILE_BYTES + 1);
    assert_eq!(
      parse_err(&text).kind,
      ErrorKind::TooLarge {
        bytes: MAX_FILE_BYTES + 1,
        limit: MAX_FILE_BYTES
      }
    );
  }

  #[test]
  fn alias_bomb_rejected() {
    let mut text = String::from("a0: &a0 [x, x, x, x, x, x, x, x, x, x]\n");
    for i in 1..10 {
      let refs = vec![format!("*a{}", i - 1); 10].join(", ");
      text.push_str(&format!("a{i}: &a{i} [{refs}]\n"));
    }
    text.push_str("jobs:\n  a:\n    with: *a9\n");
    let err = parse_err(&text);
    match err.kind {
      ErrorKind::InvalidYaml { message } => assert!(message.contains("budget"), "{message}"),
      other => panic!("{other:?}"),
    }
  }
}
