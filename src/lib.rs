//! Runs sequences of operations on virtax and finds the ones after which a ready point does not restore.
//! `docs/HANDOFF.md` says how it must behave.

pub mod check;
pub mod cluster;
pub mod dm_fault;
pub mod hunt;
pub mod judge;
pub mod ops;
pub mod report;
pub mod shrink;
pub mod summary;
pub mod trial;
pub mod virtax;
pub mod vx;
pub mod workload;
