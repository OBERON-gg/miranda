//! Shared plumbing for every Miranda crate and tool.
//!
//! * [`config`]: where the user's files live (never inside the repository).
//! * [`policy`]: the runtime half of rule #1, refusing to write
//!   game-derived data into the source tree.
//! * [`logging`]: one tracing setup for all binaries.

pub mod config;
pub mod legacy;
pub mod logging;
pub mod pad;
pub mod policy;

pub use config::Config;
pub use legacy::{env_var, env_var_os};
pub use policy::{PolicyError, ensure_outside_repo};
