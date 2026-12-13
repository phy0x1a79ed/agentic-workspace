//! The ssh edge between two gateways (mesh-wire § The edge).
//!
//! The near gateway keeps one `ssh -T <peer> AWM_EDGE_FROM=<node> awm edge-serve` per peer and
//! opens streams down its stdio, each one JSON line per message under its own id: the
//! catalogue link, and a line tunnel per socket call. A dropped link ends its streams, and the
//! next open reopens it. A sleeping node fails like any unreachable peer.

pub mod client;
pub mod frame;
pub mod server;

pub use client::{EdgeClient, SshCommand};
pub use server::{login, serve, EdgeLevel, Login};
