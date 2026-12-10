//! `TeamService` (src/service.rs): the stateful `team:host.*` and `team:store.*` methods as JSON in, JSON out.
use codebot_team::service::{METHODS, TeamService};
use serde_json::{Value, json};

const PASSWORD: &str = "a long enough password";

fn call(service: &TeamService, method: &str, params: Value) -> Value {
    service.call(method, &params).unwrap_or_else(|error| panic!("{method}: {} {}", error.code, error.message))
}

fn open(dir: &std::path::Path) -> TeamService {
    let service = TeamService::new();
    let opened = call(
        &service,
        "team:host.open",
        json!({ "path": dir.join("team.json"), "appVersion": "1.2.3", "localCreateInvite": true }),
    );
    assert_eq!(opened["configured"], false);
    service
}

#[test]
fn every_listed_method_is_routed() {
    let service = TeamService::new();
    for method in METHODS {
        let code = service.call(method, &Value::Null).err().map(|error| error.code);
        assert_ne!(code, Some(-32601), "{method} is listed but not routed");
        if !["team:host.open", "team:host.close", "team:host.config", "team:host.handle"].contains(method) {
            assert_eq!(code, Some(1), "{method} needs an open store");
        }
    }
    assert_eq!(service.call("team:nope.nothing", &Value::Null).unwrap_err().code, -32601);
    assert_eq!(service.call("team:store.nothing", &Value::Null).unwrap_err().code, 1, "the store check comes first");
    let mut sorted = METHODS.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), METHODS.len(), "no name twice");
}

#[test]
fn a_server_is_configured_and_signed_in_through_the_methods() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(dir.path());
    let identity = call(
        &service,
        "team:store.configure",
        json!({ "serverName": "Acme Team Server", "username": "owner.one", "password": PASSWORD }),
    );
    assert_eq!(identity["serverName"], "Acme Team Server");
    assert_eq!(call(&service, "team:store.state", Value::Null)["configured"], true);
    let error = service
        .call(
            "team:store.configure",
            &json!({ "serverName": "Acme Team Server", "username": "x.y.z", "password": PASSWORD }),
        )
        .unwrap_err();
    assert_eq!(error.message, "The team server is already configured.");

    let signed_in = call(&service, "team:store.login", json!({ "username": "owner.one", "password": PASSWORD }));
    let token = signed_in["sessionToken"].as_str().unwrap().to_string();
    assert_eq!(call(&service, "team:store.authenticate", json!({ "token": token }))["username"], "owner.one");
    assert_eq!(call(&service, "team:store.authenticate", json!({ "token": "nope" })), Value::Null);
    let session = call(&service, "team:store.authenticateSession", json!({ "token": token }));
    assert_eq!(session["member"]["role"], "owner");

    // An HTTP request through the host method: headers as an object, body as text.
    let answer = call(
        &service,
        "team:host.request",
        json!({
            "method": "GET", "target": "/v1/me",
            "headers": { "authorization": format!("Bearer {token}"), "codebot-protocol-version": "8", "codebot-app-version": "1.0.0" },
            "remoteAddress": "127.0.0.1",
        }),
    );
    assert_eq!(answer["kind"], "json");
    assert_eq!(answer["status"], 200);
    assert_eq!(answer["value"]["username"], "owner.one");

    // A route that needs a body asks for it, then answers.
    let login = json!({ "method": "POST", "target": "/v1/auth/login", "headers": [["CodeBot-Protocol-Version", "8"], ["CodeBot-App-Version", "1.0.0"]] });
    assert_eq!(call(&service, "team:host.request", login.clone())["kind"], "needBody");
    let mut with_body = login;
    with_body["body"] = json!(json!({ "username": "owner.one", "password": PASSWORD }).to_string());
    let answered = call(&service, "team:host.request", with_body);
    assert_eq!((answered["kind"].as_str(), answered["status"].as_u64()), (Some("json"), Some(200)));
    assert!(answered["value"]["sessionToken"].as_str().unwrap().len() >= 20);

    // A peer without protocol headers is told to update, a route of TS is left alone.
    let issue = call(&service, "team:host.request", json!({ "method": "GET", "target": "/v1/me" }));
    assert_eq!(issue["status"], 426);
    let other = call(
        &service,
        "team:host.request",
        json!({ "method": "GET", "target": "/v1/agents", "headers": { "authorization": format!("Bearer {token}"), "codebot-protocol-version": "8", "codebot-app-version": "1.0.0" } }),
    );
    assert_eq!(other["kind"], "unmatched");
}

