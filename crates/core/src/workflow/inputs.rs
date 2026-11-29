//! Filling in plain `${{ inputs.x }}` in called workflows.
//!
//! Without this, all four mock gates read `mock-${{ inputs.environment }}`
//! and can't be told apart until the run reaches them. Nothing else is
//! evaluated.

use std::collections::HashMap;

use indexmap::IndexMap;

use super::{ScalarKind, Value};

/// A called file's input values that are known before the run.
pub type Bindings = HashMap<String, String>;

/// Binds a called file's inputs, in order of preference:
/// 1. the caller's `with:` value, if it's a literal;
/// 2. else, if it's exactly `${{ inputs.y }}` and `y` is bound in the
///    caller, that value;
/// 3. else, if `with:` doesn't set it, a literal `default`;
/// 4. else, unbound.
pub fn bind(
  with: &IndexMap<String, Value>,
  caller: &Bindings,
  defaults: &IndexMap<String, Option<Value>>,
) -> Bindings {
  let mut bound = Bindings::new();
  for (id, value) in with {
    let known = literal(value).or_else(|| {
      let text = value.scalar_text().filter(|_| value.is_expression())?;
      caller.get(plain_input(text.trim())?).cloned()
    });
    if let Some(known) = known {
      bound.insert(id.clone(), known);
    }
  }
  for (id, default) in defaults {
    if with.contains_key(id) {
      continue;
    }
    if let Some(known) = default.as_ref().and_then(literal) {
      bound.insert(id.clone(), known);
    }
  }
  bound
}

/// The longest text `substitute` produces. Past this it returns the text as
/// written, so a long input repeated in a name can't take gigabytes.
pub const MAX_SUBSTITUTED: usize = 1024;

/// Replaces each `${{ inputs.<id> }}` (any whitespace inside the braces)
/// whose id is bound. Leaves everything else as written, and everything if
/// the result would pass [`MAX_SUBSTITUTED`] bytes.
pub fn substitute(text: &str, bindings: &Bindings) -> String {
  let mut out = String::with_capacity(text.len());
  let mut rest = text;
  while let Some(start) = rest.find("${{") {
    let Some(len) = rest[start..].find("}}").map(|end| end + 2) else {
      break;
    };
    let whole = &rest[start..start + len];
    out.push_str(&rest[..start]);
    match plain_input(whole).and_then(|id| bindings.get(id)) {
      Some(value) => out.push_str(value),
      None => out.push_str(whole),
    }
    if out.len() > MAX_SUBSTITUTED {
      return text.to_string();
    }
    rest = &rest[start + len..];
  }
  out.push_str(rest);
  out
}

/// The text of a string, number or bool that isn't an expression.
fn literal(value: &Value) -> Option<String> {
  match value {
    Value::Scalar {
      kind: ScalarKind::Bool,
      text,
    } => Some(text.to_lowercase()),
    Value::Scalar {
      kind: ScalarKind::Number,
      text,
    } => Some(text.clone()),
    Value::Scalar {
      kind: ScalarKind::String,
      text,
    } if !value.is_expression() => Some(text.clone()),
    _ => None,
  }
}

/// `x` if `expression` is exactly `${{ inputs.x }}`.
fn plain_input(expression: &str) -> Option<&str> {
  let inner = expression.strip_prefix("${{")?.strip_suffix("}}")?.trim();
  let id = inner.strip_prefix("inputs.")?;
  let valid = !id.is_empty()
    && id
      .chars()
      .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
  valid.then_some(id)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::workflow::{ScalarKind, Value};

  fn scalar(kind: ScalarKind, text: &str) -> Value {
    Value::Scalar {
      kind,
      text: text.into(),
    }
  }

  fn bindings(pairs: &[(&str, &str)]) -> Bindings {
    pairs
      .iter()
      .map(|(k, v)| (k.to_string(), v.to_string()))
      .collect()
  }

  #[test]
  fn bind_literal_passthrough_default_unbound() {
    let with: IndexMap<String, Value> = [
      ("environment", Value::string("develop")),
      ("flag", scalar(ScalarKind::Bool, "True")),
      ("n", scalar(ScalarKind::Number, "3.10")),
      ("passed", Value::string("${{ inputs.environment }}")),
      ("runtime", Value::string("${{ needs.plan.outputs.brands }}")),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    let defaults: IndexMap<String, Option<Value>> = [
      ("scale".to_string(), Some(Value::string("fixture"))),
      ("brand".to_string(), None),
    ]
    .into_iter()
    .collect();

    let bound = bind(&with, &bindings(&[("environment", "staging")]), &defaults);
    assert_eq!(
      bound,
      bindings(&[
        ("environment", "develop"),
        ("flag", "true"),
        ("n", "3.10"),
        ("passed", "staging"),
        ("scale", "fixture"),
      ])
    );
  }

  #[test]
  fn with_overrides_default() {
    let with: IndexMap<String, Value> = [("scale".to_string(), Value::string("demo"))].into();
    let defaults: IndexMap<String, Option<Value>> =
      [("scale".to_string(), Some(Value::string("fixture")))].into();
    assert_eq!(
      bind(&with, &Bindings::new(), &defaults),
      bindings(&[("scale", "demo")])
    );
  }

  #[test]
  fn substitute_output_is_capped() {
    let b = bindings(&[("x", &"x".repeat(100_000))]);
    let text = "${{inputs.x}}".repeat(2_000);
    assert_eq!(substitute(&text, &b), text);
    let short = bindings(&[("x", "prod")]);
    assert_eq!(substitute("mock-${{ inputs.x }}", &short), "mock-prod");
  }

  #[test]
  fn substitute_cases() {
    let b = bindings(&[("environment", "prod"), ("a", "1"), ("b", "2")]);
    assert_eq!(
      substitute("mock-${{ inputs.environment }}", &b),
      "mock-prod"
    );
    assert_eq!(
      substitute("Monitor ${{inputs.environment}}", &b),
      "Monitor prod"
    );
    let unbound = "e2e (${{ inputs.brand }}, ${{ matrix.shard }}/8)";
    assert_eq!(substitute(unbound, &b), unbound);
    assert_eq!(substitute("${{ inputs.a }}-${{ inputs.b }}", &b), "1-2");
    let compared = "${{ inputs.environment == 'prod' }}";
    assert_eq!(substitute(compared, &b), compared);
    assert_eq!(substitute("open ${{ inputs.a", &b), "open ${{ inputs.a");
  }
}
