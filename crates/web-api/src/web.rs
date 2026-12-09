//! Embedded frontend, security headers, CSRF guard and IP allowlist.

use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

use crate::error::ApiError;
use crate::state::AppState;

#[derive(RustEmbed)]
#[folder = "../../frontend/dist"]
#[allow_missing = true]
struct Assets;

pub async fn static_handler(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path.starts_with("api/") {
        return ApiError::not_found().into_response();
    }
    if let Some(r) = asset(path) {
        return r;
    }
    // SPA fallback
    asset("index.html").unwrap_or_else(|| {
        (StatusCode::SERVICE_UNAVAILABLE, "Frontend not built. Run `make frontend`.").into_response()
    })
}

fn asset(path: &str) -> Option<Response> {
    if path.is_empty() {
        return asset("index.html");
    }
    let file = Assets::get(path)?;
    let mime = file.metadata.mimetype().to_string();
    let cache = if path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    Some(
        Response::builder()
            .header(header::CONTENT_TYPE, mime)
            .header(header::CACHE_CONTROL, cache)
            .body(Body::from(file.data.into_owned()))
            .unwrap(),
    )
}

/// Adds security headers to every response.
pub async fn security_headers(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    let set = |h: &mut axum::http::HeaderMap, k: &'static str, v: &'static str| {
        h.insert(k, HeaderValue::from_static(v));
    };
    set(h, "content-security-policy",
        "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; script-src 'self'; connect-src 'self'; font-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self' https://github.com");
    set(h, "x-content-type-options", "nosniff");
    set(h, "x-frame-options", "DENY");
    set(h, "referrer-policy", "no-referrer");
    set(h, "permissions-policy", "camera=(), microphone=(), geolocation=()");
    set(h, "strict-transport-security", "max-age=31536000");
    set(h, "cross-origin-opener-policy", "same-origin");
    if !h.contains_key(header::CACHE_CONTROL) {
        set(h, "cache-control", "no-store");
    }
    res
}

/// State-changing API calls must carry `X-NanoPanel: 1`. Browsers cannot add
/// custom headers to cross-site form posts, so this blocks CSRF together
/// with SameSite=Strict cookies.
pub async fn csrf_guard(req: Request, next: Next) -> Response {
    let m = req.method();
    if req.uri().path().starts_with("/api/") && !matches!(*m, Method::GET | Method::HEAD | Method::OPTIONS) {
        let ok = req.headers().get("x-nanopanel").map(|v| v == "1").unwrap_or(false);
        if !ok {
            return ApiError::forbidden("Missing request header.").into_response();
        }
    }
    next.run(req).await
}

/// Reject clients outside the configured allowlist (if any).
pub async fn ip_allowlist(State(st): State<AppState>, req: Request, next: Next) -> Response {
    if !st.allowlist.is_empty() {
        let ip = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
        let allowed = ip.map(|ip| st.allowlist.iter().any(|c| c.contains(ip))).unwrap_or(false);
        if !allowed {
            return (StatusCode::FORBIDDEN, "Forbidden").into_response();
        }
    }
    next.run(req).await
}
