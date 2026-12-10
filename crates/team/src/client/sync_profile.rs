//! `sync-profile.ts`: a developer profile of remote requests (route template, transport, times, sizes, outcome),
//! pushed to a sink that the app installs only in development (`remote-sync-profile-file.ts` writes them as NDJSON).

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, LazyLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde::Serialize;

/// `WORD`: a path segment that stays (no `u` flag: `\d` is ASCII).
static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:[a-z][a-z-]*|v[0-9]+)$").expect("word pattern"));
/// `QUERY_KEY`.
static QUERY_KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z]+$").expect("query key pattern"));

/// `RemoteRequestRecord["transport"]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    Webrtc,
    Http,
}

/// `RemoteRequestRecord["outcome"]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Ok,
    Error,
    Aborted,
}

/// `RemoteRequestRecord`. Times are milliseconds since the Unix epoch (`performance.timeOrigin + performance.now()`).
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRequestRecord {
    pub route: String,
    pub method: String,
    pub transport: Transport,
    pub started_at: f64,
    pub responded_at: Option<f64>,
    pub ended_at: f64,
    pub request_bytes: usize,
    pub response_bytes: usize,
    pub in_flight: i64,
    pub outcome: Outcome,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub failure: Option<String>,
}

/// `RemoteSyncProfileSink`.
pub trait RemoteSyncProfileSink: Send + Sync {
    fn started(&self) {}
    fn push(&self, record: RemoteRequestRecord);
}

/// How a request ended (`Exit`): a success, an interruption only, or a failure with its `errorReference`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestEnd {
    Success,
    Interrupted,
    /// `errorReference(Cause.squash(cause))`; `None` is recorded as `error/unknown`.
    Failure(Option<String>),
}

/// `routeTemplate(path)`: segments that are not words or versions become `:id`; the query keeps only its letter keys.
pub fn route_template(path: &str) -> String {
    let (pathname, query) = match path.find('?') {
        Some(at) => (&path[..at], Some(&path[at + 1..])),
        None => (path, None),
    };
    let segments = pathname
        .split('/')
        .map(|segment| if segment.is_empty() || WORD.is_match(segment) { segment } else { ":id" })
        .collect::<Vec<_>>()
        .join("/");
    let Some(query) = query else { return segments };
    let keys = query
        .split('&')
        .map(|pair| pair.split('=').next().unwrap_or(""))
        .filter(|key| QUERY_KEY.is_match(key))
        .collect::<Vec<_>>();
    if keys.is_empty() { segments } else { format!("{segments}?{}", keys.join("&")) }
}

/// A sink with its clock and its count of requests in flight (module state in TypeScript).
pub struct SyncProfiler {
    sink: Arc<dyn RemoteSyncProfileSink>,
    in_flight: Arc<AtomicI64>,
    clock: Arc<dyn Fn() -> f64 + Send + Sync>,
}

fn system_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |elapsed| elapsed.as_secs_f64() * 1000.0)
}

impl SyncProfiler {
    pub fn new(sink: Arc<dyn RemoteSyncProfileSink>) -> Self {
        Self::with_clock(sink, Arc::new(system_now))
    }

    /// For tests: a profiler with its own clock (milliseconds).
    pub fn with_clock(sink: Arc<dyn RemoteSyncProfileSink>, clock: Arc<dyn Fn() -> f64 + Send + Sync>) -> Self {
        Self { sink, in_flight: Arc::new(AtomicI64::new(0)), clock }
    }

    /// `startRemoteRequest(method, path, frame, transport)` with this sink. `frame_bytes` is the UTF-8 size of the
    /// request frame.
    pub fn start(&self, method: &str, path: &str, frame_bytes: usize, transport: Transport) -> RemoteRequestProfile {
        self.sink.started();
        let start_in_flight = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        RemoteRequestProfile {
            sink: self.sink.clone(),
            in_flight: self.in_flight.clone(),
            clock: self.clock.clone(),
            route: route_template(path),
            method: method.to_string(),
            transport,
            started_at: (self.clock)(),
            responded_at: None,
            request_bytes: frame_bytes,
            response_bytes: 0,
            start_in_flight,
            ended: false,
        }
    }
}

/// `RemoteRequestProfile`.
pub struct RemoteRequestProfile {
    sink: Arc<dyn RemoteSyncProfileSink>,
    in_flight: Arc<AtomicI64>,
    clock: Arc<dyn Fn() -> f64 + Send + Sync>,
    route: String,
    method: String,
    transport: Transport,
    started_at: f64,
    responded_at: Option<f64>,
    request_bytes: usize,
    response_bytes: usize,
    start_in_flight: i64,
    ended: bool,
}

impl RemoteRequestProfile {
    /// `responded(response)`: `response_bytes` is the UTF-8 size of the answer frame, or the byte count given.
    pub fn responded(&mut self, response_bytes: usize) {
        self.responded_at = Some((self.clock)());
        self.response_bytes = response_bytes;
    }

    /// `end(exit)`: pushes the record once; later calls do nothing.
    pub fn end(&mut self, end: RequestEnd) {
        if self.ended {
            return;
        }
        self.ended = true;
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        let (outcome, failure) = match end {
            RequestEnd::Success => (Outcome::Ok, None),
            RequestEnd::Interrupted => (Outcome::Aborted, None),
            RequestEnd::Failure(reference) => {
                (Outcome::Error, Some(reference.unwrap_or_else(|| "error/unknown".to_string())))
            }
        };
        self.sink.push(RemoteRequestRecord {
            route: self.route.clone(),
            method: self.method.clone(),
            transport: self.transport,
            started_at: self.started_at,
            responded_at: self.responded_at,
            ended_at: (self.clock)(),
            request_bytes: self.request_bytes,
            response_bytes: self.response_bytes,
            in_flight: self.start_in_flight,
            outcome,
            failure,
        });
    }
}

static INSTALLED: RwLock<Option<Arc<SyncProfiler>>> = RwLock::new(None);

/// `installRemoteSyncProfileSink(sink)`; `None` removes it. The count of requests in flight starts again with a new
/// sink (TypeScript keeps one module count; it only matters while two sinks overlap).
pub fn install_remote_sync_profile_sink(sink: Option<Arc<dyn RemoteSyncProfileSink>>) {
    let profiler = sink.map(|sink| Arc::new(SyncProfiler::new(sink)));
    *INSTALLED.write().unwrap_or_else(std::sync::PoisonError::into_inner) = profiler;
}

/// `startRemoteRequest(method, path, frame, transport)`: `None` when no sink is installed.
pub fn start_remote_request(
    method: &str,
    path: &str,
    frame_bytes: usize,
    transport: Transport,
) -> Option<RemoteRequestProfile> {
    let profiler = INSTALLED.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()?;
    Some(profiler.start(method, path, frame_bytes, transport))
}
