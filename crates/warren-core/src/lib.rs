//! Platform-independent core of Warren.
//!
//! - [`model`]: projects and actions, always valid.
//! - [`config`]: project config files (TOML) and their validation.
//! - [`state`]: what Warren opened, and a snapshot of the world.
//! - [`plan`]: the switch planner, a pure function from state to steps.
//! - [`exec`]: runs a plan against a [`exec::Platform`] and updates the state.
//!
//! Nothing in this crate talks to the operating system. Platform code lives
//! in its own crates and executes the [`plan::Plan`]s produced here.

pub mod config;
pub mod exec;
pub mod hotkey;
pub mod model;
pub mod plan;
pub mod state;
pub mod time;
