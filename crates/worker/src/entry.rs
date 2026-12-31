//! Worker fetch entrypoint: CORS/health, Firebase auth, header hardening, and forwarding to
//! the global `Hub` Durable Object.

use crate::auth;
use crate::cors;
use crate::http::{self, AppError};
use blakevoicex_protocol::{ErrorCode, HealthResponse, PROTOCOL_VERSION};
use worker::{event, Context, Env, Method, Request, Response};

#[event(fetch)]
pub async fn main(req: Request, env: Env, _ctx: Context) -> worker::Result<Response> {
    let origin = http::header(&req, "origin");
    let result = dispatch(req, &env).await;
    let mut response = match result {
        Ok(resp) => resp,
        Err(err) => err.into_response(),
    };
    for (name, value) in cors::cors_headers(origin.as_deref()) {
        let _ = response.headers_mut().set(name, &value);
    }
    Ok(response)
}

async fn dispatch(req: Request, env: &Env) -> Result<Response, AppError> {
    let method = req.method();
    let raw_segments = http::path_segments(&req)?;
    let segments: Vec<&str> = raw_segments.iter().map(String::as_str).collect();
    let path = segments.as_slice();

    if method == Method::Options {
        return http::empty_response(204);
    }

    if path == ["v1", "health"] {
        if method != Method::Get {
            return Err(AppError::new(
                405,
                ErrorCode::BadRequest,
                "method not allowed for this route",
            ));
        }
        return http::json_response(
            200,
            &HealthResponse {
                ok: true,
                protocol_version: PROTOCOL_VERSION,
            },
        );
    }

    if path.first().copied() != Some("v1") {
        return Err(AppError::not_found("route not found"));
    }

    let is_webhook = path == ["v1", "voice", "webhook"];
    if is_webhook && method != Method::Post {
        return Err(AppError::new(
            405,
            ErrorCode::BadRequest,
            "method not allowed for this route",
        ));
    }

    // Check negotiation before auth/upgrade so unsupported clients always see 426 JSON.
    let auth_ctx = if is_webhook {
        // LiveKit webhooks authenticate with their own HS256 JWT at the hub.
        None
    } else {
        http::check_protocol_version(&req)?;
        Some(auth::authenticate(&req, env).await?)
    };

    let mut outbound = req.clone_mut().map_err(AppError::from)?;

    // Never trust client-supplied internal auth headers: strip all x-auth-* then set the
    // verified identity for authenticated routes.
    auth::strip_internal_auth_headers(outbound.headers());
    if let Some(ctx) = &auth_ctx {
        let headers = outbound.headers_mut().map_err(AppError::from)?;
        auth::set_internal_auth_headers(headers, ctx)?;
    }

    let stub = env
        .durable_object("HUB")
        .map_err(AppError::from)?
        .get_by_name("global")
        .map_err(AppError::from)?;
    let response = stub
        .fetch_with_request(outbound)
        .await
        .map_err(AppError::from)?;
    Ok(response)
}
