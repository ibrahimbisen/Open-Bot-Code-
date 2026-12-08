//! Sunshine REST / Moonlight bootstrap + pairing / HTTPS readiness against fake servers (a pinned-certificate HTTPS server and a
//! plain HTTP server on 127.0.0.1). The expected request sequences are the ones `sunshine-moonlight-runtime.ts` makes.

use base64::Engine;
use codebot_remote::api::{self, ApiError, Diag, LocalDisplay, MoonlightApi, NativeDisplay, SunshineApi};
use codebot_remote::http::HttpError;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

#[derive(Debug, Clone)]
struct Seen {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

struct Reply {
    status: u16,
    chunks: Vec<(String, Option<Arc<AtomicBool>>)>,
    chunked: bool,
}

fn json_reply(status: u16, v: Value) -> Reply {
    Reply { status, chunks: vec![(v.to_string(), None)], chunked: false }
}

type Handler = Arc<dyn Fn(&Seen) -> Reply + Send + Sync>;

struct Fake {
    port: u32,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Fake {
    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

#[allow(deprecated)]
async fn serve(tls: bool, handler: Handler) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = u32::from(listener.local_addr().unwrap().port());
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let acceptor = tls.then(|| {
        let cert = codebot_remote::http::pem_to_der(&std::fs::read_to_string(fixture("fake-sunshine.crt")).unwrap()).unwrap();
        let key_pem = std::fs::read_to_string(fixture("fake-sunshine-pkcs8.der.b64")).unwrap();
        let body: String = key_pem.lines().filter(|l| !l.starts_with("-----")).collect();
        let key = base64::engine::general_purpose::STANDARD.decode(body).unwrap();
        let config = ServerConfig::builder_with_provider(Arc::new(tokio_rustls::rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![CertificateDer::from(cert)], PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)))
            .unwrap();
        TlsAcceptor::from(Arc::new(config))
    });
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else { return };
            let (acceptor, handler, log) = (acceptor.clone(), handler.clone(), log.clone());
            tokio::spawn(async move {
                match acceptor {
                    Some(a) => {
                        if let Ok(stream) = a.accept(tcp).await {
                            let _ = handle(stream, handler, log).await;
                        }
                    }
                    None => {
                        let _ = handle(tcp, handler, log).await;
                    }
                }
            });
        }
    });
    Fake { port, seen }
}

