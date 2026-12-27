//! Standalone recovery foundation. No FlowMix/native-audio entry point.
pub mod migration;
pub mod schema;
pub mod store;

#[cfg(test)]
mod tests;

#[cfg(windows)]
pub mod disk;

pub mod policy;

#[cfg(test)]
mod policy_tests;

pub mod identity;

// Dedicated disk worker to MTA bridge.
pub mod bridge;

// Nonblocking serial journal worker.
pub mod worker;

// MTA effect scheduler; exact scopes only.
pub mod effects;
