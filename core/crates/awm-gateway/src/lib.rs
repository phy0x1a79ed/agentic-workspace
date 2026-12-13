//! The awm gateway (install.md R112): loads plugins, runs their services, and routes every call.

pub mod caller;
pub mod builds;
pub mod catalogue;
pub mod config;
pub mod egress;
pub mod faces;
pub mod gwsock;
pub mod files;
pub mod hooks;
pub mod gateway;
pub mod hub;
pub mod install;
pub mod isolated;
pub mod lifecycle;
pub mod loader;
pub mod loopback;
pub mod meshcall;
pub mod modes;
pub mod mount;
pub mod native;
pub mod notice;
pub mod peer;
pub mod pick;
pub mod server;
pub mod standby;
pub mod streams;
pub mod tokens;
pub mod supervisor;
pub mod survival;
pub mod telemetry;
pub mod usage;

pub use gateway::Gateway;
