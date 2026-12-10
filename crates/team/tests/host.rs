//! `TeamHost` (src/host.rs): the front of `team-api-server.ts` and `route-team.ts`, on an in-memory store.
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use codebot_team::host::{Effect, HostConfig, HostRequest, Outcome, TeamHost};
use codebot_team::store::{MemoryIo, SharedTeamStore, TeamStore};
use serde_json::{Value, json};

const START: i64 = 1_800_000_000_000;
const PASSWORD: &str = "a long enough password";

struct Fixture {
    host: TeamHost,
    store: SharedTeamStore,
    now: Arc<AtomicI64>,
}

fn fixture_with(config: HostConfig) -> Fixture {
    let now = Arc::new(AtomicI64::new(START));
    let clock = Arc::clone(&now);
    let mut store = TeamStore::new(MemoryIo::new(), move || clock.load(Ordering::SeqCst));
    store.initialize().unwrap();
    store.configure("Acme Team Server", "owner.one", PASSWORD).unwrap();
    let store = SharedTeamStore::new(store);
    let clock = Arc::clone(&now);
    let host = TeamHost::with_clock(store.clone(), config, move || clock.load(Ordering::SeqCst));
    Fixture { host, store, now }
}

fn fixture() -> Fixture {
    fixture_with(HostConfig { local_create_invite: true, ..HostConfig::default() })
}

fn request(method: &str, target: &str) -> HostRequest {
    HostRequest {
        method: method.into(),
        target: target.into(),
        remote_address: "10.0.0.5".into(),
        ..HostRequest::default()
    }
}

fn with_body(mut request: HostRequest, body: Value) -> HostRequest {
    request.body = Some(serde_json::to_vec(&body).unwrap());
    request
}

fn with_token(mut request: HostRequest, token: &str) -> HostRequest {
    request.headers.push(("Authorization".into(), format!("Bearer {token}")));
    request
}

fn json_of(outcome: &Outcome) -> (u16, Value) {
    match outcome {
        Outcome::Json { status, value, .. } => (*status, value.clone()),
        other => panic!("expected JSON, got {other:?}"),
    }
}

fn effects_of(outcome: &Outcome) -> Vec<Effect> {
    match outcome {
        Outcome::Json { effects, .. } | Outcome::Empty { effects, .. } => effects.clone(),
        _ => Vec::new(),
    }
}

fn sign_in(fixture: &Fixture, username: &str, password: &str) -> String {
    let outcome = fixture
        .host
        .handle(&with_body(request("POST", "/v1/auth/login"), json!({ "username": username, "password": password })));
    let (status, value) = json_of(&outcome);
    assert_eq!(status, 200, "{value}");
    value["sessionToken"].as_str().unwrap().to_string()
}

fn owner_token(fixture: &Fixture) -> String {
    sign_in(fixture, "owner.one", PASSWORD)
}

/// A member that joined with a single use invitation.
fn join_member(fixture: &Fixture, username: &str) -> (String, String) {
    let invite = fixture.store.lock().create_invite(codebot_team::auth::TeamRole::Member, None, false).unwrap();
    let outcome = fixture.host.handle(&with_body(
        request("POST", "/v1/join"),
        json!({ "inviteToken": invite.token, "username": username, "password": PASSWORD }),
    ));
    let (status, value) = json_of(&outcome);
    assert_eq!(status, 201, "{value}");
    (value["member"]["id"].as_str().unwrap().to_string(), value["sessionToken"].as_str().unwrap().to_string())
}

