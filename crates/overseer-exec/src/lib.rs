//! The root executor. It is the only component that runs as root, has no network access, and accepts a
//! closed set of typed operations (see `overseer-proto`) from overseerd over a unix socket.

pub mod account;
pub mod config;
mod ops;
mod run;
mod server;
pub mod store;

pub use config::{AccountConfig, Config, SettingsLimits};
pub use ops::{Executor, Failure};
pub use server::{bind, serve};
