//! BlakeVoiceX Cloudflare Worker and SQLite Durable Object hub.
//!
//! Pure helpers (ULID encoding, quota math, attachment validation, LiveKit JWT/webhook
//! signing, CORS headers) are always compiled so they can be unit-tested on the host.
//! Worker/Durable Object code is gated to `wasm32` because `worker` only builds for
//! Cloudflare's wasm runtime.

pub mod cors;
pub mod files;
pub mod ids;
pub mod quota;
pub mod voice;

#[cfg(target_arch = "wasm32")]
mod auth;
#[cfg(target_arch = "wasm32")]
mod db;
#[cfg(target_arch = "wasm32")]
mod http;
#[cfg(target_arch = "wasm32")]
mod hub;
#[cfg(target_arch = "wasm32")]
mod routes;
#[cfg(target_arch = "wasm32")]
mod util;

#[cfg(target_arch = "wasm32")]
mod entry;