#[test]
fn compatibility_lists_the_capabilities_of_the_protocol() {
    let fixture = fixture();
    let (status, value) = json_of(&fixture.host.handle(&request("GET", "/v1/compatibility")));
    assert_eq!(status, 200);
    assert_eq!(value["appVersion"], "0.0.0");
    assert_eq!(value["protocol"], json!({ "minimum": 1, "maximum": 10 }));
    let v1 = value["capabilities"].as_array().unwrap().len();
    assert!(v1 > 0 && v1 <= 64, "v1 sees the legacy capabilities only: {v1}");
    let mut modern = request("GET", "/v1/compatibility");
    modern.headers.push(("CodeBot-Protocol-Version".into(), "8".into()));
    let (_, v8) = json_of(&fixture.host.handle(&modern));
    assert!(v8["capabilities"].as_array().unwrap().len() > v1);
    assert!(v8.get("absent").is_none());
    let mut latest = request("GET", "/v1/compatibility");
    latest.headers.push(("CodeBot-Protocol-Version".into(), "10".into()));
    let (_, v10) = json_of(&fixture.host.handle(&latest));
    assert!(v10["absent"].is_array(), "v10 sends baseline minus absent");
}

#[test]
fn served_capabilities_gate_the_list() {
    let served = ["installed-skills".to_string()].into_iter().collect();
    let fixture = fixture_with(HostConfig {
        served_capabilities: Some(served),
        app_version: Some("1.2.3".into()),
        ..HostConfig::default()
    });
    let mut modern = request("GET", "/v1/compatibility");
    modern.headers.push(("CodeBot-Protocol-Version".into(), "8".into()));
    let (_, value) = json_of(&fixture.host.handle(&modern));
    assert_eq!(value["appVersion"], "1.2.3");
    assert_eq!(value["capabilities"], json!(["installed-skills"]));
}

#[test]
fn protocol_headers_are_checked_when_the_app_version_is_known() {
    let fixture = fixture_with(HostConfig { app_version: Some("1.2.3".into()), ..HostConfig::default() });
    let (status, value) = json_of(&fixture.host.handle(&request("GET", "/v1/identity")));
    assert_eq!((status, value["code"].as_str()), (426, Some("client_update_required")));
    let with = |protocol: &str, app: &str| {
        let mut next = request("GET", "/v1/identity");
        next.headers.push(("CodeBot-Protocol-Version".into(), protocol.into()));
        next.headers.push(("CodeBot-App-Version".into(), app.into()));
        json_of(&fixture.host.handle(&next))
    };
    assert_eq!(with("abc", "1.0").0, 400);
    assert_eq!(with("0", "1.0").0, 400);
    assert_eq!(with("70000", "1.0").0, 400);
    assert_eq!(with("3", &"x".repeat(65)).0, 400);
    let (status, value) = with("11", "1.0");
    assert_eq!((status, value["code"].as_str()), (426, Some("host_update_required")));
    assert_eq!(value["client"], json!({ "appVersion": "1.0", "protocol": 11 }));
    // Protocol 10 without capability lists is a bad header set; with the headers it passes.
    assert_eq!(with("3", "1.0").0, 200);
    let mut v10 = request("GET", "/v1/identity");
    v10.headers.push(("CodeBot-Protocol-Version".into(), "10".into()));
    v10.headers.push(("CodeBot-App-Version".into(), "1.0".into()));
    v10.headers.push(("CodeBot-Capabilities".into(), "bad name!".into()));
    assert_eq!(json_of(&fixture.host.handle(&v10)).0, 400);
    v10.headers.retain(|(name, _)| name != "CodeBot-Capabilities");
    assert_eq!(json_of(&fixture.host.handle(&v10)).0, 200);
}

#[test]
fn identity_with_and_without_a_challenge() {
    let fixture = fixture();
    let (status, value) = json_of(&fixture.host.handle(&request("GET", "/v1/identity")));
    assert_eq!(status, 200);
    assert_eq!(value["serverName"], "Acme Team Server");
    assert!(value.get("signature").is_none());
    let (_, proof) =
        json_of(&fixture.host.handle(&request("GET", "/v1/identity?challenge=abcdefghijklmnopqrstuvwxyz")));
    assert_eq!(proof["challenge"], "abcdefghijklmnopqrstuvwxyz");
    assert_eq!(proof["signature"].as_str().unwrap().len(), 86);
    // A bad challenge gives `null`, like `getIdentityProof`.
    let (_, none) = json_of(&fixture.host.handle(&request("GET", "/v1/identity?challenge=short")));
    assert_eq!(none, Value::Null);
}

