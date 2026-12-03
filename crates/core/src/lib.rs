//! Quantifynance core: German tax ledger, multi-asset simulation engine,
//! allocation strategies, metrics, resampled histories and the holdings
//! replay of broker bookings. Pure computation, no I/O; checked against
//! the reference cases in `golden/`.

pub mod analysis;
pub mod bootstrap;
pub mod date;
pub mod engine;
pub mod holdings;
pub mod leverage;
pub mod metrics;
pub mod pension;
pub mod plan;
pub mod rng;
pub mod strategies;
pub mod synthetic;
pub mod tax;
pub mod tree;
