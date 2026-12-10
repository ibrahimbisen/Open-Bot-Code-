//! The webhook and GitHub routes of the relay ingress (`relay::RelayIngress`) against the TypeScript ingress.
//! tests/fixtures/relay-routes.json (`tools/record-relay-routes.ts`) has what the REAL `SignalIngress` did at each step
//! of each scenario against a local mock of the signal service: the `hello` of each socket (its keys in order), the
//! frames it sent back, how each socket ended, the readiness of the routes, the state, and what the handlers got in
//! the order they were called. The same steps run here against the Rust ingress and the local mock; what is seen at
//! each step must be the same, key order included. No real service is called.
mod common;
mod relay_support;

use async_trait::async_trait;
use codebot_messaging::ingress::{Ingress, Release};
use codebot_messaging::relay::{
    Bootstrap, GithubDelivery, GithubHandler, HostAccess, RelayAccount, RelayIngress, RelayTimings,
    RouteTicket, WebhookDelivery, WebhookHandler,
};
use codebot_messaging::types::Platform;
use futures_util::future::BoxFuture;
use futures_util::{SinkExt, StreamExt};
use relay_support::{Peer, Signal, WAIT};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::{Instant, timeout_at};
use tokio_tungstenite::tungstenite::Message;

/// The TypeScript delays are seconds; these keep the same order of things in a fraction of the time.
fn timings() -> RelayTimings {
    RelayTimings {
        backoff_start: Duration::from_millis(200),
        backoff_limit: Duration::from_millis(1600),
        ping_interval: Duration::from_secs(600),
        pong_timeout: Duration::from_secs(10),
        ready_timeout: Duration::from_secs(10),
        ..RelayTimings::default()
    }
}

/// The account of the recorder: tickets that come after a moment, the webhook and GitHub ones refused on demand.
struct Account {
    signal_url: String,
    webhook_fails: AtomicBool,
    github_fails: AtomicBool,
}

async fn later() {
    tokio::time::sleep(Duration::from_millis(1)).await;
}

#[async_trait]
impl RelayAccount for Account {
    async fn host(&self) -> Result<HostAccess, String> {
        Ok(HostAccess {
            host_id: Some("h1".into()),
            signed_in: true,
        })
    }
    async fn ticket(&self, _host_id: &str) -> Result<Bootstrap, String> {
        later().await;
        Ok(Bootstrap {
            ticket: "ticket".into(),
            signal_url: self.signal_url.clone(),
        })
    }
    async fn slack_route(&self, _host_id: &str) -> Result<RouteTicket, String> {
        later().await;
        Ok(RouteTicket {
            ticket: "slack-ticket".into(),
            ids: None,
        })
    }
    async fn discord_route(&self, _host_id: &str) -> Result<String, String> {
        later().await;
        Ok("discord-ticket".into())
    }
    async fn webhook_route(&self, _host_id: &str) -> Result<String, String> {
        later().await;
        if self.webhook_fails.load(Ordering::SeqCst) {
            return Err("not now".into());
        }
        Ok("webhook-ticket".into())
    }
    async fn github_route(&self, _host_id: &str) -> Result<String, String> {
        later().await;
        if self.github_fails.load(Ordering::SeqCst) {
            return Err("not now".into());
        }
        Ok("github-ticket".into())
    }
    async fn telegram_route(&self, _host_id: &str) -> Option<RouteTicket> {
        later().await;
        Some(RouteTicket {
            ticket: "telegram-ticket".into(),
            ids: None,
        })
    }
    async fn queue_key(&self) -> Option<String> {
        None
    }
    async fn open_queued(&self, _host_id: &str, _sealed: &str) -> Option<Value> {
        None
    }
    async fn resolve_proxy(&self, _url: &str) -> String {
        "DIRECT".into()
    }
}

type Log = Arc<Mutex<Vec<Value>>>;
type Answers = Arc<Mutex<VecDeque<Value>>>;
type Gates = Arc<Mutex<HashMap<String, watch::Sender<bool>>>>;

fn gate(gates: &Gates, name: &str) -> watch::Receiver<bool> {
    gates
        .lock()
        .unwrap()
        .entry(name.to_string())
        .or_insert_with(|| watch::channel(false).0)
        .subscribe()
}

/// The next answer of a handler, as the recorder's handlers gave it: a status, a failure (the app answers 503 for
/// it), or a status once its gate opens.
fn answer(answers: &Answers, gates: &Gates) -> BoxFuture<'static, u16> {
    let next = answers
        .lock()
        .unwrap()
        .pop_front()
        .unwrap_or_else(|| json!({"status": 200}));
    let waiting = next
        .get("wait")
        .and_then(Value::as_str)
        .map(|name| gate(gates, name));
    Box::pin(async move {
        if let Some(mut waiting) = waiting {
            let _ = waiting.wait_for(|open| *open).await;
        }
        if next.get("fail").and_then(Value::as_bool) == Some(true) {
            return 503;
        }
        next["status"]
            .as_u64()
            .and_then(|status| u16::try_from(status).ok())
            .expect("a status")
    })
}

