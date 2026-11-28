//! Builders for GitHub Actions test data: runs, jobs, approvals and pages.
//!
//! Only compiled for tests (`cfg(test)`) or with the `test-support` feature,
//! which `gha-core` turns on for its own integration tests. It never reaches
//! a release build, `gha-desktop` or `gha-ffi`.
//!
//! # Writing a test
//!
//! Start from a builder with realistic defaults and set only what the test is
//! about:
//!
//! ```
//! use gha_core::testing::{job, pages, run};
//!
//! let jobs = vec![
//!   job("Plan").build(),
//!   job("Test develop / e2e (basalt) / e2e (basalt, 3/8)").failed().build(),
//!   job("Deploy staging / deploy (aurora) / apply").skipped().build(),
//! ];
//! let run = run().failed().build();
//! let first_page = &pages(&jobs, 100)[0];
//! # assert_eq!(first_page.jobs.len(), 3);
//! # assert_eq!(run.run_attempt, 1);
//! ```
//!
//! # Adding a case
//!
//! - Ordinary states (queued, running, failed, skipped, a later attempt) are
//!   builder methods; add one to [`JobBuilder`] or [`RunBuilder`] if missing.
//! - Anything GitHub does that you wouldn't guess (a quirk) gets a named
//!   function with a doc comment linking to the real run that showed it, like
//!   [`skipped_matrix_caller`]. Don't add a quirk nobody has seen in a real run.
//!
//! # Real captures and refreshing them
//!
//! The defaults and quirks here are checked against two real captures in
//! `crates/core/tests/fixtures/` by `tests/github_contract.rs` and
//! `tests/builders.rs`. To refresh them, run the mock pipeline (see
//! `docs/mock-pipeline.md`) and capture:
//!
//! ```text
//! python3 -I scripts/capture-fixture.py <happy-path run URL> --name merge-happy-path --force
//! python3 -I scripts/capture-fixture.py <re-run URL> --name merge-rerun --no-workflows --force
//! ```

mod actions;
mod mock_merge;

pub use actions::{JobBuilder, RunBuilder, approval, job, pages, run, skipped_matrix_caller};
pub use mock_merge::mock_merge_job_names;
