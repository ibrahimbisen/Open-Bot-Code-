//! The audit route group in an axum server: in process (`oneshot`) and over a loopback socket.
use std::sync::{Arc, RwLock};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use codebot_team::api::{TeamApiState, router};
use codebot_team::auth::*;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const OWNER_TOKEN: &str = "owner-token-0123456789abcdef";
const MEMBER_TOKEN: &str = "member-token-0123456789abcdef";
const ADMIN_TOKEN: &str = "admin-token-0123456789abcdef";
const EXPIRED_TOKEN: &str = "expired-token-0123456789abcd";

fn member(id: &str, role: TeamRole) -> TeamMember {
    TeamMember { id: id.into(), username: id.into(), name: Some(id.into()), role, disabled: false }
}

fn state() -> TeamApiState {
    let mut store = MemorySessionStore::new(|| 1_800_000_000_000);
    store.members = vec![member("o", TeamRole::Owner), member("a", TeamRole::Admin), member("m", TeamRole::Member)];
    store.add_session(OWNER_TOKEN, "o", "2030-01-01T00:00:00.000Z");
    store.add_session(ADMIN_TOKEN, "a", "2030-01-01T00:00:00.000Z");
    store.add_session(MEMBER_TOKEN, "m", "2030-01-01T00:00:00.000Z");
    store.add_session(EXPIRED_TOKEN, "o", "2020-01-01T00:00:00.000Z");
    let mut log = AuditLog::default();
    let name = |id: &str| json!({"id": id, "name": id});
    log.record(
        "server-1",
        vec![
            AuditEntry { id: "e1".into(), at: "2026-01-01T00:00:00.000Z".into(), actor: Some(name("o")), change: json!({"kind": "member-joined", "member": name("m"), "role": "member", "extra": true}) },
            AuditEntry { id: "e2".into(), at: "2026-01-02T00:00:00.000Z".into(), actor: None, change: json!({"kind": "future-kind", "detail": 1}) },
        ],
    );
    TeamApiState { sessions: Arc::new(store), server_id: Some("server-1".into()), audit: Arc::new(RwLock::new(log)) }
}

fn request(token: Option<&str>, capabilities: Option<&str>, body: &str) -> Request<Body> {
    let mut builder = Request::builder().method("POST").uri("/v1/admin/host/audit");
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if let Some(capabilities) = capabilities {
        builder = builder.header("CodeBot-Capabilities", capabilities).header("CodeBot-Protocol-Version", "9");
    }
    builder.body(Body::from(body.to_string())).unwrap()
}

async fn call(app: &axum::Router, request: Request<Body>) -> (StatusCode, Value, String) {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let content_type = response.headers().get(header::CONTENT_TYPE).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null), content_type)
}

const CAP: &str = "server-audit-v1";