#[test]
fn login_needs_a_body_and_checks_the_fields() {
    let fixture = fixture();
    assert_eq!(fixture.host.handle(&request("POST", "/v1/auth/login")), Outcome::NeedBody);
    // The protocol codec of the route checks the body first (v1 shape: both fields are text).
    for body in [json!({}), json!({ "username": "x".repeat(65), "password": "p" }), json!({ "username": "owner.one" })]
    {
        let (status, value) = json_of(&fixture.host.handle(&with_body(request("POST", "/v1/auth/login"), body)));
        assert_eq!((status, value["error"].as_str()), (400, Some("A valid JSON object is required.")));
    }
    let (status, value) = json_of(&fixture.host.handle(&with_body(
        request("POST", "/v1/auth/login"),
        json!({ "username": "owner.one", "password": "wrong password!!" }),
    )));
    assert_eq!((status, value["error"].as_str()), (400, Some("The username or password is incorrect.")));
    let mut text = request("POST", "/v1/auth/login");
    text.body = Some(b"not json".to_vec());
    assert_eq!(json_of(&fixture.host.handle(&text)), (400, json!({ "error": "A valid JSON object is required." })));
    let mut big = request("POST", "/v1/auth/login");
    big.body = Some(vec![b' '; 1024 * 1024 + 1]);
    assert_eq!(json_of(&fixture.host.handle(&big)).0, 413);
}

#[test]
fn sign_in_attempts_are_limited_per_source_and_user_name() {
    let fixture = fixture();
    let attempt = |address: &str, username: &str| {
        let mut next = with_body(
            request("POST", "/v1/auth/login"),
            json!({ "username": username, "password": "wrong password!!" }),
        );
        next.remote_address = address.into();
        json_of(&fixture.host.handle(&next)).0
    };
    for _ in 0..5 {
        assert_eq!(attempt("1.1.1.1", "Owner.One"), 400);
    }
    assert_eq!(attempt("1.1.1.1", "owner.one "), 429, "same key after trim and lower case");
    assert_eq!(attempt("2.2.2.2", "owner.one"), 400, "another source");
    assert_eq!(attempt("1.1.1.1", "someone.else"), 400, "another user name");
    fixture.now.store(START + 15 * 60 * 1_000 + 1, Ordering::SeqCst);
    assert_eq!(attempt("1.1.1.1", "owner.one"), 400, "the window ended");
}

#[test]
fn an_invitation_previews_and_joins() {
    let fixture = fixture();
    let invite = fixture.store.lock().create_invite(codebot_team::auth::TeamRole::Admin, None, false).unwrap();
    let (status, preview) = json_of(
        &fixture
            .host
            .handle(&with_body(request("POST", "/v1/invitations/preview"), json!({ "inviteToken": invite.token }))),
    );
    assert_eq!(status, 200);
    assert_eq!(preview["role"], "admin");
    let (status, value) = json_of(
        &fixture.host.handle(&with_body(request("POST", "/v1/invitations/preview"), json!({ "inviteToken": "nope" }))),
    );
    assert_eq!((status, value["error"].as_str()), (400, Some("The invitation is invalid or expired.")));
    let (status, joined) = json_of(&fixture.host.handle(&with_body(
        request("POST", "/v1/join"),
        json!({ "inviteToken": invite.token, "username": "Friend.One", "password": PASSWORD }),
    )));
    assert_eq!(status, 201);
    assert_eq!(joined["member"]["username"], "friend.one");
    assert_eq!(joined["member"]["role"], "admin");
}