fn text(body: &[u8]) -> String {
    String::from_utf8(body.to_vec()).expect("a text body")
}

fn webhook_handler(log: &Log, answers: &Answers, gates: &Gates) -> WebhookHandler {
    let (log, answers, gates) = (Arc::clone(log), Arc::clone(answers), Arc::clone(gates));
    Arc::new(move |delivery: WebhookDelivery| {
        let mut seen = Map::new();
        seen.insert("routeId".into(), json!(delivery.route_id));
        seen.insert("deliveryId".into(), json!(delivery.delivery_id));
        seen.insert("timestamp".into(), json!(delivery.timestamp));
        seen.insert("signature".into(), json!(delivery.signature));
        seen.insert("body".into(), json!(text(&delivery.body)));
        if let Some(format) = &delivery.format {
            seen.insert("format".into(), json!(format));
        }
        log.lock().unwrap().push(json!({ "webhook": seen }));
        answer(&answers, &gates)
    })
}

struct Github {
    log: Log,
    answers: Answers,
    gates: Gates,
}

impl GithubHandler for Github {
    fn deliver(&self, delivery: GithubDelivery) -> BoxFuture<'static, u16> {
        self.log.lock().unwrap().push(json!({"github": {
            "event": delivery.event,
            "deliveryId": delivery.delivery_id,
            "body": text(&delivery.body),
        }}));
        answer(&self.answers, &self.gates)
    }
    fn offline(&self, from: u64, to: u64) -> BoxFuture<'static, ()> {
        self.log
            .lock()
            .unwrap()
            .push(json!({"offline": {"ordered": from > 0 && from <= to}}));
        Box::pin(async {})
    }
}

/// The end of the socket as the recorder saw it: the close code, or null when the connection just ended. A text
/// frame before the end fails the test (the recorder failed then too).
async fn end(peer: &mut Peer) -> Value {
    let deadline = Instant::now() + WAIT;
    loop {
        match timeout_at(deadline, peer.socket.next())
            .await
            .expect("the end in time")
        {
            Some(Ok(Message::Close(frame))) => {
                let _ = timeout_at(deadline, peer.socket.flush()).await;
                return json!({ "end": frame.map(|frame| u16::from(frame.code)) });
            }
            Some(Ok(Message::Text(text))) => panic!("a frame before the end: {text}"),
            Some(Ok(_)) => {}
            Some(Err(_)) | None => return json!({ "end": null }),
        }
    }
}

async fn until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn state_name(ingress: &RelayIngress) -> String {
    serde_json::to_value(ingress.state())
        .unwrap()
        .as_str()
        .unwrap()
        .to_string()
}

fn readiness(ingress: &RelayIngress) -> Value {
    json!({"webhookReady": ingress.webhook_ready(), "githubReady": ingress.github_ready()})
}

fn platform(name: &str) -> Platform {
    serde_json::from_value(json!(name)).expect("a platform")
}