async fn handle<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(stream: S, handler: Handler, log: Arc<Mutex<Vec<Seen>>>) -> std::io::Result<()> {
    use tokio::io::AsyncBufReadExt;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
    let mut headers = HashMap::new();
    loop {
        let mut h = String::new();
        reader.read_line(&mut h).await?;
        let h = h.trim_end().to_string();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).await?;
    let seen = Seen { method, path, headers, body: String::from_utf8_lossy(&body).into_owned() };
    log.lock().unwrap().push(seen.clone());
    let reply = handler(&seen);
    let mut out = reader.into_inner();
    let head = if reply.chunked { format!("HTTP/1.1 {} X\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n", reply.status) } else {
        let total: usize = reply.chunks.iter().map(|c| c.0.len()).sum();
        format!("HTTP/1.1 {} X\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n", reply.status)
    };
    out.write_all(head.as_bytes()).await?;
    for (text, wait) in reply.chunks {
        if let Some(flag) = wait {
            for _ in 0..200 {
                if flag.load(Ordering::SeqCst) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        if reply.chunked {
            out.write_all(format!("{:x}\r\n{text}\r\n", text.len()).as_bytes()).await?;
        } else {
            out.write_all(text.as_bytes()).await?;
        }
        out.flush().await?;
    }
    if reply.chunked {
        out.write_all(b"0\r\n\r\n").await?;
    }
    out.shutdown().await
}

fn sunshine_api(port: u32, cert: &str) -> SunshineApi {
    SunshineApi { https_port: port, username: "user".into(), password: "pw".into(), cert_path: fixture(cert) }
}

fn basic(user: &str, pw: &str) -> String {
    format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pw}")))
}

// ---- readiness ----

#[tokio::test]
async fn https_readiness_needs_the_pinned_certificate() {
    let fake = serve(true, Arc::new(|_| json_reply(404, json!({})))).await;
    // any answer counts, even 404 (TS: response.resume())
    assert!(api::sunshine_https_up(fake.port, &fixture("fake-sunshine.crt")).await.is_ok());
    // a different pinned certificate is refused
    let err = api::sunshine_https_up(fake.port, &fixture("other.crt")).await.unwrap_err();
    assert!(matches!(err, HttpError::TlsUnexpected), "{err:?}");
    // missing certificate file, nothing listening
    assert!(api::sunshine_https_up(fake.port, &fixture("nope.pem")).await.is_err());
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = u32::from(closed.local_addr().unwrap().port());
    drop(closed);
    assert!(api::sunshine_https_up(port, &fixture("fake-sunshine.crt")).await.is_err());
}

#[tokio::test]
async fn moonlight_readiness_sends_slot_header_and_wants_2xx() {
    let fake = serve(false, Arc::new(|s| if s.headers.contains_key("x-test-header") { json_reply(200, json!({})) } else { json_reply(401, json!({})) })).await;
    assert!(api::moonlight_http_up(fake.port, "X-Test-Header").await);
    assert!(!api::moonlight_http_up(fake.port, "X-Other").await);
    assert_eq!(fake.seen()[0].headers["x-test-header"], "codebot-remote-slot-1");
    assert_eq!(fake.seen()[0].path, "/api/authenticate");
}

// ---- Sunshine REST ----

#[tokio::test]
async fn sunshine_rest_calls_and_schema_checks() {
    let handler: Handler = Arc::new(|s| match (s.method.as_str(), s.path.as_str()) {
        ("GET", "/api/codebot/setup") => json_reply(200, json!({"hostName":"mac","username":"me","screenRecording":"allowed","accessibility":"blocked","guiSession":"allowed","displays":"unavailable","restartRequired":false,"extra":1})),
        ("GET", "/api/codebot/test") => json_reply(200, json!({"active":true,"mouse":true,"keyboard":false,"code":"1234"})),
        ("POST", "/api/codebot/test") | ("POST", "/api/codebot/display") => json_reply(200, json!({})),
        ("GET", "/api/codebot/displays") => json_reply(200, json!({"displays":[{"id":"a","name":"A","x":0,"y":0},{"id":"b","name":"B"}]})),
        _ => json_reply(500, json!({})),
    });
    let fake = serve(true, handler).await;
    let api = sunshine_api(fake.port, "fake-sunshine.crt");
    let setup = api.setup().await.unwrap();
    assert_eq!(setup.host_name, "mac");
    assert_eq!(setup.accessibility, api::Allowed::Blocked);
    assert_eq!(api.test("status", None).await.unwrap().code, "1234");
    api.test("start", Some("a")).await.unwrap();
    api.switch_display("b").await.unwrap();
    assert_eq!(api.native_displays().await.unwrap().len(), 2);
    let seen = fake.seen();
    assert_eq!(seen[0].headers["authorization"], basic("user", "pw"));
    assert_eq!(seen[0].headers["accept"], "application/json");
    // `start`: POST the action, then read the status
    assert_eq!((seen[2].method.as_str(), seen[2].path.as_str()), ("POST", "/api/codebot/test"));
    assert_eq!(serde_json::from_str::<Value>(&seen[2].body).unwrap(), json!({"action":"start","displayId":"a"}));
    assert_eq!((seen[3].method.as_str(), seen[3].path.as_str()), ("GET", "/api/codebot/test"));
    assert_eq!(seen[4].headers["content-type"], "application/json");
    assert_eq!(serde_json::from_str::<Value>(&seen[4].body).unwrap(), json!({"displayId":"b"}));
}

#[tokio::test]
async fn sunshine_errors_status_schema_and_wrong_certificate() {
    let fake = serve(
        true,
        Arc::new(|s| match s.path.as_str() {
            "/api/codebot/setup" => json_reply(200, json!({"hostName":"x","username":"y","screenRecording":"maybe","accessibility":"allowed","guiSession":"allowed","displays":"allowed","restartRequired":false})),
            "/api/codebot/test" => json_reply(200, json!({"active":true,"mouse":true,"keyboard":true,"code":"12a4"})),
            "/api/codebot/displays" => json_reply(200, json!({"displays":[{"id":"","name":"A"}]})),
            _ => json_reply(401, json!({})),
        }),
    )
    .await;
    let api = sunshine_api(fake.port, "fake-sunshine.crt");
    assert!(matches!(api.setup().await, Err(ApiError::Decode(_))));
    assert!(matches!(api.test("status", None).await, Err(ApiError::Decode(_))));
    assert!(matches!(api.native_displays().await, Err(ApiError::Decode(_))));
    assert!(matches!(api.switch_display("x").await, Err(ApiError::Sunshine(401))));
    let wrong = sunshine_api(fake.port, "other.crt");
    assert!(matches!(wrong.setup().await, Err(ApiError::Http(HttpError::TlsUnexpected))));
}

#[test]
fn merge_displays_matches_by_id_origin_then_position() {
    let local = |id: &str, origin: Option<(i64, i64)>, primary: bool| LocalDisplay { id: id.into(), label: format!("L{id}"), width: 10, height: 20, primary, origin };
    let native = |id: &str, x: Option<i64>, y: Option<i64>| NativeDisplay { id: id.into(), name: id.into(), x, y };
    let merged = api::merge_displays(&[native("1", None, None), native("9", Some(5), Some(6)), native("z", None, None)], &[local("1", None, true), local("2", Some((5, 6)), false), local("3", None, false)]);
    let labels: Vec<_> = merged.iter().map(|d| (d.id.as_str(), d.label.as_str(), d.primary)).collect();
    assert_eq!(labels, vec![("1", "L1", true), ("9", "L2", false), ("z", "L3", false)]);
    // nothing to match: the local list is used
    let fallback = api::merge_displays(&[native("q", None, None)], &[]);
    assert!(fallback.is_empty());
    let fallback = api::merge_displays(&[], &[local("1", None, true)]);
    assert_eq!(fallback[0].id, "1");
}

// ---- Moonlight bootstrap + pairing ----

#[derive(Default)]
struct MoonState {
    hosts: HashMap<String, Vec<(i64, bool)>>,
    next_id: i64,
    pin_posted: Arc<AtomicBool>,
}

struct Rig {
    sunshine: Fake,
    moonlight: Fake,
    state: Arc<Mutex<MoonState>>,
    dir: tempfile::TempDir,
}

fn moon_user(s: &Seen) -> String {
    s.headers.get("x-codebot-remote-test").cloned().unwrap_or_default()
}

async fn rig(pair_script: fn(&Arc<AtomicBool>) -> Reply, pending: Value, preexisting: Vec<(&str, i64, bool)>) -> Rig {
    let state = Arc::new(Mutex::new(MoonState { next_id: 100, ..Default::default() }));
    for (user, id, paired) in preexisting {
        state.lock().unwrap().hosts.entry(user.into()).or_default().push((id, paired));
    }
    let flag = state.lock().unwrap().pin_posted.clone();
    let flag_for_sunshine = flag.clone();
    let sunshine = serve(
        true,
        Arc::new(move |s| match (s.method.as_str(), s.path.as_str()) {
            ("GET", "/api/pin") => json_reply(200, pending.clone()),
            ("POST", "/api/pin") => {
                flag_for_sunshine.store(true, Ordering::SeqCst);
                json_reply(200, json!({}))
            }
            _ => json_reply(404, json!({})),
        }),
    )
    .await;
    let st = state.clone();
    let moonlight = serve(
        false,
        Arc::new(move |s| {
            let user = moon_user(s);
            let mut st = st.lock().unwrap();
            let (path, query) = s.path.split_once('?').unwrap_or((s.path.as_str(), ""));
            match (s.method.as_str(), path) {
                ("GET", "/api/hosts") => {
                    let hosts: Vec<Value> = st.hosts.get(&user).into_iter().flatten().map(|(id, p)| json!({"host_id": id, "paired": if *p {"Paired"} else {"NotPaired"}})).collect();
                    json_reply(200, json!({"hosts": hosts}))
                }
                ("POST", "/api/host") => {
                    st.next_id += 1;
                    let id = st.next_id;
                    st.hosts.entry(user).or_default().push((id, false));
                    json_reply(200, json!({"host": {"host_id": id, "paired": "NotPaired"}}))
                }
                ("DELETE", "/api/host") => {
                    let id: i64 = query.trim_start_matches("host_id=").parse().unwrap();
                    st.hosts.entry(user).or_default().retain(|(h, _)| *h != id);
                    json_reply(200, json!({}))
                }
                ("POST", "/api/pair") => {
                    let id = serde_json::from_str::<Value>(&s.body).unwrap()["host_id"].as_i64().unwrap();
                    for h in st.hosts.entry(user).or_default().iter_mut() {
                        if h.0 == id {
                            h.1 = true;
                        }
                    }
                    pair_script(&st.pin_posted)
                }
                ("GET", "/api/role") => json_reply(200, json!({"role":{"permissions":{"allow_transport_webrtc":true,"allow_transport_websockets":false}}})),
                ("GET", "/api/apps") => json_reply(200, json!({"apps":[{"app_id":7,"title":"Steam"},{"app_id":8,"title":"Desktop"}]})),
                _ => json_reply(404, json!({})),
            }
        }),
    )
    .await;
    Rig { sunshine, moonlight, state, dir: tempfile::tempdir().unwrap() }
}

fn happy_pairing(flag: &Arc<AtomicBool>) -> Reply {
    Reply {
        status: 200,
        chunked: true,
        chunks: vec![("{\"Pin\":\"4321\"}\n".into(), None), ("{\"Paired\":{\"host_id\":1}}\n".into(), Some(flag.clone()))],
    }
}

fn pending_ok() -> Value {
    json!({"pairings":[
        {"id":"0123456789abcdef0123456789abcdef","name":"pair-me","address":"::ffff:127.0.0.1"},
        {"id":"ffffffffffffffffffffffffffffffff","name":"someone-else","address":"127.0.0.1"}]})
}

async fn run_bootstrap(r: &Rig) -> Result<api::Bootstrapped, ApiError> {
    let sun = sunshine_api(r.sunshine.port, "fake-sunshine.crt");
    let moon = MoonlightApi { port: r.moonlight.port, header: "X-CodeBot-Remote-Test".into() };
    moon.bootstrap(&sun, "pair-me", r.dir.path(), 47989, &Diag(None)).await
}

#[tokio::test]
async fn bootstrap_creates_pairs_and_picks_desktop() {
    let r = rig(happy_pairing, pending_ok(), vec![]).await;
    let done = run_bootstrap(&r).await.unwrap();
    assert_eq!(done.host_ids.len(), 4);
    assert_eq!(done.host_id, done.host_ids[0]);
    assert_eq!(done.desktop_app_id, 8, "Desktop beats the first app");
    let seen = r.moonlight.seen();
    // per slot: list, create host with the Sunshine HTTP port, pair, role check
    let slot1: Vec<_> = seen.iter().take(4).map(|s| (s.method.as_str(), s.path.as_str(), moon_user(s))).collect();
    assert_eq!(
        slot1,
        vec![("GET", "/api/hosts", "codebot-remote-slot-1".into()), ("POST", "/api/host", "codebot-remote-slot-1".into()), ("POST", "/api/pair", "codebot-remote-slot-1".into()), ("GET", "/api/role", "codebot-remote-slot-1".into())]
    );
    assert_eq!(serde_json::from_str::<Value>(&seen[1].body).unwrap(), json!({"address":"127.0.0.1","http_port":47989}));
    assert!(seen.last().unwrap().path.starts_with("/api/apps?host_id="));
    // the PIN went to Sunshine with the matching pairing id (not the other client's)
    let pins: Vec<_> = r.sunshine.seen().into_iter().filter(|s| s.method == "POST").collect();
    assert_eq!(pins.len(), 4);
    assert_eq!(serde_json::from_str::<Value>(&pins[0].body).unwrap(), json!({"pairing_id":"0123456789abcdef0123456789abcdef","pin":"4321","name":"CodeBot Remote Desktop"}));
    // endpoint remembered with mode 0600
    let endpoint = std::fs::read_to_string(r.dir.path().join("moonlight-endpoint.json")).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&endpoint).unwrap(), json!({"port":47989}));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(r.dir.path().join("moonlight-endpoint.json")).unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[tokio::test]
