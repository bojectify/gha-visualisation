//! FFI surface over `gha-core` for the mobile apps.
//!
//! Stub for now. When mobile work starts this crate gains UniFFI scaffolding
//! (async functions and callback interfaces such as `SecretStore`) and is
//! built as an XCFramework for iOS and `.so` libraries for Android.
//! See `ARCHITECTURE.md` → "Shared Rust core with UniFFI bindings".

/// Core version, exposed so the bindings have something to call from day one.
pub fn core_version() -> String {
    gha_core::version().to_owned()
}

#[cfg(test)]
mod tests {
    #[test]
    fn exposes_core_version() {
        assert_eq!(super::core_version(), gha_core::version());
    }
}