/// Runs one recorded scenario and compares each step with what the TypeScript ingress did.
async fn replay(scenario: &Value) {
    let name = scenario["name"].as_str().unwrap();
    let mut signal = Signal::plain().await;
    let account = Arc::new(Account {
        signal_url: signal.url.clone(),
        webhook_fails: AtomicBool::new(false),
        github_fails: AtomicBool::new(false),
    });
    let ingress = RelayIngress::with_timings(account.clone(), timings());
    let log: Log = Arc::default();
    let gates: Gates = Arc::default();
    let mut seen_handled = 0;
    let mut holds: HashMap<String, Release> = HashMap::new();
    let mut peer: Option<Peer> = None;
    for (index, entry) in scenario["steps"].as_array().unwrap().iter().enumerate() {
        let step = &entry["step"];
        let at = format!("{name}, step {index}: {step}");
        let field = |key: &str| step.get(key).and_then(Value::as_str).unwrap_or_default();
        let seen: Option<Value> = match (field("app"), field("server")) {
            ("webhookAnswers", _) => {
                let answers: Answers = Arc::new(Mutex::new(
                    step["answers"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .cloned()
                        .collect(),
                ));
                ingress.handle_webhooks(Some(webhook_handler(&log, &answers, &gates)));
                None
            }
            ("webhooksOff", _) => {
                ingress.handle_webhooks(None);
                None
            }
            ("githubAnswers", _) => {
                let answers: Answers = Arc::new(Mutex::new(
                    step["answers"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .cloned()
                        .collect(),
                ));
                ingress.handle_github(Some(Arc::new(Github {
                    log: Arc::clone(&log),
                    answers,
                    gates: Arc::clone(&gates),
                })));
                None
            }
            ("githubOff", _) => {
                ingress.handle_github(None);
                None
            }
            ("acquire", _) => {
                let hold = match field("route") {
                    "webhooks" => ingress.acquire_webhooks(),
                    "github" => ingress.acquire_github(),
                    other => ingress.acquire(platform(other)),
                };
                holds.insert(field("hold").to_string(), hold);
                None
            }
            ("release", _) => {
                drop(holds.remove(field("hold")).expect("a hold"));
                None
            }
            ("reconnect", _) => {
                ingress.reconnect();
                None
            }
            ("tickets", _) => {
                if let Some(webhook) = step.get("webhook").and_then(Value::as_str) {
                    account
                        .webhook_fails
                        .store(webhook == "fail", Ordering::SeqCst);
                }
                if let Some(github) = step.get("github").and_then(Value::as_str) {
                    account
                        .github_fails
                        .store(github == "fail", Ordering::SeqCst);
                }
                None
            }
            ("open", _) => {
                gates
                    .lock()
                    .unwrap()
                    .entry(field("gate").to_string())
                    .or_insert_with(|| watch::channel(false).0)
                    .send_replace(true);
                None
            }
            ("readiness", _) => Some(readiness(&ingress)),
            ("awaitReadiness", _) => {
                let wanted = json!({"webhookReady": step["webhookReady"], "githubReady": step["githubReady"]});
                until(&at, || readiness(&ingress) == wanted).await;
                Some(readiness(&ingress))
            }
            ("awaitState", _) => {
                let wanted = field("state").to_string();
                until(&at, || state_name(&ingress) == wanted).await;
                Some(json!({ "state": wanted }))
            }
            ("handled", _) => {
                let count = usize::try_from(step["count"].as_u64().unwrap()).unwrap();
                if count == 0 {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                until(&at, || log.lock().unwrap().len() - seen_handled >= count).await;
                let all = log.lock().unwrap().clone();
                assert_eq!(
                    all.len(),
                    seen_handled + count,
                    "{at}: more handler calls: {all:?}"
                );
                let taken = all[seen_handled..].to_vec();
                seen_handled += count;
                Some(Value::Array(taken))
            }
            (_, "awaitSocket") => {
                let mut next = signal.peer().await;
                let mut hello = next.frame().await;
                if hello.get("token").is_some_and(Value::is_string) {
                    hello["token"] = json!("<ticket>");
                }
                peer = Some(next);
                Some(json!({ "hello": serde_json::to_string(&hello).unwrap() }))
            }
            (_, "send") => {
                peer.as_mut()
                    .expect("a socket")
                    .send(step["frame"].clone())
                    .await;
                None
            }
            (_, "awaitFrame") => Some(peer.as_mut().expect("a socket").frame().await),
            (_, "awaitFrames") => {
                let count = step["count"].as_u64().unwrap();
                let mut frames = Vec::new();
                for _ in 0..count {
                    frames.push(peer.as_mut().expect("a socket").frame().await);
                }
                frames.sort_by_key(|frame| {
                    frame["requestId"].as_str().unwrap_or_default().to_string()
                });
                Some(Value::Array(frames))
            }
            (_, "awaitEnd") => Some(end(peer.as_mut().expect("a socket")).await),
            (_, "close") => {
                let code = u16::try_from(step["code"].as_u64().unwrap()).unwrap();
                peer.as_mut().expect("a socket").close(code).await;
                None
            }
            (_, "quiet") => {
                let wait = Duration::from_millis(step["ms"].as_u64().unwrap());
                Some(json!({ "quiet": signal.quiet(wait).await }))
            }
            (_, "silent") => {
                let wait = Duration::from_millis(step["ms"].as_u64().unwrap());
                Some(json!({ "silent": peer.as_mut().expect("a socket").silent(wait).await }))
            }
            _ => panic!("{at}: unknown step"),
        };
        let recorded = entry.get("seen");
        assert_eq!(
            seen.as_ref()
                .map(|value| serde_json::to_string(value).unwrap()),
            recorded.map(|value| serde_json::to_string(value).unwrap()),
            "{at}"
        );
    }
    ingress.dispose();
}

fn fixture() -> Value {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/relay-routes.json"
    ))
    .expect("the fixture (tools/record-relay-routes.ts)");
    serde_json::from_str(&text).unwrap()
}

#[tokio::test]
async fn the_recorded_scenarios_cover_webhooks_and_github() {
    let fixture = fixture();
    let names: Vec<&str> = fixture["scenarios"]
        .as_array()
        .unwrap()
        .iter()
        .map(|scenario| scenario["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 9, "{names:?}");
}

macro_rules! scenario {
    ($test:ident, $index:expr) => {
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn $test() {
            let fixture = fixture();
            replay(&fixture["scenarios"][$index]).await;
        }
    };
}

scenario!(
    webhook_deliveries_reach_the_handler_and_its_status_goes_back,
    0
);
scenario!(github_deliveries_and_the_time_without_them, 1);
scenario!(each_new_route_opens_the_one_socket_again_with_its_ticket, 2);
scenario!(a_missing_ticket_leaves_its_route_out_and_is_asked_again, 3);
scenario!(a_missing_ticket_of_the_only_route_is_a_failed_open, 4);
scenario!(deliveries_reach_the_handlers_in_order_and_wait_apart, 5);
scenario!(a_broken_webhook_or_github_frame_closes_the_socket, 6);
scenario!(letting_go_of_github_forgets_the_time_it_was_down, 7);
scenario!(a_reconnect_takes_the_readiness_away_at_once, 8);