#[tokio::test]
async fn owner_and_admin_read_the_log_newest_first() {
    let app = router(state());
    for token in [OWNER_TOKEN, ADMIN_TOKEN] {
        let (status, body, content_type) = call(&app, request(Some(token), Some(CAP), "{}")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(content_type, "application/json; charset=utf-8");
        let entries = body["entries"].as_array().unwrap();
        assert_eq!(entries.iter().map(|e| e["id"].as_str().unwrap()).collect::<Vec<_>>(), ["e2", "e1"]);
        // The codec drops unknown keys of known changes and keeps only the kind of unknown ones.
        assert_eq!(entries[0]["change"], json!({"kind": "future-kind"}));
        assert_eq!(entries[1]["change"], json!({"kind": "member-joined", "member": {"id": "m", "name": "m"}, "role": "member"}));
        assert_eq!(entries[0]["actor"], Value::Null);
    }
}

#[tokio::test]
async fn bad_or_missing_tokens_get_401() {
    let app = router(state());
    for token in [None, Some("short"), Some("unknown-token-0123456789abcdef"), Some(EXPIRED_TOKEN)] {
        let (status, body, _) = call(&app, request(token, Some(CAP), "{}")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{token:?}");
        assert_eq!(body, json!({"error": "Authentication required."}));
    }
    // Basic auth and a lower case scheme do not count.
    let basic = Request::builder().method("POST").uri("/v1/admin/host/audit").header(header::AUTHORIZATION, format!("bearer {OWNER_TOKEN}")).body(Body::empty()).unwrap();
    assert_eq!(call(&app, basic).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn members_are_refused_before_anything_else() {
    let app = router(state());
    // No capability and bad body too: the role check answers first.
    let (status, body, _) = call(&app, request(Some(MEMBER_TOKEN), None, "not json")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, json!({"error": "Administrator access is required."}));
}

#[tokio::test]
async fn the_capability_and_a_json_object_body_are_required() {
    let app = router(state());
    let (status, body, _) = call(&app, request(Some(OWNER_TOKEN), None, "{}")).await;
    assert_eq!((status, body), (StatusCode::BAD_REQUEST, json!({"error": "The audit log is not supported by this connection."})));
    // An old peer (no protocol header) that lists the capability in its header is read as v1: header limit applies, capability counts.
    let old = Request::builder().method("POST").uri("/v1/admin/host/audit").header(header::AUTHORIZATION, format!("Bearer {OWNER_TOKEN}")).header("CodeBot-Capabilities", CAP).body(Body::from("{}")).unwrap();
    assert_eq!(call(&app, old).await.0, StatusCode::OK);
    for bad in ["", "not json", "[]", "5", "null"] {
        let (status, body, _) = call(&app, request(Some(OWNER_TOKEN), Some(CAP), bad)).await;
        assert_eq!((status, body), (StatusCode::BAD_REQUEST, json!({"error": "A valid JSON object is required."})), "{bad:?}");
    }
    let too_big = format!("{{\"x\":\"{}\"}}", "a".repeat(1024 * 1024));
    let (status, body, _) = call(&app, request(Some(OWNER_TOKEN), Some(CAP), &too_big)).await;
    assert_eq!((status, body), (StatusCode::PAYLOAD_TOO_LARGE, json!({"error": "Request body is too large."})));
}

#[tokio::test]
async fn other_routes_and_methods_answer_404_after_sign_in() {
    let app = router(state());
    let get = Request::builder().method("GET").uri("/v1/admin/host/audit").header(header::AUTHORIZATION, format!("Bearer {OWNER_TOKEN}")).body(Body::empty()).unwrap();
    assert_eq!(call(&app, get).await.1, json!({"error": "Route not found."}));
    let other = Request::builder().method("POST").uri("/v1/agents").header(header::AUTHORIZATION, format!("Bearer {OWNER_TOKEN}")).body(Body::empty()).unwrap();
    assert_eq!(call(&app, other).await.0, StatusCode::NOT_FOUND);
    // Without a token the answer is 401 even for unknown routes, so routes cannot be probed.
    let probe = Request::builder().method("GET").uri("/v1/nothing").body(Body::empty()).unwrap();
    assert_eq!(call(&app, probe).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_server_without_identity_does_not_serve_the_log() {
    let mut no_identity = state();
    no_identity.server_id = None;
    let app = router(no_identity);
    let (status, body, _) = call(&app, request(Some(OWNER_TOKEN), Some(CAP), "{}")).await;
    assert_eq!((status, body["error"].as_str()), (StatusCode::BAD_REQUEST, Some("The audit log is not supported by this connection.")));
}

#[tokio::test]
async fn serves_over_a_loopback_socket() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = router(state());
    let server = tokio::spawn(async move { axum::serve(listener, app).await });
    let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
    let raw = format!(
        "POST /v1/admin/host/audit HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {OWNER_TOKEN}\r\nCodeBot-Protocol-Version: 10\r\nCodeBot-Capabilities: {CAP}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    );
    socket.write_all(raw.as_bytes()).await.unwrap();
    let mut answer = String::new();
    socket.read_to_string(&mut answer).await.unwrap();
    assert!(answer.starts_with("HTTP/1.1 200 OK"), "{answer}");
    assert!(answer.contains("\"entries\""), "{answer}");
    server.abort();
}
