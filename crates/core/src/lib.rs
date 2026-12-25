//! Plan validation, fault definitions and deterministic evidence verification.
pub mod application;
pub mod cluster;
pub mod compose;
pub mod contracts;
pub mod discovery;
pub mod faults;
pub mod gate;
pub mod incidents;
pub mod invariants;
pub mod payments;
pub mod plan;
pub mod verification;

// Preserve the original payment API for existing callers.
pub use payments::{Charge, Verdict, verify_charges};
