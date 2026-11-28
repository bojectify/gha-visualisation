//! UI-independent core for GHA Visualisation.
//!
//! Everything that isn't drawing lives here so that the GPUI desktop app and
//! the SwiftUI / Compose mobile apps (via `gha-ffi`) share one implementation.
//! See `ARCHITECTURE.md` → "Shared Rust core with UniFFI bindings".

pub mod github;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;

/// Human-readable product name, shared by every client.
pub const APP_NAME: &str = "GHA Visualisation";

/// Version of the core crate, for "About" screens and diagnostics.
pub fn version() -> &'static str {
  env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn version_matches_cargo_manifest() {
    assert_eq!(version(), env!("CARGO_PKG_VERSION"));
    assert!(!version().is_empty());
  }
}
