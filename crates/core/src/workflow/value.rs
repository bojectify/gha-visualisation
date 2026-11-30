//! YAML values that keep their source text.
//!
//! `3.10` and `'3.10'` must stay apart, and the number must stay `3.10`,
//! until a real run shows how GitHub renders it (#19). So scalars keep the
//! text as written plus their kind.

use std::fmt;

use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_saphyr::Spanned;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScalarKind {
  String,
  Number,
  Bool,
  Null,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Value {
  /// `text` is the decoded value for strings, and the source text otherwise.
  Scalar {
    kind: ScalarKind,
    text: String,
  },
  List(Vec<Value>),
  /// Keys in file order.
  Map(Vec<(String, Value)>),
}

impl Value {
  pub fn string(text: &str) -> Self {
    Value::Scalar {
      kind: ScalarKind::String,
      text: text.into(),
    }
  }

  pub fn scalar_text(&self) -> Option<&str> {
    match self {
      Value::Scalar { text, .. } => Some(text),
      _ => None,
    }
  }

  /// A string containing `${{`, so only known at run time.
  pub fn is_expression(&self) -> bool {
    matches!(self, Value::Scalar { kind: ScalarKind::String, text } if is_expression(text))
  }
}

pub(crate) fn is_expression(text: &str) -> bool {
  text.contains("${{")
}

/// Any YAML node, before conversion. Children carry their spans, so a
/// scalar's source text and a wrong shape's line can be found later.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RawValue {
  Str(String),
  Bool(bool),
  Number(String),
  Null,
  Seq(Vec<Spanned<RawValue>>),
  Map(Vec<(String, Spanned<RawValue>)>),
}

impl<'de> Deserialize<'de> for RawValue {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    deserializer.deserialize_any(RawVisitor)
  }
}

struct RawVisitor;

impl<'de> Visitor<'de> for RawVisitor {
  type Value = RawValue;

  fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
    f.write_str("any YAML value")
  }

  fn visit_bool<E: de::Error>(self, v: bool) -> Result<RawValue, E> {
    Ok(RawValue::Bool(v))
  }
  fn visit_i64<E: de::Error>(self, v: i64) -> Result<RawValue, E> {
    Ok(RawValue::Number(v.to_string()))
  }
  fn visit_u64<E: de::Error>(self, v: u64) -> Result<RawValue, E> {
    Ok(RawValue::Number(v.to_string()))
  }
  fn visit_i128<E: de::Error>(self, v: i128) -> Result<RawValue, E> {
    Ok(RawValue::Number(v.to_string()))
  }
  fn visit_u128<E: de::Error>(self, v: u128) -> Result<RawValue, E> {
    Ok(RawValue::Number(v.to_string()))
  }
  fn visit_f64<E: de::Error>(self, v: f64) -> Result<RawValue, E> {
    Ok(RawValue::Number(v.to_string()))
  }
  fn visit_str<E: de::Error>(self, v: &str) -> Result<RawValue, E> {
    Ok(RawValue::Str(v.into()))
  }
  fn visit_string<E: de::Error>(self, v: String) -> Result<RawValue, E> {
    Ok(RawValue::Str(v))
  }
  fn visit_unit<E: de::Error>(self) -> Result<RawValue, E> {
    Ok(RawValue::Null)
  }
  fn visit_none<E: de::Error>(self) -> Result<RawValue, E> {
    Ok(RawValue::Null)
  }
  fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<RawValue, D::Error> {
    RawValue::deserialize(d)
  }
  fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<RawValue, A::Error> {
    let mut items = Vec::new();
    while let Some(item) = seq.next_element()? {
      items.push(item);
    }
    Ok(RawValue::Seq(items))
  }
  fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<RawValue, A::Error> {
    let mut entries = Vec::new();
    while let Some(key) = map.next_key::<String>()? {
      entries.push((key, map.next_value()?));
    }
    Ok(RawValue::Map(entries))
  }
}

/// Converts a raw node. Numbers, bools and nulls take their text from `src`
/// at the node's definition (the anchor, for an alias); the parsed value is
/// the fallback if the span is unavailable.
pub(crate) fn resolve(raw: &Spanned<RawValue>, src: &str) -> Value {
  let scalar = |kind, parsed: &str| Value::Scalar {
    kind,
    text: source_text(raw, src).unwrap_or(parsed).to_string(),
  };
  match &raw.value {
    RawValue::Str(s) => Value::string(s),
    RawValue::Bool(b) => scalar(ScalarKind::Bool, if *b { "true" } else { "false" }),
    RawValue::Number(n) => scalar(ScalarKind::Number, n),
    RawValue::Null => scalar(ScalarKind::Null, ""),
    RawValue::Seq(items) => Value::List(items.iter().map(|i| resolve(i, src)).collect()),
    RawValue::Map(entries) => Value::Map(
      entries
        .iter()
        .map(|(k, v)| (k.clone(), resolve(v, src)))
        .collect(),
    ),
  }
}

pub(crate) fn source_text<'a>(raw: &Spanned<RawValue>, src: &'a str) -> Option<&'a str> {
  let span = raw.defined.span();
  let start = usize::try_from(span.byte_offset()?).ok()?;
  let len = usize::try_from(span.byte_len()?).ok()?;
  src.get(start..start.checked_add(len)?)
}
