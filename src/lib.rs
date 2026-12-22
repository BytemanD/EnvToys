//! envtoys desktop application library.
//!
//! The crate is deliberately organized as one package with clear layers:
//! - [`core`] holds app paths, command execution, module preferences and plugin contracts.
//! - [`plugins`] holds independently scoped feature modules (currently `pip`).
//! - [`app`] composes plugins into the desktop shell and owns window/bootstrap concerns.

pub mod app;
pub mod components;
pub mod core;
pub mod plugins;