#[test]
fn the_file_is_kept_between_opens() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(dir.path());
    call(
        &service,
        "team:store.configure",
        json!({ "serverName": "Acme Team Server", "username": "owner.one", "password": PASSWORD }),
    );
    let invite = call(&service, "team:store.createInvite", json!({ "role": "member" }));
    call(&service, "team:host.close", Value::Null);
    assert!(service.call("team:store.state", &Value::Null).is_err());
    let again = TeamService::new();
    let opened = call(&again, "team:host.open", json!({ "path": dir.path().join("team.json") }));
    assert_eq!(opened["configured"], true);
    let preview = call(&again, "team:store.previewInvite", json!({ "token": invite["token"] }));
    assert_eq!(preview["role"], "member");
    // A read only reader sees the host and never writes.
    let reader = TeamService::new();
    let opened = call(&reader, "team:host.open", json!({ "path": dir.path().join("team.json"), "readOnly": true }));
    assert_eq!(opened["configured"], true);
    let error = reader.call("team:store.createInvite", &json!({ "role": "member" })).unwrap_err();
    assert!(error.message.contains("could not be read"), "{}", error.message);
}

#[test]
fn bad_params_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(dir.path());
    assert_eq!(service.call("team:store.login", &json!({ "username": 5 })).unwrap_err().code, -32602);
    assert_eq!(service.call("team:store.createInvite", &json!({ "role": "boss" })).unwrap_err().code, -32602);
    assert_eq!(service.call("team:host.request", &json!({ "method": "GET" })).unwrap_err().code, -32602);
    assert_eq!(
        service.call("team:host.request", &json!({ "method": "GET", "target": "/", "headers": 7 })).unwrap_err().code,
        -32602
    );
    assert_eq!(
        service
            .call("team:host.request", &json!({ "method": "GET", "target": "/", "bodyBase64": "***" }))
            .unwrap_err()
            .code,
        -32602
    );
    assert_eq!(service.call("team:host.config", &json!({ "servedCapabilities": [1] })).unwrap_err().code, -32602);
    let remote = call(&service, "team:store.state", Value::Null);
    assert_eq!(remote["configured"], false);
}

/// The file text of a configured server, as TS would hold it.
fn configured_file() -> String {
    let io = codebot_team::store::MemoryIo::new();
    let mut store = codebot_team::store::TeamStore::new(io.clone(), codebot_team::store::system_clock);
    store.initialize().unwrap();
    store.configure("Acme Team Server", "owner.one", PASSWORD).unwrap();
    io.text().unwrap()
}