#[test]
fn account_routes_stay_in_typescript() {
    let fixture = fixture();
    for path in ["/v1/join/account", "/v1/auth/account", "/v1/team/logo", "/v1/agents"] {
        let token = owner_token(&fixture);
        let outcome = fixture.host.handle(&with_token(
            request(if path == "/v1/agents" || path.ends_with("logo") { "GET" } else { "POST" }, path),
            &token,
        ));
        assert_eq!(outcome, Outcome::Unmatched, "{path}");
    }
}

#[test]
fn routes_after_the_public_ones_need_a_session() {
    let fixture = fixture();
    for (method, path) in
        [("GET", "/v1/me"), ("GET", "/v1/team/members"), ("GET", "/v1/agents"), ("POST", "/v1/team/leave")]
    {
        let (status, value) = json_of(&fixture.host.handle(&request(method, path)));
        assert_eq!((status, value["error"].as_str()), (401, Some("Authentication required.")), "{path}");
    }
    let (status, _) = json_of(&fixture.host.handle(&with_token(request("GET", "/v1/me"), "not-a-real-token-at-all")));
    assert_eq!(status, 401);
    let (status, _) = json_of(&fixture.host.handle(&with_token(request("GET", "/v1/me"), "short")));
    assert_eq!(status, 401, "a token that is too short is not a bearer token");
}

#[test]
fn me_and_the_fixed_answers() {
    let fixture = fixture();
    let token = owner_token(&fixture);
    let (status, me) = json_of(&fixture.host.handle(&with_token(request("GET", "/v1/me"), &token)));
    assert_eq!(status, 200);
    assert_eq!(me["username"], "owner.one");
    assert_eq!(me["role"], "owner");
    let (status, value) = json_of(&fixture.host.handle(&with_token(request("GET", "/v1/events"), &token)));
    assert_eq!((status, value["error"].as_str()), (426, Some("Use WebSocket for remote events.")));
    let (status, value) = json_of(&fixture.host.handle(&with_token(request("GET", "/v1/host/remote-mac"), &token)));
    assert_eq!((status, value["code"].as_str()), (426, Some("protocol_mismatch")));
    // Presence belongs to the TS host: it sends the snapshot.
    assert_eq!(fixture.host.handle(&with_token(request("GET", "/v1/team/presence"), &token)), Outcome::Unmatched);
    let mut presence = with_token(request("GET", "/v1/team/presence"), &token);
    presence.presence = Some(json!({ "serverId": "s", "members": [], "updatedAt": "2027-01-15T08:00:00.000Z" }));
    assert_eq!(json_of(&fixture.host.handle(&presence)).1["serverId"], "s");
}

#[test]
fn member_routes_need_an_administrator() {
    let fixture = fixture();
    let (_, member_token) = join_member(&fixture, "friend.one");
    for (method, path) in [
        ("GET", "/v1/team/members"),
        ("GET", "/v1/team/invites"),
        ("GET", "/v1/team/sessions"),
        ("DELETE", "/v1/team/members/x"),
        ("DELETE", "/v1/team/invites/x"),
        ("DELETE", "/v1/team/sessions/x"),
    ] {
        let (status, value) = json_of(&fixture.host.handle(&with_token(request(method, path), &member_token)));
        assert_eq!(
            (status, value["error"].as_str()),
            (403, Some("Administrator access is required.")),
            "{method} {path}"
        );
    }
    // The role check comes before the body is read.
    let outcome = fixture.host.handle(&with_token(request("PATCH", "/v1/team/members/x"), &member_token));
    assert_eq!(json_of(&outcome).0, 403);
}

