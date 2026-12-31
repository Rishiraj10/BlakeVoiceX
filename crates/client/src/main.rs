//! BlakeVoiceX native Windows desktop shell.
//!
//! Start-up: environment config -> `%LOCALAPPDATA%\BlakeVoiceX` + logging -> single-instance
//! mutex -> spawn client core -> build the Slint window -> run the UI event loop.
//! See `docs/UI_CONTRACT.md` for the UI <-> core boundary.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge;
mod media;
mod platform;

use blakevoicex_client_core::{ClientConfig, CloudConfig, MemorySecretStore, SecretStore};
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn main() {
    load_env_file();
    let profile = resolve_profile();
    let data_dir = platform::app_data_dir_for(profile.as_deref());
    let _log_guard = platform::init_logging(&data_dir);

    // Single instance per profile: normal `blakevoicex.exe` stays single-instance, while
    // `blakevoicex-account1.exe` / `blakevoicex-account2.exe` (or `--profile`) run side-by-side.
    let _instance = match platform::SingleInstance::acquire_for(profile.as_deref()) {
        Some(guard) => guard,
        None => {
            tracing::info!(profile = ?profile, "another matching BlakeVoiceX instance is already running; exiting");
            return;
        }
    };

    let (config, secrets, server_host) = build_config(&data_dir, profile.as_deref());
    let mode_label = if config.is_demo() { "demo" } else { "cloud" };
    tracing::info!(
        mode = mode_label,
        profile = ?profile,
        server = %server_host,
        cache_dir = %data_dir.display(),
        "starting BlakeVoiceX {}",
        env!("CARGO_PKG_VERSION")
    );
    println!(
        "BlakeVoiceX {} starting in {} mode (profile: {}, cache: {})",
        env!("CARGO_PKG_VERSION"),
        mode_label,
        profile.as_deref().unwrap_or("default"),
        data_dir.display()
    );

    let shell = match bridge::Shell::start(config, secrets, &server_host, profile.as_deref()) {
        Ok(shell) => shell,
        Err(err) => {
            tracing::error!(error = %err.user_message(), "could not start the client core");
            eprintln!("BlakeVoiceX could not start: {}", err.user_message());
            return;
        }
    };

    if let Err(err) = shell.run() {
        tracing::error!(%err, "UI event loop failed");
    }
    tracing::info!("BlakeVoiceX exited");
}

/// Resolve an isolated profile name from `--profile <name>`, `BLAKEVOICEX_PROFILE`, or a
/// renamed executable (e.g. `blakevoicex-account1.exe` -> `"account1"`).
fn resolve_profile() -> Option<String> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if let Some(val) = arg.strip_prefix("--profile=") {
            return sanitize_profile(val);
        }
        if arg == "--profile" {
            if let Some(val) = args.next() {
                return sanitize_profile(&val);
            }
        }
    }
    if let Ok(val) = std::env::var("BLAKEVOICEX_PROFILE") {
        if let Some(p) = sanitize_profile(&val) {
            return Some(p);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let stem = exe.file_stem()?.to_str()?;
    if stem.eq_ignore_ascii_case("blakevoicex") {
        None
    } else if let Some(rest) = stem
        .strip_prefix("blakevoicex-")
        .or_else(|| stem.strip_prefix("blakevoicex_"))
    {
        sanitize_profile(rest)
    } else {
        sanitize_profile(stem)
    }
}

fn sanitize_profile(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(32)
        .collect();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Best-effort loader for an optional `blakevoicex.env` file next to the executable (or cwd) so
/// double-clicking `blakevoicex-account1.exe` and `blakevoicex-account2.exe` picks up real cloud
/// credentials automatically without overriding shell environment variables.
fn load_env_file() {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("blakevoicex.env"));
        }
    }
    candidates.push(PathBuf::from("blakevoicex.env"));
    for path in candidates {
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let Some((key, val)) = trimmed.split_once('=') else {
                continue;
            };
            let key = key.trim();
            if key.is_empty() || std::env::var_os(key).is_some() {
                continue;
            }
            let val = val.trim().trim_matches('"').trim_matches('\'');
            std::env::set_var(key, val);
        }
        break;
    }
}

/// Resolve cloud vs demo mode from environment variables (or `blakevoicex.env`).
///
/// Cloud mode is active when `BLAKEVOICEX_SERVER_URL` and `BLAKEVOICEX_FIREBASE_API_KEY` are both
/// set and `BLAKEVOICEX_DEMO` is not truthy (`1`, `true`, `yes`).
fn build_config(
    data_dir: &Path,
    profile: Option<&str>,
) -> (ClientConfig, Arc<dyn SecretStore>, String) {
    let demo_flag = std::env::var("BLAKEVOICEX_DEMO").ok();
    let force_demo = demo_flag
        .as_deref()
        .map(|value| {
            let value = value.trim();
            value == "1" || value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("yes")
        })
        .unwrap_or(false);

    let server_url = std::env::var("BLAKEVOICEX_SERVER_URL")
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_owned())
        .filter(|value| !value.is_empty());
    let firebase_api_key = std::env::var("BLAKEVOICEX_FIREBASE_API_KEY")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());

    if let (false, Some(server_url), Some(firebase_api_key)) =
        (force_demo, server_url, firebase_api_key)
    {
        let mut cloud = CloudConfig::new(server_url.clone(), firebase_api_key);
        if let Ok(livekit_url) = std::env::var("BLAKEVOICEX_LIVEKIT_URL") {
            let livekit_url = livekit_url.trim();
            if !livekit_url.is_empty() {
                cloud = cloud.with_livekit_url(livekit_url);
            }
        }
        if let Ok(client_id) = std::env::var("BLAKEVOICEX_GOOGLE_CLIENT_ID") {
            let client_id = client_id.trim();
            if !client_id.is_empty() {
                let secret = std::env::var("BLAKEVOICEX_GOOGLE_CLIENT_SECRET").ok();
                cloud = cloud.with_google_oauth(client_id, secret);
            }
        }
        let host = host_of(&server_url);
        let config = ClientConfig::cloud_with(cloud, data_dir).with_device_name(device_name());
        (
            config,
            Arc::new(platform::CredentialStore::with_profile(profile)) as Arc<dyn SecretStore>,
            host,
        )
    } else {
        let config = ClientConfig::demo(data_dir).with_device_name(device_name());
        (
            config,
            Arc::new(MemorySecretStore::new()) as Arc<dyn SecretStore>,
            "cloud not configured".to_owned(),
        )
    }
}

/// Host part of a URL (`https://host/path` -> `host`), for the Settings screen.
fn host_of(url: &str) -> String {
    let without_scheme = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .or_else(|| url.strip_prefix("wss://"))
        .or_else(|| url.strip_prefix("ws://"))
        .unwrap_or(url);
    without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(without_scheme)
        .to_owned()
}

fn device_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|name| !name.trim().is_empty())
        .map(|name| format!("{} (BlakeVoiceX Desktop)", name.trim()))
        .unwrap_or_else(|| "BlakeVoiceX Desktop".to_owned())
}

/// Exposed for unit tests.
#[allow(dead_code)]
fn default_cache_dir() -> PathBuf {
    platform::app_data_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_of_strips_scheme_and_path() {
        assert_eq!(
            host_of("https://blake.example.workers.dev/v1"),
            "blake.example.workers.dev"
        );
        assert_eq!(host_of("http://127.0.0.1:8787"), "127.0.0.1:8787");
        assert_eq!(host_of("wss://voice.example.com?x=1"), "voice.example.com");
    }
}