#[test]
fn the_stateless_method_asks_for_state_and_body_and_hands_back_changes() {
    let service = TeamService::new();
    let identity = json!({ "method": "GET", "target": "/v1/identity" });
    let first = call(&service, "team:host.handle", identity.clone());
    assert_eq!(first, json!({ "outcome": { "kind": "needState" }, "state": null }));
    let mut with_state = identity;
    with_state["state"] = json!(configured_file());
    let answered = call(&service, "team:host.handle", with_state.clone());
    assert_eq!(answered["outcome"]["value"]["serverName"], "Acme Team Server");
    assert_eq!(answered["state"], Value::Null, "a read changes nothing");

    // A route of TS (not public, no session) is left alone and needs no state.
    let other = call(&service, "team:host.handle", json!({ "method": "GET", "target": "/v1/agents" }));
    assert_eq!(other["outcome"]["kind"], "unmatched");
    // Without a session the member routes are not reached: the stop is `unmatched`, not 401.
    let me =
        call(&service, "team:host.handle", json!({ "method": "GET", "target": "/v1/me", "state": configured_file() }));
    assert_eq!(me["outcome"]["kind"], "unmatched");

    // Sign in: the body comes second, the new session is in the returned file.
    let mut login = json!({ "method": "POST", "target": "/v1/auth/login", "state": configured_file() });
    assert_eq!(call(&service, "team:host.handle", login.clone())["outcome"]["kind"], "needBody");
    login["body"] = json!(json!({ "username": "owner.one", "password": PASSWORD }).to_string());
    let signed_in = call(&service, "team:host.handle", login);
    assert_eq!(signed_in["outcome"]["status"], 200);
    let file = signed_in["state"].as_str().expect("the session is saved").to_string();
    assert!(file.ends_with('\n'));
    let member = signed_in["outcome"]["value"]["member"].clone();
    let token = signed_in["outcome"]["value"]["sessionToken"].as_str().unwrap().to_string();

    // A member route with the session TS authenticated.
    let session = json!({ "member": member, "sessionId": "s1", "sessionExpiresAt": "2027-01-01T00:00:00.000Z" });
    let member_request = |method: &str, target: &str, state: Option<&str>| {
        let mut request = json!({
            "method": method, "target": target, "session": session,
            "headers": { "authorization": format!("Bearer {token}") },
        });
        if let Some(state) = state {
            request["state"] = json!(state);
        }
        request
    };
    assert_eq!(
        call(&service, "team:host.handle", member_request("GET", "/v1/me", None))["outcome"]["kind"],
        "needState"
    );
    let listed = call(&service, "team:host.handle", member_request("GET", "/v1/team/sessions", Some(&file)));
    assert_eq!(listed["outcome"]["value"].as_array().unwrap().len(), 1);
    // A route TS owns needs no state and goes back as `unmatched`.
    let agents = call(&service, "team:host.handle", member_request("GET", "/v1/agents", None));
    assert_eq!(agents["outcome"]["kind"], "unmatched");
    // Logout changes the file and carries the effects with the session id TS gave.
    let out = call(&service, "team:host.handle", member_request("POST", "/v1/auth/logout", Some(&file)));
    assert_eq!(out["outcome"]["status"], 204);
    assert_eq!(out["outcome"]["effects"][0], json!({ "kind": "revokeRemoteScreenSession", "sessionId": "s1" }));
    let after = out["state"].as_str().expect("the session is gone from the file");
    assert_ne!(after, file);
    let relisted = call(&service, "team:host.handle", member_request("GET", "/v1/team/sessions", Some(after)));
    assert_eq!(relisted["outcome"]["value"], json!([]));
}

#[test]
fn the_stateless_method_keeps_the_sign_in_limit_between_requests() {
    let service = TeamService::new();
    let file = configured_file();
    let attempt = || {
        call(
            &service,
            "team:host.handle",
            json!({
                "method": "POST", "target": "/v1/auth/login", "state": file, "remoteAddress": "9.9.9.9",
                "body": json!({ "username": "owner.one", "password": "wrong password!!" }).to_string(),
            }),
        )["outcome"]["status"]
            .as_u64()
            .unwrap()
    };
    for _ in 0..5 {
        assert_eq!(attempt(), 400);
    }
    assert_eq!(attempt(), 429);
}

#[test]
fn the_host_config_reaches_the_stateless_method() {
    let service = TeamService::new();
    call(&service, "team:host.config", json!({ "appVersion": "1.2.3", "servedCapabilities": ["installed-skills"] }));
    let answer = call(
        &service,
        "team:host.handle",
        json!({ "method": "GET", "target": "/v1/compatibility", "headers": { "codebot-protocol-version": "8" } }),
    );
    assert_eq!(answer["outcome"]["value"]["appVersion"], "1.2.3");
    assert_eq!(answer["outcome"]["value"]["capabilities"], json!(["installed-skills"]));
}

