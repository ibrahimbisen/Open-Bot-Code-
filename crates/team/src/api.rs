//! A first Team API route group on axum: `POST /v1/admin/host/audit` (read the server audit log).
//!
//! It follows the order of the TypeScript host (`team-api-server.ts` and `route-server-audit.ts`):
//! unknown route -> after bearer authentication -> administrator check -> capability check -> JSON body
//! -> answer through the route codec. Anything else answers 404 "Route not found." once signed in.
//! Public routes (compatibility, join, sign-in) are not part of this group.

use std::sync::{Arc, RwLock};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::State;
use axum::http::{HeaderMap, Request, Response, StatusCode, header};

use serde_json::{Map, Value};

use crate::audit::{decode_audit_request, decode_audit_response};
use crate::auth::{
    AuditLog, AuthenticatedSession, MSG_AUTHENTICATION_REQUIRED, MSG_REQUEST_TOO_LARGE, MSG_SERVER_AUDIT_UNSUPPORTED,
    SessionStore, bearer_token, require_admin,
};
use crate::error::HttpError;
use crate::routes::{SERVER_AUDIT_CAPABILITY, SERVER_AUDIT_READ};
use crate::support::{HeaderValue, request_capabilities};

/// `JSON_LIMIT`: request bodies up to 1 MiB.
pub const JSON_LIMIT: usize = 1024 * 1024;
const MSG_ROUTE_NOT_FOUND: &str = "Route not found.";
const MSG_REQUEST_FAILED: &str = "Request failed.";
const MSG_JSON_REQUIRED: &str = "A valid JSON object is required.";

#[derive(Clone)]
pub struct TeamApiState {
    pub sessions: Arc<dyn SessionStore>,
    /// The id of this server (`getIdentity().serverId`); `None` before the server has an identity.
    pub server_id: Option<String>,
    pub audit: Arc<RwLock<AuditLog>>,
}

/// The router of this group. Mount it as the whole app in tests, or merge it into the host router later.
pub fn router(state: TeamApiState) -> Router {
    Router::new().fallback(handle).with_state(state)
}

fn header_lookup(headers: &HeaderMap) -> impl Fn(&str) -> Option<HeaderValue> + '_ {
    move |name| {
        let values: Vec<String> =
            headers.get_all(name).iter().filter_map(|value| value.to_str().ok()).map(str::to_string).collect();
        match values.len() {
            0 => None,
            // Node joins repeated headers with ", ".
            _ => Some(HeaderValue::One(values.join(", "))),
        }
    }
}

fn json_response(status: u16, value: &Value) -> Response<Body> {
    Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .body(Body::from(crate::js::stringify(value)))
        .unwrap_or_default()
}

fn error_response(error: &HttpError) -> Response<Body> {
    json_response(error.status, &Value::Object(Map::from_iter([("error".to_string(), error.message.clone().into())])))
}

async fn handle(State(state): State<TeamApiState>, request: Request<Body>) -> Response<Body> {
    match route(&state, request).await {
        Ok(response) => response,
        Err(error) => error_response(&error),
    }
}

fn authenticate(state: &TeamApiState, headers: &HeaderMap) -> Result<AuthenticatedSession, HttpError> {
    let authorization = headers.get(header::AUTHORIZATION).and_then(|value| value.to_str().ok());
    bearer_token(authorization)
        .and_then(|token| state.sessions.authenticate_session(&token))
        .ok_or_else(|| HttpError::new(401, MSG_AUTHENTICATION_REQUIRED))
}

async fn route(state: &TeamApiState, request: Request<Body>) -> Result<Response<Body>, HttpError> {
    let (parts, body) = request.into_parts();
    // Every route here needs a signed-in member.
    let session = authenticate(state, &parts.headers)?;
    if parts.method != axum::http::Method::POST || parts.uri.path() != SERVER_AUDIT_READ {
        return Err(HttpError::new(404, MSG_ROUTE_NOT_FOUND));
    }
    // routeServerAudit
    require_admin(session.member.role)?;
    let capabilities = request_capabilities(header_lookup(&parts.headers));
    let server_id = state.server_id.as_deref();
    let Some(server_id) = server_id.filter(|_| capabilities.iter().any(|c| c == SERVER_AUDIT_CAPABILITY)) else {
        return Err(HttpError::new(400, MSG_SERVER_AUDIT_UNSUPPORTED));
    };
    let bytes = to_bytes(body, JSON_LIMIT).await.map_err(|_| HttpError::new(413, MSG_REQUEST_TOO_LARGE))?;
    // `JSON.parse(body.toString("utf8"))` (TS `readJson`), as in `TeamHost`: bytes that are not UTF-8 and lone
    // surrogate escapes read as U+FFFD instead of failing.
    let value: Value = codebot_line_json::parse_value(&bytes).map_err(|_| HttpError::new(400, MSG_JSON_REQUIRED))?;
    decode_audit_request(&value).map_err(|_| HttpError::new(400, MSG_JSON_REQUIRED))?;
    let entries = state.audit.read().map_err(|_| HttpError::new(500, MSG_REQUEST_FAILED))?.read(server_id);
    let answer = serde_json::json!({ "entries": entries });
    // The answer goes through the route codec, which drops unknown keys and checks the sizes.
    let encoded = decode_audit_response(200, &answer).map_err(|_| HttpError::new(500, MSG_REQUEST_FAILED))?;
    Ok(json_response(200, &encoded))
}
