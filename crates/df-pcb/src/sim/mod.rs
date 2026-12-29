//! Board-level physics solvers working on a [`crate::PcbDoc`].

pub mod advice;
pub mod dc;
mod dc_grid;
pub mod detector;
pub mod detector_chain;
pub mod power_tree;
pub mod thermal;
mod thermal_grid;