/// The WebRTC sessions live in the memory of the TS store. They come with the file text, so the member and session
/// lists and the session revoke see them as TS does; a revoke hands back `closeRemoteSession` for the TS store.
#[test]
fn the_stateless_method_sees_the_remote_sessions_of_typescript() {
    let service = TeamService::new();
    let file = configured_file();
    let mut login = json!({ "method": "POST", "target": "/v1/auth/login", "state": file });
    login["body"] = json!(json!({ "username": "owner.one", "password": PASSWORD }).to_string());
    let signed_in = call(&service, "team:host.handle", login);
    let file = signed_in["state"].as_str().unwrap().to_string();
    let owner = signed_in["outcome"]["value"]["member"].clone();
    let far = "2999-01-01T00:00:00.000Z";
    let peer = json!({
        "id": "m-peer", "username": "peer.user", "email": null, "name": null, "role": "admin",
        "createdAt": "2026-01-01T00:00:00.000Z", "disabled": false,
    });
    let mut owner_peer = owner.clone();
    owner_peer["role"] = json!("owner");
    let remote = json!([
        { "sessionId": "r-peer", "member": peer, "createdAt": "2026-01-02T00:00:00.000Z", "sessionExpiresAt": far },
        { "sessionId": "r-owner", "member": owner_peer, "createdAt": "2026-01-01T00:00:00.000Z", "sessionExpiresAt": far },
    ]);
    let as_member = |member: &Value, method: &str, target: &str| {
        json!({
            "method": method, "target": target, "state": file, "remoteSessions": remote,
            "session": { "member": member, "sessionId": "s-caller", "sessionExpiresAt": far },
        })
    };

    let members = call(&service, "team:host.handle", as_member(&owner, "GET", "/v1/team/members"));
    let names: Vec<&str> =
        members["outcome"]["value"].as_array().unwrap().iter().map(|m| m["username"].as_str().unwrap()).collect();
    assert_eq!(names, ["owner.one", "peer.user"], "a remote member that is not stored is listed after the stored ones");
    let sessions = call(&service, "team:host.handle", as_member(&owner, "GET", "/v1/team/sessions"));
    let ids: Vec<&str> =
        sessions["outcome"]["value"].as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap()).collect();
    assert_eq!(ids[1..], ["r-peer", "r-owner"], "remote sessions keep the order TS opened them in");

    // An administrator cannot end the owner's WebRTC session (TS finds it in `listSessions`).
    let refused = call(&service, "team:host.handle", as_member(&peer, "DELETE", "/v1/team/sessions/r-owner"));
    assert_eq!(refused["outcome"]["status"], 400);
    assert_eq!(refused["outcome"]["value"]["error"], "The owner account cannot be changed.");

    // The owner can; the TS store is told to close it, first.
    let revoked = call(&service, "team:host.handle", as_member(&owner, "DELETE", "/v1/team/sessions/r-peer"));
    assert_eq!(revoked["outcome"]["status"], 204);
    assert_eq!(revoked["outcome"]["effects"][0], json!({ "kind": "closeRemoteSession", "sessionId": "r-peer" }));
    assert_eq!(revoked["outcome"]["effects"][1], json!({ "kind": "sessionRevoked", "sessionId": "r-peer" }));
    assert_eq!(revoked["state"], Value::Null, "the file holds no remote session, so it is unchanged");

    let bad = service.call(
        "team:host.handle",
        &json!({ "method": "GET", "target": "/v1/identity", "remoteSessions": [{ "sessionId": 1 }] }),
    );
    assert_eq!(bad.unwrap_err().code, -32602);
}

/// The sign-in limit counts by the source TS worked out (`#rateLimitSource`): two WebRTC peers behind one address are
/// two sources, as in TS.
#[test]
fn the_stateless_method_counts_sign_ins_by_the_source_typescript_gives() {
    let service = TeamService::new();
    let file = configured_file();
    let attempt = |source: &str| {
        call(
            &service,
            "team:host.handle",
            json!({
                "method": "POST", "target": "/v1/auth/login", "state": file, "remoteAddress": "127.0.0.1",
                "rateLimitSource": source,
                "body": json!({ "username": "owner.one", "password": "wrong password!!" }).to_string(),
            }),
        )["outcome"]["status"]
            .as_u64()
            .unwrap()
    };
    for _ in 0..5 {
        assert_eq!(attempt("webrtc:a"), 400);
    }
    assert_eq!(attempt("webrtc:a"), 429);
    assert_eq!(attempt("webrtc:b"), 400, "another peer has its own count");
    assert_eq!(attempt("127.0.0.1"), 400);
}
