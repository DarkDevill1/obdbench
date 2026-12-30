//! obdbench: a command-line bench for an ELM327 adapter.
//!
//! The crate is split so the protocol work is testable without a car: `elm`
//! speaks the adapter protocol over any `Transport`, `obd` implements the OBD-II
//! services on top, and `dtc` decodes and explains trouble codes. `serial`
//! opens the port. The test suite runs the whole stack against an emulated
//! adapter on a pseudo-terminal.

pub mod dtc;
pub mod elm;
pub mod obd;
pub mod serial;
