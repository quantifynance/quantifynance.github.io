//! Quantifynance import: broker exports to normalised transactions, and the
//! securities table (tax type, simulation proxy, price symbol). Takes CSV
//! text, not paths.

pub mod broker;
pub mod securities;
pub mod series;
mod table;