async fn bootstrap_reuses_paired_hosts_when_endpoint_unchanged_and_replaces_them_when_changed() {
    let pre = || (0..4).map(|i| (format!("codebot-remote-slot-{}", i + 1), i as i64 + 1, true)).collect::<Vec<_>>();
    let pre_refs = |v: &Vec<(String, i64, bool)>| v.iter().map(|(u, i, p)| (Box::leak(u.clone().into_boxed_str()) as &str, *i, *p)).collect::<Vec<_>>();
    // unchanged: nothing is created, deleted or paired
    let r = rig(happy_pairing, pending_ok(), pre_refs(&pre())).await;
    std::fs::write(r.dir.path().join("moonlight-endpoint.json"), r#"{"port":47989}"#).unwrap();
    let done = run_bootstrap(&r).await.unwrap();
    assert_eq!(done.host_ids, vec![1, 2, 3, 4]);
    assert!(r.moonlight.seen().iter().all(|s| s.method == "GET"));
    // changed: old hosts are deleted and new ones paired
    let r = rig(happy_pairing, pending_ok(), pre_refs(&pre())).await;
    std::fs::write(r.dir.path().join("moonlight-endpoint.json"), r#"{"port":1111}"#).unwrap();
    let done = run_bootstrap(&r).await.unwrap();
    assert!(done.host_ids.iter().all(|id| *id > 100));
    assert_eq!(r.moonlight.seen().iter().filter(|s| s.method == "DELETE").count(), 4);
    assert!(r.state.lock().unwrap().hosts.values().all(|v| v.len() == 1 && v[0].1));
}

#[tokio::test]
async fn pairing_failures() {
    // Moonlight refuses
    let r = rig(|_| Reply { status: 200, chunked: false, chunks: vec![("\"PairError\"\n".into(), None)] }, pending_ok(), vec![]).await;
    assert!(matches!(run_bootstrap(&r).await, Err(ApiError::RejectedPairing)));
    // stream ends without a PIN
    let r = rig(|_| Reply { status: 200, chunked: false, chunks: vec![(String::new(), None)] }, pending_ok(), vec![]).await;
    assert!(matches!(run_bootstrap(&r).await, Err(ApiError::NoPin)));
    // stream ends after the PIN without Paired
    let r = rig(|_| Reply { status: 200, chunked: true, chunks: vec![("{\"Pin\":\"1\"}\n".into(), None)] }, pending_ok(), vec![]).await;
    assert!(matches!(run_bootstrap(&r).await, Err(ApiError::PairingIncomplete)));
    // HTTP error
    let r = rig(|_| json_reply(503, json!({})), pending_ok(), vec![]).await;
    assert!(matches!(run_bootstrap(&r).await, Err(ApiError::PairingHttp(503))));
    // two matching requests from this machine
    let two = json!({"pairings":[
        {"id":"0123456789abcdef0123456789abcdef","name":"pair-me","address":"127.0.0.1"},
        {"id":"abcdefabcdefabcdefabcdefabcdefab","name":"pair-me","address":"::1"}]});
    let r = rig(happy_pairing, two, vec![]).await;
    assert!(matches!(run_bootstrap(&r).await, Err(ApiError::AmbiguousPairing)));
    // garbage line
    let r = rig(|_| Reply { status: 200, chunked: false, chunks: vec![("not json\n".into(), None)] }, pending_ok(), vec![]).await;
    assert!(matches!(run_bootstrap(&r).await, Err(ApiError::Decode(_))));
}

#[tokio::test]
async fn pairing_request_from_another_address_is_never_taken() {
    let remote_only = json!({"pairings":[{"id":"0123456789abcdef0123456789abcdef","name":"pair-me","address":"10.0.0.5"}]});
    let r = rig(happy_pairing, remote_only, vec![]).await;
    let sun = sunshine_api(r.sunshine.port, "fake-sunshine.crt");
    // would poll for 10 s; shorten with a timeout and check that it is still waiting (no match)
    let waited = tokio::time::timeout(Duration::from_millis(700), sun.wait_for_pairing_request("pair-me")).await;
    assert!(waited.is_err());
}

#[tokio::test]
async fn moonlight_api_errors() {
    let moon_fail = serve(false, Arc::new(|_| json_reply(500, json!({})))).await;
    let sun = sunshine_api(1, "fake-sunshine.crt");
    let moon = MoonlightApi { port: moon_fail.port, header: "X-H".into() };
    let dir = tempfile::tempdir().unwrap();
    assert!(matches!(moon.bootstrap(&sun, "p", dir.path(), 1, &Diag(None)).await, Err(ApiError::Moonlight(500))));
    let empty = serve(false, Arc::new(|_| Reply { status: 200, chunked: false, chunks: vec![(String::new(), None)] })).await;
    let moon = MoonlightApi { port: empty.port, header: "X-H".into() };
    assert!(matches!(moon.bootstrap(&sun, "p", dir.path(), 1, &Diag(None)).await, Err(ApiError::EmptyResponse)));
    // not the embedded build
    let bad_role = serve(false, Arc::new(|_| json_reply(200, json!({"role":{"permissions":{"allow_transport_webrtc":true,"allow_transport_websockets":true}}})))).await;
    let moon = MoonlightApi { port: bad_role.port, header: "X-H".into() };
    assert!(matches!(moon.assert_embedded("u").await, Err(ApiError::NotEmbedded)));
}