#[test]
fn an_administrator_manages_members() {
    let fixture = fixture();
    let owner = owner_token(&fixture);
    let (friend_id, friend_token) = join_member(&fixture, "friend.one");
    let (_, list) = json_of(&fixture.host.handle(&with_token(request("GET", "/v1/team/members"), &owner)));
    assert_eq!(list.as_array().unwrap().len(), 2);
    let patch = |body: Value| {
        fixture
            .host
            .handle(&with_body(with_token(request("PATCH", &format!("/v1/team/members/{friend_id}")), &owner), body))
    };
    assert_eq!(
        fixture.host.handle(&with_token(request("PATCH", &format!("/v1/team/members/{friend_id}")), &owner)),
        Outcome::NeedBody
    );
    for body in [json!({ "role": "owner" }), json!({ "role": null }), json!({ "disabled": "yes" })] {
        let (status, value) = json_of(&patch(body));
        assert_eq!((status, value["error"].as_str()), (400, Some("A valid JSON object is required.")));
    }
    let (status, updated) = json_of(&patch(json!({ "role": "admin" })));
    assert_eq!(status, 200);
    assert_eq!(updated["role"], "admin");
    assert_eq!(effects_of(&patch(json!({ "disabled": false }))), vec![Effect::RefreshPresence]);
    let outcome = patch(json!({ "disabled": true }));
    assert_eq!(
        effects_of(&outcome),
        vec![
            Effect::RevokeRemoteScreenMember { member_id: friend_id.clone() },
            Effect::ReleaseBrowserControlMember { member_id: friend_id.clone() },
            Effect::RefreshPresence
        ]
    );
    // The disabled member is signed out.
    assert_eq!(json_of(&fixture.host.handle(&with_token(request("GET", "/v1/me"), &friend_token))).0, 401);
    // The owner cannot be changed.
    let owner_id = fixture.store.lock().owner_member_id().unwrap();
    let (status, value) = json_of(&fixture.host.handle(&with_body(
        with_token(request("PATCH", &format!("/v1/team/members/{owner_id}")), &owner),
        json!({ "role": "member" }),
    )));
    assert_eq!((status, value["error"].as_str()), (400, Some("The owner account cannot be changed.")));
    let (status, value) =
        json_of(&fixture.host.handle(&with_token(request("DELETE", &format!("/v1/team/members/{owner_id}")), &owner)));
    assert_eq!((status, value["error"].as_str()), (400, Some("The owner account cannot be removed.")));
    // A bad id in the path.
    let (status, value) =
        json_of(&fixture.host.handle(&with_token(request("DELETE", "/v1/team/members/%E0%A4%A"), &owner)));
    assert_eq!((status, value["error"].as_str()), (400, Some("memberId is invalid.")));
    // Remove.
    let removed = fixture.host.handle(&with_token(request("DELETE", &format!("/v1/team/members/{friend_id}")), &owner));
    assert!(matches!(removed, Outcome::Empty { status: 204, .. }));
    assert!(effects_of(&removed).contains(&Effect::RefreshPresence));
    assert!(fixture.store.lock().member(&friend_id).is_none());
}

#[test]
fn host_callbacks_leave_member_changes_to_typescript() {
    let fixture = fixture_with(HostConfig {
        external_update_member: true,
        external_remove_member: true,
        external_create_invite: true,
        ..HostConfig::default()
    });
    let owner = owner_token(&fixture);
    let (friend_id, friend_token) = join_member(&fixture, "friend.one");
    let target = format!("/v1/team/members/{friend_id}");
    let patched =
        fixture.host.handle(&with_body(with_token(request("PATCH", &target), &owner), json!({ "role": "admin" })));
    assert_eq!(patched, Outcome::Unmatched);
    assert_eq!(fixture.host.handle(&with_token(request("DELETE", &target), &owner)), Outcome::Unmatched);
    assert_eq!(fixture.host.handle(&with_token(request("POST", "/v1/team/leave"), &friend_token)), Outcome::Unmatched);
    let invited = fixture
        .host
        .handle(&with_body(with_token(request("POST", "/v1/team/invites"), &owner), json!({ "role": "member" })));
    assert_eq!(invited, Outcome::Unmatched);
    // The owner is never "host changes": the store path runs and refuses.
    let owner_id = fixture.store.lock().owner_member_id().unwrap();
    let (status, _) =
        json_of(&fixture.host.handle(&with_token(request("DELETE", &format!("/v1/team/members/{owner_id}")), &owner)));
    assert_eq!(status, 400);
}

