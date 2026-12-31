//! WASM runtime utilities: clock, Web Crypto randomness, env access, ULID generation.

use crate::http::AppError;
use crate::ids::{invite_code_from_bytes, ulid_from_parts};
use wasm_bindgen::JsCast;
use worker::Env;

pub fn now_ms() -> i64 {
    js_sys::Date::now() as i64
}

pub fn now_secs() -> i64 {
    now_ms().div_euclid(1000)
}

pub(crate) fn crypto() -> Result<web_sys::Crypto, AppError> {
    let value = js_sys::Reflect::get(
        &js_sys::global(),
        &wasm_bindgen::JsValue::from_str("crypto"),
    )
    .map_err(|_| AppError::internal("Web Crypto is unavailable"))?;
    value
        .dyn_into::<web_sys::Crypto>()
        .map_err(|_| AppError::internal("Web Crypto is unavailable"))
}

pub fn random_bytes(len: usize) -> Result<Vec<u8>, AppError> {
    let mut buf = vec![0u8; len];
    if len > 0 {
        crypto()?
            .get_random_values_with_u8_array(&mut buf)
            .map_err(|_| AppError::internal("secure randomness is unavailable"))?;
    }
    Ok(buf)
}

pub fn new_ulid() -> Result<String, AppError> {
    let raw = random_bytes(16)?;
    let mut random = [0u8; 16];
    random.copy_from_slice(&raw);
    let ms = now_ms();
    let timestamp = if ms < 0 { 0u64 } else { ms as u64 };
    Ok(ulid_from_parts(timestamp, random))
}

pub fn new_invite_code() -> Result<String, AppError> {
    let raw = random_bytes(10)?;
    Ok(invite_code_from_bytes(&raw, 10))
}

pub fn env_var(env: &Env, name: &str) -> Option<String> {
    match env.var(name) {
        Ok(value) => {
            let text = value.to_string();
            if text.trim().is_empty() {
                None
            } else {
                Some(text)
            }
        }
        Err(_) => None,
    }
}

pub fn env_secret(env: &Env, name: &str) -> Option<String> {
    if let Ok(value) = env.secret(name) {
        let text = value.to_string();
        if !text.trim().is_empty() {
            return Some(text);
        }
    }
    env_var(env, name)
}
