//! The job names of the mock pipeline's `Mock merge` workflow
//! (`.github/workflows/mock-merge.yml`), built from its structure.

const ENVIRONMENTS: [&str; 4] = ["develop", "staging", "preprod", "prod"];
const TESTED: [&str; 2] = ["develop", "staging"];
const MONITORED: [&str; 3] = ["staging", "preprod", "prod"];
const GATED: [&str; 2] = ["preprod", "prod"];
const SHARDS: u32 = 8;
/// Lighthouse uses a fixed matrix (with an exclude and an include), whatever
/// the `brands` input says. Note the comma inside "mobile, slow 4G".
const LIGHTHOUSE: [(&str, &str); 6] = [
  ("aurora", "mobile, slow 4G"),
  ("aurora", "desktop"),
  ("basalt", "mobile, slow 4G"),
  ("basalt", "desktop"),
  ("cobalt", "mobile, slow 4G"),
  ("aurora", "tablet"),
];

/// Every job name of a full, successful Mock merge run with these `brands`,
/// in no particular order. With all three brands that's the 116 names of run
/// 46156467562 (checked in `tests/builders.rs` against the real capture):
/// <https://github.com/bojectify/gha-visualisation/actions/runs/46156467562>
///
/// Names repeat on purpose: the preprod and prod smoke jobs are both
/// `smoke ({brand})`.
pub fn mock_merge_job_names(brands: &[&str]) -> Vec<String> {
  let mut names: Vec<String> = ["Plan", "check-skip-labels", "lint", "typecheck", "unit"]
    .map(String::from)
    .to_vec();
  for brand in brands {
    names.push(format!("Fetch dictionary keys ({brand})"));
  }
  for shard in 1..=SHARDS {
    names.push(format!("Component tests / storybook ({shard}/{SHARDS})"));
  }
  for env in ENVIRONMENTS {
    for brand in brands {
      for step in ["apply", "verify"] {
        names.push(format!("Deploy {env} / deploy ({brand}) / {step}"));
      }
    }
  }
  for env in TESTED {
    for brand in brands {
      for shard in 1..=SHARDS {
        names.push(format!(
          "Test {env} / e2e ({brand}) / e2e ({brand}, {shard}/{SHARDS})"
        ));
      }
    }
    for (brand, profile) in LIGHTHOUSE {
      names.push(format!("Test {env} / lighthouse ({brand}, {profile})"));
    }
    names.push(format!("Test {env} / Load test"));
  }
  for env in MONITORED {
    names.push(format!("Monitor {env} / Monitor {env}"));
    names.push(format!("Monitor {env} / Automatic rollback"));
  }
  for _env in GATED {
    for brand in brands {
      names.push(format!("smoke ({brand})"));
    }
  }
  names.push("Report / Collect".into());
  names.push("Report / publish".into());
  names
}