#[test]
fn invitations_are_created_listed_and_revoked() {
    let fixture = fixture();
    let owner = owner_token(&fixture);
    let create =
        |body: Value| fixture.host.handle(&with_body(with_token(request("POST", "/v1/team/invites"), &owner), body));
    for body in [json!({ "role": "owner" }), json!({}), json!({ "role": "member", "email": 7 })] {
        assert_eq!(json_of(&create(body)), (400, json!({ "error": "A valid JSON object is required." })));
    }
    // The protocol decoder keeps `permanent` for `true` only.
    let (status, odd) = json_of(&create(json!({ "role": "member", "permanent": "yes" })));
    assert_eq!((status, odd["permanent"].as_bool()), (201, Some(false)));
    fixture.store.lock().revoke_invite(odd["id"].as_str().unwrap()).unwrap();
    let (status, created) = json_of(&create(json!({ "role": "member", "email": "Friend@Example.com" })));
    assert_eq!(status, 201);
    assert_eq!(created["email"], "friend@example.com");
    assert_eq!(created["token"].as_str().unwrap().len(), 43);
    let (_, list) = json_of(&fixture.host.handle(&with_token(request("GET", "/v1/team/invites"), &owner)));
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert!(list[0].get("token").is_none(), "the token is shown once");
    let id = created["id"].as_str().unwrap();
    let outcome = fixture.host.handle(&with_token(request("DELETE", &format!("/v1/team/invites/{id}")), &owner));
    assert_eq!(outcome, Outcome::Empty { status: 204, effects: Vec::new() });
    let (_, list) = json_of(&fixture.host.handle(&with_token(request("GET", "/v1/team/invites"), &owner)));
    assert!(list.as_array().unwrap().is_empty());
    // Without a callback and without the local switch the route answers 503.
    let plain = fixture_with(HostConfig::default());
    let owner = owner_token(&plain);
    let (status, value) = json_of(
        &plain
            .host
            .handle(&with_body(with_token(request("POST", "/v1/team/invites"), &owner), json!({ "role": "member" }))),
    );
    assert_eq!((status, value["error"].as_str()), (503, Some("Invitation service is unavailable.")));
}

#[test]
fn sessions_are_listed_and_revoked_and_the_owner_is_protected() {
    let fixture = fixture();
    let owner = owner_token(&fixture);
    let (friend_id, friend_token) = join_member(&fixture, "friend.one");
    fixture.store.lock().update_member(&friend_id, Some(codebot_team::auth::TeamRole::Admin), None).unwrap();
    let (_, sessions) = json_of(&fixture.host.handle(&with_token(request("GET", "/v1/team/sessions"), &owner)));
    let sessions = sessions.as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    let owner_session =
        sessions.iter().find(|s| s["username"] == "owner.one").unwrap()["id"].as_str().unwrap().to_string();
    let friend_session =
        sessions.iter().find(|s| s["username"] == "friend.one").unwrap()["id"].as_str().unwrap().to_string();
    // An administrator cannot end the owner's session.
    let (status, value) = json_of(
        &fixture
            .host
            .handle(&with_token(request("DELETE", &format!("/v1/team/sessions/{owner_session}")), &friend_token)),
    );
    assert_eq!((status, value["error"].as_str()), (400, Some("The owner account cannot be changed.")));
    let outcome =
        fixture.host.handle(&with_token(request("DELETE", &format!("/v1/team/sessions/{friend_session}")), &owner));
    assert_eq!(
        effects_of(&outcome),
        vec![
            Effect::CloseRemoteSession { session_id: friend_session.clone() },
            Effect::SessionRevoked { session_id: friend_session.clone() },
            Effect::RevokeRemoteScreenSession { session_id: friend_session.clone() },
            Effect::ReleaseBrowserControlSession { session_id: friend_session.clone() },
            Effect::RevokeBrowserViewSession { session_id: friend_session },
            Effect::RefreshPresence
        ]
    );
    assert_eq!(json_of(&fixture.host.handle(&with_token(request("GET", "/v1/me"), &friend_token))).0, 401);
}

