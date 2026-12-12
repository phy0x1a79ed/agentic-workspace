//! The Rust side of an awm plugin service, the twin of Python's `awm.gatewayclient`.
//!
//! A service builds a [`Service`] from the environment the gateway spawns it with, adds its
//! verbs, sessions and mount, and calls [`Service::run`]: it registers, sends `ready`, answers
//! calls until the gateway stands it down, and reconnects as `ServiceAdapter` does
//! (`docs/redux/drafts/plugin-contract.md` § Service wire protocol). Calls arrive on the
//! service's mesh socket (`docs/mcp-curation/mesh-wire.md`). [`Hub`] is the other direction, a
//! call from this plugin to another one over the mesh.
//!
//! ```no_run
//! use awm_plugin_sdk::{Call, Service, VerbError};
//! use serde_json::{json, Value};
//!
//! #[tokio::main]
//! async fn main() -> anyhow::Result<()> {
//!     awm_plugin_sdk::telemetry::init();
//!     Service::from_env()?
//!         .verb("hello", "echo", "Return the text.", json!([{"name": "text", "type": "string", "required": true}]),
//!             |call: Call| async move { Ok::<Value, VerbError>(call.args["text"].clone()) })
//!         .run()
//!         .await
//! }
//! ```

pub mod cancel;
pub mod backoff;
pub mod config;
pub mod files;
pub mod holders;
pub mod hub;
mod mesh;
pub mod privacy;
pub mod proc;
pub mod procfs;
pub mod push;
mod serve;
pub mod service;
pub mod sessions;
pub mod supervise;
pub mod telemetry;
pub mod testing;

pub use awm_proto::ids;
pub use backoff::Backoff;

pub use awm_proto::mesh::{Build, Identity, GATEWAY_PLUGIN};
pub use awm_proto::{Caller, Lane, Surface, WsMsg};
pub use awm_trust::Level;
pub use cancel::CancelToken;
pub use hub::{Bridge, CallOpts, Hub, HubError, Lease, LeaseOpts, RefCache, Subscription};
pub use service::{Call, Context, Env, Service, Session, TestService, VerbError};
pub use supervise::{spawn_supervised, SubscriptionOpts, Supervised, SupervisedSubscription};

/// Re-exported so a plugin builds its mount against the SDK's version.
pub use axum;
