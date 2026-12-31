//! # BlakeVoiceX client core (headless)
//!
//! `blakevoicex-client-core` is the transport-, auth- and cache-aware brain behind the
//! BlakeVoiceX desktop UI. It owns:
//!
//! * a single-owner actor running on its own thread (2-worker Tokio runtime),
//! * a bounded command queue ([`ClientHandle::send`] never blocks),
//! * one coalesced [`UiState`] published over a `tokio::sync::watch` channel,
//! * an owned SQLite cache thread (WAL) with an offline outbox,
//! * Firebase REST auth + secret-store persistence (cloud mode),
//! * a REST client for every Worker endpoint and a MessagePack gateway WebSocket,
//! * the P2P backup signing / verification / store-and-forward engine,
//! * a fully in-process **demo mode** (`mikey@example.com` / `demo1234`) with seeded
//!   spaces, channels, messages, voice simulation and auto-replies.
//!
//! ## Quick start
//!
//! ```no_run
//! use blakevoicex_client_core::{
//!     ClientConfig, ClientHandle, Command, MemorySecretStore, UiState,
//! };
//! use std::sync::Arc;
//!
//! let config = ClientConfig::demo(std::env::temp_dir().join("bvx-demo"));
//! let secrets = Arc::new(MemorySecretStore::new());
//! let client = ClientHandle::spawn(config, secrets).expect("spawn client core");
//! client
//!     .send(Command::SignIn {
//!         email: "mikey@example.com".into(),
//!         password: "demo1234".into(),
//!     })
//!     .expect("queue sign-in");
//! let state: Arc<UiState> = client.state();
//! # let _ = state;
//! ```
//!
//! See `docs/CLIENT_CORE.md` for the module map, demo behaviour, cloud setup and known
//! limitations.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod actions;
mod auth;
pub mod cache;
mod cloud;
mod commands;
mod config;
mod core;
mod demo;
mod demo_flow;
mod error;
mod events;
pub mod p2p;
mod project;
pub mod rest;
mod secrets;
mod state;
pub mod sync;
mod transport;
mod util;
mod voice;

pub use auth::{FirebaseAuth, FirebaseTokens};
pub use commands::Command;
pub use config::{
    ClientConfig, ClientMode, CloudConfig, FIREBASE_IDENTITY_BASE, FIREBASE_SECURETOKEN_BASE,
};
pub use core::{ClientHandle, COMMAND_CHANNEL_CAPACITY};
pub use demo::{DEMO_EMAIL, DEMO_INVITE_CODE, DEMO_PASSWORD};
pub use error::CoreError;
pub use rest::{api_url, messages_path, parse_api_error, reaction_path, RestClient};
pub use secrets::{
    MemorySecretStore, SecretStore, KEY_DEVICE_ID, KEY_DEVICE_SIGNING_KEY, KEY_REFRESH_TOKEN,
};
pub use state::*;
pub use transport::{build_gateway_url, Backoff, HeartbeatAction, HeartbeatTracker};
pub use voice::{VoiceCredentials, NO_MEDIA_ENGINE_WARNING};

/// Protocol types re-exported so the UI shell only needs this crate as a dependency.
pub use blakevoicex_protocol::{
    parse_markdown, AttachmentId, ChannelId, ChannelKind, MarkdownSpan, MessageId, Permissions,
    PresenceStatus, ServiceKind, SpaceId, SpanStyle, TransportMode, TransportPath, UserId,
};