#[test]
fn logout_leave_and_password() {
    let fixture = fixture();
    let owner = owner_token(&fixture);
    let (friend_id, friend_token) = join_member(&fixture, "friend.one");
    // Password change.
    let change = |token: &str, current: &str, next: &str| {
        fixture.host.handle(&with_body(
            with_token(request("POST", "/v1/auth/password"), token),
            json!({ "currentPassword": current, "newPassword": next }),
        ))
    };
    assert_eq!(
        fixture.host.handle(&with_token(request("POST", "/v1/auth/password"), &friend_token)),
        Outcome::NeedBody
    );
    assert_eq!(
        json_of(&change(&friend_token, "wrong wrong wrong", "another long password")).1["error"],
        "The current password is incorrect."
    );
    let changed = change(&friend_token, PASSWORD, "another long password");
    assert!(matches!(changed, Outcome::Empty { status: 204, .. }));
    assert_eq!(effects_of(&changed).last(), Some(&Effect::RefreshPresence));
    assert_eq!(
        json_of(&fixture.host.handle(&with_token(request("GET", "/v1/me"), &friend_token))).0,
        401,
        "sessions ended"
    );
    let friend_token = sign_in(&fixture, "friend.one", "another long password");
    // Logout.
    let session_id = fixture.store.lock().authenticate_session(&friend_token).unwrap().session_id;
    let out = fixture.host.handle(&with_token(request("POST", "/v1/auth/logout"), &friend_token));
    assert_eq!(
        effects_of(&out),
        vec![
            Effect::RevokeRemoteScreenSession { session_id: session_id.clone() },
            Effect::ReleaseBrowserControlSession { session_id: session_id.clone() },
            Effect::RevokeBrowserViewSession { session_id },
            Effect::RefreshPresence
        ]
    );
    assert_eq!(json_of(&fixture.host.handle(&with_token(request("GET", "/v1/me"), &friend_token))).0, 401);
    // Leave.
    let friend_token = sign_in(&fixture, "friend.one", "another long password");
    let left = fixture.host.handle(&with_token(request("POST", "/v1/team/leave"), &friend_token));
    assert!(matches!(left, Outcome::Empty { status: 204, .. }));
    assert!(fixture.store.lock().member(&friend_id).is_none());
    // The owner cannot leave.
    let (status, value) = json_of(&fixture.host.handle(&with_token(request("POST", "/v1/team/leave"), &owner)));
    assert_eq!((status, value["error"].as_str()), (400, Some("The owner account cannot be removed.")));
}

#[test]
fn outcomes_serialize_for_the_core_method() {
    let outcome = Outcome::Json { status: 200, value: json!({ "a": 1 }), effects: vec![Effect::RefreshPresence] };
    assert_eq!(
        outcome.to_value(),
        json!({ "kind": "json", "status": 200, "value": { "a": 1 }, "effects": [{ "kind": "refreshPresence" }] })
    );
    assert_eq!(Outcome::NeedBody.to_value(), json!({ "kind": "needBody" }));
    assert_eq!(Outcome::Unmatched.to_value(), json!({ "kind": "unmatched" }));
    assert_eq!(
        Outcome::Empty { status: 204, effects: vec![Effect::SessionRevoked { session_id: "s".into() }] }.to_value(),
        json!({ "kind": "empty", "status": 204, "effects": [{ "kind": "sessionRevoked", "sessionId": "s" }] })
    );
}
