//! Browser process, tab lifecycle, navigation waits, dialogs, downloads and the tab operations.
//!
//! One `Browser` owns: the child process, one CDP connection, one event pump task (all tab, dialog
//! and download bookkeeping) and a cancellation token. `close()` stops them in that order and kills
//! the process tree. `Tab` is a cheap handle over one attached target session.
use crate::{
    Res, actions,
    cdp::{Cdp, Event},
    err,
    input::{self, Button, Jitter, Point, Sess},
    launch::{self, LaunchOpts, Launched},
    settle,
    snapshot::{self, Capture, Snapshot, TargetRecord},
};
use base64::Engine;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::{broadcast, watch},
    task::{JoinHandle, JoinSet},
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DialogPolicy {
    /// Keep the dialog open until `handle_dialog` is called.
    #[default]
    Manual,
    Accept,
    Dismiss,
}

pub struct BrowserOpts {
    pub exe: PathBuf,
    pub profile: PathBuf,
    pub launch: LaunchOpts,
    /// Where downloads are saved; None leaves Chrome's default (downloads denied in headless profiles).
    pub download_dir: Option<PathBuf>,
    pub dialog_policy: DialogPolicy,
    /// Answer the proxy's sign-in (`Fetch.authRequired`, source Proxy) with this user and password.
    pub proxy_sign_in: Option<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TabInfo {
    pub target_id: String,
    pub url: String,
    pub title: String,
    pub opener_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DialogInfo {
    pub kind: String,
    pub message: String,
    pub default_prompt: String,
    pub url: String,
    pub has_browser_handler: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Download {
    pub guid: String,
    pub url: String,
    pub suggested_filename: String,
    pub state: String,
    pub received: f64,
    pub total: f64,
    pub path: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub enum BrowserEvent {
    TabCreated(TabInfo),
    TabUpdated(TabInfo),
    TabClosed {
        target_id: String,
    },
    TabCrashed {
        target_id: String,
    },
    DialogOpened {
        target_id: String,
        dialog: DialogInfo,
    },
    DialogClosed {
        target_id: String,
        accepted: bool,
    },
    Download(Download),
    Exited,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitUntil {
    Commit,
    DomContentLoaded,
    Load,
    NetworkIdle,
}

impl WaitUntil {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "commit" => Self::Commit,
            "domcontentloaded" => Self::DomContentLoaded,
            "load" => Self::Load,
            "networkidle" => Self::NetworkIdle,
            _ => return None,
        })
    }
}

/// An out-of-process iframe target attached through `Target.setAutoAttach`.
#[derive(Clone, Debug)]
pub(crate) struct Child {
    pub target_id: String,
    pub session: String,
    pub url: String,
}

pub(crate) struct TabState {
    target_id: String,
    session: String,
    alive: std::sync::atomic::AtomicBool,
    dialog: watch::Sender<Option<DialogInfo>>,
    token: CancellationToken,
    targets: Mutex<HashMap<String, TargetRecord>>,
    revision: AtomicU64,
    /// Last pointer position and the session it was sent to (`None` = the page itself).
    pointer: Mutex<Option<(Point, Option<String>)>>,
    /// Frames in other processes attached to this tab (TS `#targetSessions`), in attach order.
    children: Mutex<Vec<Child>>,
    scrub: Mutex<crate::scrub::CardValueScrub>,
    /// Pointer button held by the pane (user view).
    view_button: Mutex<Option<Button>>,
    /// `performance.timeOrigin` of documents that already had their empty-page wait / busy timeout.
    empty_waited: Mutex<Option<f64>>,
    settle_timed_out: Mutex<Option<f64>>,
}

struct Inner {
    cdp: Cdp,
    child: tokio::sync::Mutex<Option<Launched>>,
    token: CancellationToken,
    pump: Mutex<Option<JoinHandle<()>>>,
    tabs: Mutex<HashMap<String, TabInfo>>,
    by_session: Mutex<HashMap<String, Arc<TabState>>>,
    downloads: Mutex<HashMap<String, Download>>,
    events: broadcast::Sender<BrowserEvent>,
    revision: AtomicU64,
    policy: DialogPolicy,
    download_dir: Option<PathBuf>,
    ws_url: String,
    proxy_sign_in: Option<(String, String)>,
    /// Sign-in answers per request id (a proxy that keeps refusing gets `PROXY_SIGN_IN_ANSWERS` tries).
    auth_answers: Mutex<HashMap<String, u32>>,
    /// Commands sent to every tab right after it is attached (user agent override, location shim): `(method, params)`.
    attach_commands: Mutex<Vec<(String, Value)>>,
}

/// Most documents (page + frame processes) one snapshot reads, like TS `MAX_SNAPSHOT_FRAMES`.
const MAX_SNAPSHOT_FRAMES: usize = 12;

/// URL fragment that marks a tab as internal (see `open_hidden_tab`).
pub const HIDDEN_TAB_MARK: &str = "#codebot-internal";

/// Same cap as `PROXY_SIGN_IN_ANSWERS` in browser-host.ts.
const PROXY_SIGN_IN_ANSWERS: u32 = 8;

impl Drop for Inner {
    fn drop(&mut self) {
        self.token.cancel();
        if let Some(h) = self.pump.lock().unwrap().take() {
            h.abort();
        }
    }
}

#[derive(Clone)]
pub struct Browser {
    inner: Arc<Inner>,
}

fn tab_info(v: &Value) -> TabInfo {
    TabInfo {
        target_id: v["targetId"].as_str().unwrap_or("").into(),
        url: v["url"].as_str().unwrap_or("").into(),
        title: v["title"].as_str().unwrap_or("").into(),
        opener_id: v["openerId"]
            .as_str()
            .filter(|x| !x.is_empty())
            .map(Into::into),
    }
}

impl Browser {
    pub async fn launch(o: BrowserOpts) -> Res<Browser> {
        let l = launch::launch(&o.exe, &o.profile, &o.launch).await?;
        let cdp = match Cdp::connect(&l.ws_url).await {
            Ok(c) => c,
            Err(e) => {
                let mut l = l;
                launch::kill_tree(&mut l.child).await;
                return Err(e);
            }
        };
        let ws_url = l.ws_url.clone();
        let (events, _) = broadcast::channel(1024);
        let inner = Arc::new(Inner {
            cdp: cdp.clone(),
            child: tokio::sync::Mutex::new(Some(l)),
            token: CancellationToken::new(),
            pump: Mutex::new(None),
            tabs: Mutex::default(),
            by_session: Mutex::default(),
            downloads: Mutex::default(),
            events,
            revision: AtomicU64::new(0),
            policy: o.dialog_policy,
            download_dir: o.download_dir.clone(),
            ws_url: ws_url.clone(),
            proxy_sign_in: o.proxy_sign_in.clone(),
            auth_answers: Mutex::default(),
            attach_commands: Mutex::default(),
        });
        let rx = cdp.subscribe();
        let b = Browser { inner };
        let pump = tokio::spawn(pump(Arc::downgrade(&b.inner), rx, b.inner.token.clone()));
        *b.inner.pump.lock().unwrap() = Some(pump);
        cdp.send("Target.setDiscoverTargets", json!({"discover": true}), None)
            .await?;
        if let Some(dir) = &o.download_dir {
            std::fs::create_dir_all(dir)?;
            cdp.send(
                "Browser.setDownloadBehavior",
                json!({"behavior": "allow", "downloadPath": dir, "eventsEnabled": true}),
                None,
            )
            .await?;
        }
        Ok(b)
    }

    /// Run `method(params)` on every tab attached from now on (and `attach` waits for it). Failures are ignored: a page
    /// type that refuses a command must still be usable.
    pub fn add_attach_command(&self, method: &str, params: Value) {
        self.inner.attach_commands.lock().unwrap().push((method.to_string(), params));
    }

    /// The target id of an attached tab session.
    pub fn target_of_session(&self, session: &str) -> Option<String> {
        self.inner.by_session.lock().unwrap().get(session).map(|s| s.target_id.clone())
    }

    /// Browser-level DevTools WebSocket URL (a second client, e.g. the TS reference tool, may connect to it).
    pub fn cdp_ws_url(&self) -> String {
        self.inner.ws_url.clone()
    }

    pub fn events(&self) -> broadcast::Receiver<BrowserEvent> {
        self.inner.events.subscribe()
    }

    pub fn cdp(&self) -> &Cdp {
        &self.inner.cdp
    }

    pub async fn version(&self) -> Res<Value> {
        self.inner
            .cdp
            .send("Browser.getVersion", json!({}), None)
            .await
    }

    /// Page targets the browser knows about (including popups and tabs not attached yet).
    pub fn tabs(&self) -> Vec<TabInfo> {
        let mut v: Vec<_> = self.inner.tabs.lock().unwrap().values().cloned().collect();
        v.sort_by(|a, b| a.target_id.cmp(&b.target_id));
        v
    }

    pub fn downloads(&self) -> Vec<Download> {
        self.inner
            .downloads
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect()
    }

    pub async fn wait_download(&self, timeout: Duration) -> Res<Download> {
        let mut rx = self.events();
        if let Some(d) = self
            .downloads()
            .into_iter()
            .find(|d| d.state == "completed")
        {
            return Ok(d);
        }
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Ok(BrowserEvent::Download(d)))
                    if d.state == "completed" || d.state == "canceled" =>
                {
                    return Ok(d);
                }
                Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => {}
                Ok(Err(_)) => return err("browser closed"),
                Err(_) => return err("download timeout"),
            }
        }
    }

    /// A tab for the app's own use (the recorder's encoder page): not listed, no tab events.
    pub async fn open_hidden_tab(&self) -> Res<Tab> {
        let t = self
            .inner
            .cdp
            .send(
                "Target.createTarget",
                json!({"url": format!("about:blank{HIDDEN_TAB_MARK}"), "newWindow": true, "background": true}),
                None,
            )
            .await?;
        self.attach(t["targetId"].as_str().unwrap_or("")).await
    }

    /// Open a new tab and wait for the page to load (about:blank returns at once).
    pub async fn open_tab(&self, url: &str) -> Res<Tab> {
        let t = self
            .inner
            .cdp
            .send(
                "Target.createTarget",
                json!({"url": "about:blank", "newWindow": true}),
                None,
            )
            .await?;
        let id = t["targetId"].as_str().unwrap_or("").to_string();
        let tab = self.attach(&id).await?;
        if url != "about:blank" && !url.is_empty() {
            tab.navigate(url, WaitUntil::Load, Duration::from_secs(30))
                .await?;
        }
        Ok(tab)
    }

    /// Attach to an existing page target (for tabs opened by the page, or after a restart).
    pub async fn attach(&self, target_id: &str) -> Res<Tab> {
        if let Some(st) = self
            .inner
            .by_session
            .lock()
            .unwrap()
            .values()
            .find(|s| s.target_id == target_id)
            .cloned()
        {
            return Ok(Tab {
                b: self.clone(),
                st,
            });
        }
        let a = self
            .inner
            .cdp
            .send(
                "Target.attachToTarget",
                json!({"targetId": target_id, "flatten": true}),
                None,
            )
            .await?;
        let session = a["sessionId"].as_str().unwrap_or("").to_string();
        let (dialog, _) = watch::channel(None);
        let st = Arc::new(TabState {
            target_id: target_id.into(),
            session: session.clone(),
            alive: true.into(),
            dialog,
            token: self.inner.token.child_token(),
            targets: Mutex::default(),
            revision: AtomicU64::new(0),
            pointer: Mutex::new(None),
            children: Mutex::default(),
            scrub: Mutex::default(),
            view_button: Mutex::new(None),
            empty_waited: Mutex::new(None),
            settle_timed_out: Mutex::new(None),
        });
        self.inner
            .by_session
            .lock()
            .unwrap()
            .insert(session.clone(), st.clone());
        let c = &self.inner.cdp;
        let s = Some(session.as_str());
        c.send("Page.enable", json!({}), s).await?;
        c.send("Runtime.enable", json!({}), s).await?;
        c.send(
            "Page.setLifecycleEventsEnabled",
            json!({"enabled": true}),
            s,
        )
        .await?;
        // Frames in other processes (cross-origin iframes) attach as flattened child sessions.
        if let Err(e) = c
            .send(
                "Target.setAutoAttach",
                json!({"autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true,
                       "filter": [{"type": "iframe", "exclude": false}]}),
                s,
            )
            .await
        {
            eprintln!("browser: frames in other processes are not available: {e}");
        }
        let extra = self.inner.attach_commands.lock().unwrap().clone();
        for (method, params) in extra {
            if let Err(e) = c.send(&method, params, s).await {
                eprintln!("browser: {method} failed on a new tab: {e}");
            }
        }
        if self.inner.proxy_sign_in.is_some() {
            c.send(
                "Fetch.enable",
                json!({"handleAuthRequests": true, "patterns": [{"urlPattern": "*"}]}),
                s,
            )
            .await?;
        }
        Ok(Tab {
            b: self.clone(),
            st,
        })
    }

    /// Stop everything in order: pump, browser (polite), process tree.
    pub async fn close(&self) {
        let i = &self.inner;
        i.token.cancel();
        let h = i.pump.lock().unwrap().take();
        if let Some(h) = h {
            h.abort();
        }
        let _ = i
            .cdp
            .send_timeout("Browser.close", json!({}), None, Duration::from_secs(3))
            .await;
        let mut guard = i.child.lock().await;
        if let Some(mut l) = guard.take() {
            if tokio::time::timeout(Duration::from_secs(5), l.child.wait())
                .await
                .is_err()
            {
                launch::kill_tree(&mut l.child).await;
            } else {
                // children of an exited parent: make sure none stay behind
                launch::kill_tree(&mut l.child).await;
            }
        }
        i.cdp.close();
        let _ = i.events.send(BrowserEvent::Exited);
    }
}

async fn pump(
    inner: std::sync::Weak<Inner>,
    mut rx: broadcast::Receiver<Event>,
    token: CancellationToken,
) {
    let mut jobs: JoinSet<()> = JoinSet::new();
    loop {
        let ev = tokio::select! {
            _ = token.cancelled() => break,
            e = rx.recv() => match e {
                Ok(e) => e,
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            },
        };
        while jobs.try_join_next().is_some() {}
        let Some(inner) = inner.upgrade() else { break };
        let p = &ev.params;
        match ev.method.as_str() {
            "Target.targetCreated" | "Target.targetInfoChanged"
                if p["targetInfo"]["type"] == "page"
                    && !p["targetInfo"]["url"]
                        .as_str()
                        .unwrap_or("")
                        .contains(HIDDEN_TAB_MARK) =>
            {
                let info = tab_info(&p["targetInfo"]);
                let created = inner
                    .tabs
                    .lock()
                    .unwrap()
                    .insert(info.target_id.clone(), info.clone())
                    .is_none();
                let _ = inner.events.send(if created {
                    BrowserEvent::TabCreated(info)
                } else {
                    BrowserEvent::TabUpdated(info)
                });
            }
            "Target.targetDestroyed" => {
                let id = p["targetId"].as_str().unwrap_or("").to_string();
                if inner.tabs.lock().unwrap().remove(&id).is_some() {
                    let sts: Vec<_> = inner
                        .by_session
                        .lock()
                        .unwrap()
                        .values()
                        .filter(|s| s.target_id == id)
                        .cloned()
                        .collect();
                    for st in sts {
                        st.alive.store(false, Ordering::Relaxed);
                        st.token.cancel();
                        inner.by_session.lock().unwrap().remove(&st.session);
                    }
                    let _ = inner.events.send(BrowserEvent::TabClosed { target_id: id });
                }
            }
            "Target.targetInfoChanged" if p["targetInfo"]["type"] == "iframe" => {
                // The frame's address is only known after its first navigation (it attaches with an empty one).
                let id = p["targetInfo"]["targetId"].as_str().unwrap_or("");
                let url = p["targetInfo"]["url"].as_str().unwrap_or("");
                for t in inner.by_session.lock().unwrap().values() {
                    for c in t.children.lock().unwrap().iter_mut().filter(|c| c.target_id == id) {
                        c.url = url.into();
                    }
                }
            }
            "Target.attachedToTarget" if p["targetInfo"]["type"] == "iframe" => {
                let session = p["sessionId"].as_str().unwrap_or("");
                let target_id = p["targetInfo"]["targetId"].as_str().unwrap_or("");
                if let (Some(parent), false, false) =
                    (ev.session_id.as_deref(), session.is_empty(), target_id.is_empty())
                {
                    let tabs: Vec<_> = inner.by_session.lock().unwrap().values().cloned().collect();
                    let owner = tabs.into_iter().find(|t| {
                        t.session == parent || t.children.lock().unwrap().iter().any(|c| c.session == parent)
                    });
                    if let Some(t) = owner {
                        let mut ch = t.children.lock().unwrap();
                        ch.retain(|c| c.target_id != target_id);
                        ch.push(Child {
                            target_id: target_id.into(),
                            session: session.into(),
                            url: p["targetInfo"]["url"].as_str().unwrap_or("").into(),
                        });
                    }
                }
            }
            "Target.detachedFromTarget" => {
                let sid = p["sessionId"].as_str().unwrap_or("");
                for t in inner.by_session.lock().unwrap().values() {
                    t.children.lock().unwrap().retain(|c| c.session != sid);
                }
                if let Some(st) = inner.by_session.lock().unwrap().remove(sid) {
                    st.alive.store(false, Ordering::Relaxed);
                    st.token.cancel();
                }
            }
            "Inspector.targetCrashed" => {
                if let Some(st) = ev
                    .session_id
                    .as_deref()
                    .and_then(|s| inner.by_session.lock().unwrap().get(s).cloned())
                {
                    st.alive.store(false, Ordering::Relaxed);
                    let _ = inner.events.send(BrowserEvent::TabCrashed {
                        target_id: st.target_id.clone(),
                    });
                }
            }
            "Page.javascriptDialogOpening" => {
                if let Some(st) = ev
                    .session_id
                    .as_deref()
                    .and_then(|s| inner.by_session.lock().unwrap().get(s).cloned())
                {
                    let d = DialogInfo {
                        kind: p["type"].as_str().unwrap_or("alert").into(),
                        message: p["message"].as_str().unwrap_or("").into(),
                        default_prompt: p["defaultPrompt"].as_str().unwrap_or("").into(),
                        url: p["url"].as_str().unwrap_or("").into(),
                        has_browser_handler: p["hasBrowserHandler"] == json!(true),
                    };
                    st.dialog.send_replace(Some(d.clone()));
                    let _ = inner.events.send(BrowserEvent::DialogOpened {
                        target_id: st.target_id.clone(),
                        dialog: d,
                    });
                    if inner.policy != DialogPolicy::Manual {
                        let (cdp, accept, sess) = (
                            inner.cdp.clone(),
                            inner.policy == DialogPolicy::Accept,
                            st.session.clone(),
                        );
                        jobs.spawn(async move {
                            let _ = cdp
                                .send(
                                    "Page.handleJavaScriptDialog",
                                    json!({"accept": accept}),
                                    Some(&sess),
                                )
                                .await;
                        });
                    }
                }
            }
            "Page.javascriptDialogClosed" => {
                if let Some(st) = ev
                    .session_id
                    .as_deref()
                    .and_then(|s| inner.by_session.lock().unwrap().get(s).cloned())
                {
                    st.dialog.send_replace(None);
                    let _ = inner.events.send(BrowserEvent::DialogClosed {
                        target_id: st.target_id.clone(),
                        accepted: p["result"] == json!(true),
                    });
                }
            }
            "Fetch.requestPaused" => {
                if let Some(sess) = ev.session_id.clone() {
                    let (cdp, id) = (
                        inner.cdp.clone(),
                        p["requestId"].as_str().unwrap_or("").to_string(),
                    );
                    jobs.spawn(async move {
                        let _ = cdp
                            .send(
                                "Fetch.continueRequest",
                                json!({"requestId": id}),
                                Some(&sess),
                            )
                            .await;
                    });
                }
            }
            "Fetch.authRequired" => {
                if let (Some(sess), Some((user, pass))) =
                    (ev.session_id.clone(), inner.proxy_sign_in.clone())
                {
                    let id = p["requestId"].as_str().unwrap_or("").to_string();
                    let from_proxy = p["authChallenge"]["source"] == json!("Proxy");
                    let answers = {
                        let mut m = inner.auth_answers.lock().unwrap();
                        if m.len() > 1000 {
                            m.clear();
                        }
                        let n = m.entry(id.clone()).or_insert(0);
                        *n += 1;
                        *n
                    };
                    let response = if from_proxy && answers <= PROXY_SIGN_IN_ANSWERS {
                        json!({"response": "ProvideCredentials", "username": user, "password": pass})
                    } else if from_proxy {
                        json!({"response": "CancelAuth"})
                    } else {
                        json!({"response": "Default"})
                    };
                    let cdp = inner.cdp.clone();
                    jobs.spawn(async move {
                        let _ = cdp
                            .send(
                                "Fetch.continueWithAuth",
                                json!({"requestId": id, "authChallengeResponse": response}),
                                Some(&sess),
                            )
                            .await;
                    });
                }
            }
            "Browser.downloadWillBegin" => {
                let guid = p["guid"].as_str().unwrap_or("").to_string();
                let d = Download {
                    guid: guid.clone(),
                    url: p["url"].as_str().unwrap_or("").into(),
                    suggested_filename: p["suggestedFilename"].as_str().unwrap_or("").into(),
                    state: "inProgress".into(),
                    received: 0.0,
                    total: 0.0,
                    path: None,
                };
                inner.downloads.lock().unwrap().insert(guid, d.clone());
                let _ = inner.events.send(BrowserEvent::Download(d));
            }
            "Browser.downloadProgress" => {
                let guid = p["guid"].as_str().unwrap_or("").to_string();
                let upd = {
                    let mut map = inner.downloads.lock().unwrap();
                    map.get_mut(&guid).map(|d| {
                        d.state = p["state"].as_str().unwrap_or("inProgress").into();
                        d.received = p["receivedBytes"].as_f64().unwrap_or(0.0);
                        d.total = p["totalBytes"].as_f64().unwrap_or(0.0);
                        if d.state == "completed" {
                            d.path = inner
                                .download_dir
                                .as_ref()
                                .map(|dir| dir.join(&d.suggested_filename));
                        }
                        d.clone()
                    })
                };
                if let Some(d) = upd {
                    let _ = inner.events.send(BrowserEvent::Download(d));
                }
            }
            _ => {}
        }
    }
    while jobs.join_next().await.is_some() {}
}

#[derive(Clone, Debug, PartialEq)]
pub struct NavigateResult {
    pub url: String,
    pub same_document: bool,
    /// The navigation turned into a download (net::ERR_ABORTED), not a page.
    pub aborted: bool,
    pub elapsed_ms: u128,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ActionOutcome {
    Done,
    /// A JavaScript dialog opened while the action ran; the action finishes after `handle_dialog`.
    DialogOpened(DialogInfo),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ImageFormat {
    Png,
    Jpeg(u8),
}

#[derive(Clone)]
pub struct Tab {
    b: Browser,
    st: Arc<TabState>,
}

impl Tab {
    pub fn target_id(&self) -> &str {
        &self.st.target_id
    }
    pub fn session(&self) -> &str {
        &self.st.session
    }
    pub fn is_alive(&self) -> bool {
        self.st.alive.load(Ordering::Relaxed)
    }
    pub fn cdp(&self) -> &Cdp {
        &self.b.inner.cdp
    }
    pub fn sess(&self) -> Sess {
        Sess {
            cdp: self.b.inner.cdp.clone(),
            session: Some(self.st.session.clone()),
        }
    }
    pub fn info(&self) -> Option<TabInfo> {
        self.b
            .inner
            .tabs
            .lock()
            .unwrap()
            .get(&self.st.target_id)
            .cloned()
    }
    pub fn pending_dialog(&self) -> Option<DialogInfo> {
        self.st.dialog.borrow().clone()
    }

    fn live(&self) -> Res<()> {
        if self.is_alive() {
            Ok(())
        } else {
            err("The tab is closed or crashed.")
        }
    }

    async fn call(&self, m: &str, p: Value) -> Res<Value> {
        self.live()?;
        self.b.inner.cdp.send(m, p, Some(&self.st.session)).await
    }

    pub async fn eval(&self, expression: &str) -> Res<Value> {
        let r = self
            .call(
                "Runtime.evaluate",
                json!({"expression": expression, "returnByValue": true, "awaitPromise": true}),
            )
            .await?;
        if let Some(e) = r.get("exceptionDetails") {
            return err(format!(
                "eval: {}",
                e["exception"]["description"]
                    .as_str()
                    .or(e["text"].as_str())
                    .unwrap_or("error")
            ));
        }
        Ok(r["result"]["value"].clone())
    }

    pub async fn url(&self) -> Res<String> {
        let h = self.call("Page.getNavigationHistory", json!({})).await?;
        let i = h["currentIndex"].as_u64().unwrap_or(0) as usize;
        Ok(h["entries"][i]["url"].as_str().unwrap_or("").to_string())
    }

    pub async fn title(&self) -> Res<String> {
        Ok(self
            .eval("document.title")
            .await?
            .as_str()
            .unwrap_or("")
            .to_string())
    }

    /// Navigate and wait. Same-document navigations (fragment, pushState) return at once.
    pub async fn navigate(
        &self,
        url: &str,
        wait: WaitUntil,
        timeout: Duration,
    ) -> Res<NavigateResult> {
        self.live()?;
        let rx = self.b.inner.cdp.subscribe();
        let t0 = Instant::now();
        let r = self.call("Page.navigate", json!({"url": url})).await?;
        if let Some(e) = r["errorText"].as_str() {
            if e == "net::ERR_ABORTED" {
                return Ok(NavigateResult {
                    url: url.into(),
                    same_document: false,
                    aborted: true,
                    elapsed_ms: t0.elapsed().as_millis(),
                });
            }
            return err(format!("Navigation failed: {e}"));
        }
        let Some(loader) = r["loaderId"].as_str().map(str::to_string) else {
            return Ok(NavigateResult {
                url: url.into(),
                same_document: true,
                aborted: false,
                elapsed_ms: t0.elapsed().as_millis(),
            });
        };
        self.wait_lifecycle(rx, Some(loader), wait, timeout).await?;
        Ok(NavigateResult {
            url: url.into(),
            same_document: false,
            aborted: false,
            elapsed_ms: t0.elapsed().as_millis(),
        })
    }

    async fn wait_lifecycle(
        &self,
        rx: broadcast::Receiver<Event>,
        loader: Option<String>,
        wait: WaitUntil,
        timeout: Duration,
    ) -> Res<()> {
        let want = match wait {
            WaitUntil::Commit => return Ok(()),
            WaitUntil::DomContentLoaded => "DOMContentLoaded",
            WaitUntil::Load => "load",
            WaitUntil::NetworkIdle => "networkIdle",
        };
        let mut seen_load = false;
        Cdp::wait_event(rx, Some(&self.st.session), timeout, |e| {
            if e.method == "Page.lifecycleEvent"
                && loader.as_deref().is_none_or(|l| e.params["loaderId"] == l)
            {
                let name = e.params["name"].as_str().unwrap_or("");
                if name == "load" {
                    seen_load = true;
                }
                return name == want || (want == "DOMContentLoaded" && seen_load);
            }
            false
        })
        .await
        .map(|_| ())
        .map_err(|e| {
            if e.to_string() == "wait timeout" {
                "Navigation timed out waiting for the page to load.".into()
            } else {
                e
            }
        })
    }

    /// For reload and history moves: wait for the navigation to commit (a restored page from the
    /// back/forward cache sends no lifecycle events), then poll `document.readyState`.
    async fn wait_ready(
        &self,
        rx: broadcast::Receiver<Event>,
        wait: WaitUntil,
        timeout: Duration,
    ) -> Res<()> {
        let deadline = tokio::time::Instant::now() + timeout;
        Cdp::wait_event(rx, Some(&self.st.session), timeout, |e| {
            matches!(
                e.method.as_str(),
                "Page.frameNavigated" | "Page.navigatedWithinDocument"
            ) && e.params["frame"]["parentId"].is_null()
        })
        .await
        .map_err(|_| "Navigation timed out waiting for the page to commit.")?;
        let want = if wait == WaitUntil::DomContentLoaded {
            ["interactive", "complete"]
        } else {
            ["complete", "complete"]
        };
        if wait == WaitUntil::Commit {
            return Ok(());
        }
        loop {
            if let Ok(v) = self.eval("document.readyState").await
                && want.contains(&v.as_str().unwrap_or(""))
            {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return err("Navigation timed out waiting for the page to load.");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub async fn reload(&self, wait: WaitUntil, timeout: Duration) -> Res<()> {
        let rx = self.b.inner.cdp.subscribe();
        self.call("Page.reload", json!({})).await?;
        self.wait_ready(rx, wait, timeout).await
    }

    /// Go back (-1) or forward (+1) in history. Returns false when there is no such entry.
    pub async fn go_history(&self, delta: i32, wait: WaitUntil, timeout: Duration) -> Res<bool> {
        let h = self.call("Page.getNavigationHistory", json!({})).await?;
        let idx = h["currentIndex"].as_i64().unwrap_or(0) + delta as i64;
        let Some(entry) = h["entries"]
            .as_array()
            .and_then(|a| usize::try_from(idx).ok().and_then(|i| a.get(i)))
        else {
            return Ok(false);
        };
        let rx = self.b.inner.cdp.subscribe();
        self.call(
            "Page.navigateToHistoryEntry",
            json!({"entryId": entry["id"]}),
        )
        .await?;
        self.wait_ready(rx, wait, timeout).await?;
        Ok(true)
    }

    pub async fn activate(&self) -> Res<()> {
        self.b
            .inner
            .cdp
            .send(
                "Target.activateTarget",
                json!({"targetId": self.st.target_id}),
                None,
            )
            .await?;
        Ok(())
    }

    pub async fn close(&self) -> Res<()> {
        let r = self
            .b
            .inner
            .cdp
            .send(
                "Target.closeTarget",
                json!({"targetId": self.st.target_id}),
                None,
            )
            .await;
        self.st.alive.store(false, Ordering::Relaxed);
        self.st.token.cancel();
        r.map(|_| ())
    }

    pub async fn set_viewport(&self, width: u32, height: u32, scale: f64, mobile: bool) -> Res<()> {
        self.call(
            "Emulation.setDeviceMetricsOverride",
            json!({"width": width, "height": height, "deviceScaleFactor": scale, "mobile": mobile}),
        )
        .await?;
        Ok(())
    }

    // ----- snapshot -----

    pub async fn snapshot(&self, include_text: bool) -> Res<Snapshot> {
        self.live()?;
        let revision = self.b.inner.revision.fetch_add(1, Ordering::Relaxed) + 1;
        let url = self.url().await.ok();
        // The page, then its attached frame processes (TS `#snapshotTargets`, at most 12 documents).
        tokio::task::yield_now().await;
        let mut caps = vec![Capture {
            session: Some(self.st.session.clone()),
            target_id: None,
            url,
            child: false,
        }];
        caps.extend(
            self.st
                .children
                .lock()
                .unwrap()
                .iter()
                .take(MAX_SNAPSHOT_FRAMES - 1)
                .map(|c| Capture {
                    session: Some(c.session.clone()),
                    target_id: Some(c.target_id.clone()),
                    url: Some(c.url.clone()),
                    child: true,
                }),
        );
        let snap = snapshot::collect(&self.b.inner.cdp, &caps, revision, include_text).await?;
        *self.st.targets.lock().unwrap() = snap.targets.clone();
        self.st.revision.store(revision, Ordering::Relaxed);
        Ok(snap)
    }

    fn record(&self, r: &str) -> Res<TargetRecord> {
        let rev: u64 = r
            .split(':')
            .next()
            .and_then(|x| x.parse().ok())
            .unwrap_or(0);
        if rev != self.st.revision.load(Ordering::Relaxed) {
            return err("The page changed since that snapshot. Take a fresh snapshot.");
        }
        match self.st.targets.lock().unwrap().get(r) {
            Some(t) => Ok(t.clone()),
            None => err("Unknown element reference. Take a fresh snapshot."),
        }
    }

    /// The record of a ref and the session its element lives in: the page, or the attached frame
    /// process (TS `#resolveTargetEffect`: a frame that detached makes the ref unavailable).
    fn resolve(&self, r: &str) -> Res<(TargetRecord, Sess)> {
        let rec = self.record(r)?;
        let session = match &rec.target_id {
            None => self.st.session.clone(),
            Some(t) => match self.st.children.lock().unwrap().iter().find(|c| &c.target_id == t) {
                Some(c) => c.session.clone(),
                None => return err("Element reference is no longer available. Take a fresh snapshot."),
            },
        };
        Ok((
            rec,
            Sess {
                cdp: self.b.inner.cdp.clone(),
                session: Some(session),
            },
        ))
    }

    fn pointer_in(&self, session: Option<&str>) -> Option<Point> {
        self.st
            .pointer
            .lock()
            .unwrap()
            .as_ref()
            .filter(|(_, s)| s.as_deref() == session)
            .map(|(p, _)| *p)
    }

    // ----- actions -----

    /// Run an input sequence in an owned task. If a dialog opens first (the page blocks the input
    /// ack until the dialog is handled), return `DialogOpened`; the sequence finishes afterwards.
    async fn run_input<F>(&self, fut: F) -> Res<ActionOutcome>
    where
        F: std::future::Future<Output = Res<()>> + Send + 'static,
    {
        self.live()?;
        let mut dialog_rx = self.st.dialog.subscribe();
        let token = self.st.token.clone();
        let mut task = tokio::spawn(async move {
            tokio::select! { _ = token.cancelled() => Ok(()), r = fut => r }
        });
        loop {
            if let Some(d) = dialog_rx.borrow_and_update().clone() {
                return Ok(ActionOutcome::DialogOpened(d));
            }
            tokio::select! {
                r = &mut task => return match r { Ok(Ok(())) => Ok(ActionOutcome::Done), Ok(Err(e)) => Err(e), Err(e) => err(format!("input task failed: {e}")) },
                c = dialog_rx.changed() => { if c.is_err() { return err("tab closed"); } }
            }
        }
    }

    pub async fn click_at(
        &self,
        x: f64,
        y: f64,
        button: Button,
        clicks: u32,
        modifiers: u32,
    ) -> Res<ActionOutcome> {
        let s = self.sess();
        let from = self.pointer_in(s.session.as_deref());
        *self.st.pointer.lock().unwrap() = Some((Point { x, y }, s.session.clone()));
        self.run_input(async move {
            input::mouse_click(
                &s,
                Point { x, y },
                button,
                clicks,
                modifiers,
                from,
                &mut Jitter::seeded(),
            )
            .await
        })
        .await
    }

    /// Click an element like TS `click`: hit-tested point, press guard, up to three attempts when the
    /// page moves the target while the pointer comes near.
    pub async fn click_node(
        &self,
        backend_node_id: i64,
        button: Button,
        clicks: u32,
        modifiers: u32,
    ) -> Res<ActionOutcome> {
        self.click_node_in(self.sess(), backend_node_id, button, clicks, modifiers)
            .await
    }

    async fn click_node_in(
        &self,
        s: Sess,
        backend_node_id: i64,
        button: Button,
        clicks: u32,
        modifiers: u32,
    ) -> Res<ActionOutcome> {
        let st = self.st.clone();
        self.run_input(async move {
            let ctx = actions::node_frame_context(&s, backend_node_id).await;
            for attempt in 1.. {
                let at = actions::element_point(&s, backend_node_id, true, true).await?;
                let from = {
                    let mut p = st.pointer.lock().unwrap();
                    let from = p.as_ref().filter(|(_, ps)| *ps == s.session).map(|(pt, _)| *pt);
                    *p = Some((at, s.session.clone()));
                    from
                };
                let mut rng = Jitter::seeded();
                let press = input::mouse_click(&s, at, button, clicks, modifiers, from, &mut rng);
                let missed = actions::guarded_press(&s, backend_node_id, ctx, press).await?;
                let Some(missed) = missed else { return Ok(()) };
                if attempt >= actions::CLICK_PRESS_ATTEMPTS {
                    return err(actions::click_moved_message(&missed));
                }
            }
            Ok(())
        })
        .await
    }

    pub async fn click_ref(&self, r: &str) -> Res<ActionOutcome> {
        self.click_ref_with(r, Button::Left, 1, 0).await
    }

    pub async fn click_ref_with(
        &self,
        r: &str,
        button: Button,
        clicks: u32,
        modifiers: u32,
    ) -> Res<ActionOutcome> {
        let (rec, s) = self.resolve(r)?;
        self.click_node_in(s, rec.backend_node_id, button, clicks, modifiers)
            .await
    }

    /// TS `hover`: scroll the element in, hit-test it and move the pointer there (trusted input).
    pub async fn hover_ref(&self, r: &str) -> Res<ActionOutcome> {
        let (rec, s) = self.resolve(r)?;
        let st = self.st.clone();
        self.run_input(async move {
            let at = actions::element_point(&s, rec.backend_node_id, true, true).await?;
            let from = {
                let mut p = st.pointer.lock().unwrap();
                let from = p.as_ref().filter(|(_, ps)| *ps == s.session).map(|(pt, _)| *pt);
                *p = Some((at, s.session.clone()));
                from
            };
            input::pointer_move(&s, from, at, 0, &mut Jitter::seeded()).await
        })
        .await
    }

    /// TS `setChecked`: checkbox and radio inputs only, clicked once when the state differs.
    pub async fn set_checked(&self, r: &str, checked: bool) -> Res<ActionOutcome> {
        let (rec, s) = self.resolve(r)?;
        let id = rec.backend_node_id;
        self.run_input(async move {
            let state = actions::call_on_node(
                &s,
                id,
                "function() {\n          if (this.localName !== 'input' || (this.type !== 'checkbox' && this.type !== 'radio')) {\n            throw new Error('Target is not checkable.');\n          }\n          return {\n            checked: Boolean(this.checked),\n            radio: this.localName === 'input' && this.type === 'radio',\n          };\n        }",
                vec![],
                None,
            )
            .await?;
            let (Some(now), Some(radio)) = (state["checked"].as_bool(), state["radio"].as_bool()) else {
                return err("Target returned an invalid checked state.");
            };
            if radio && now && !checked {
                return err("A selected radio button cannot be cleared directly. Select another radio option instead.");
            }
            if now != checked {
                let at = actions::element_point(&s, id, true, true).await?;
                for t in ["mousePressed", "mouseReleased"] {
                    s.call(
                        "Input.dispatchMouseEvent",
                        json!({"type": t, "x": at.x, "y": at.y, "button": "left", "clickCount": 1}),
                    )
                    .await?;
                }
            }
            let updated = actions::call_on_node(&s, id, "function() { return Boolean(this.checked); }", vec![], None).await?;
            if updated != json!(checked) {
                return err("Target did not reach the requested checked state.");
            }
            Ok(())
        })
        .await
    }

    /// Focus the element (when given) and type. Text goes through key events when short and plain.
    pub async fn type_text(&self, r: Option<&str>, text: &str, clear: bool) -> Res<ActionOutcome> {
        let mut s = self.sess();
        if let Some(r) = r {
            let (rec, rs) = self.resolve(r)?;
            input::prepare_text_target(&rs, rec.backend_node_id, clear).await?;
            s = rs;
        }
        let text = text.to_string();
        self.run_input(async move { input::type_text(&s, &text).await })
            .await
    }

    pub async fn press(&self, spec: &str) -> Res<ActionOutcome> {
        let (s, spec) = (self.sess(), spec.to_string());
        self.run_input(async move { input::press(&s, &spec).await })
            .await
    }

    /// Wheel scroll at the viewport centre (or `at`).
    pub async fn scroll_by(&self, dx: f64, dy: f64, at: Option<Point>) -> Res<()> {
        let p = match at {
            Some(p) => p,
            None => {
                let m = self.call("Page.getLayoutMetrics", json!({})).await?;
                Point {
                    x: m["cssVisualViewport"]["clientWidth"]
                        .as_f64()
                        .unwrap_or(800.0)
                        / 2.0,
                    y: m["cssVisualViewport"]["clientHeight"]
                        .as_f64()
                        .unwrap_or(600.0)
                        / 2.0,
                }
            }
        };
        input::wheel(&self.sess(), p, dx, dy, 0).await
    }

    pub async fn scroll_into_view(&self, r: &str) -> Res<()> {
        let (rec, s) = self.resolve(r)?;
        s.call(
            "DOM.scrollIntoViewIfNeeded",
            json!({"backendNodeId": rec.backend_node_id}),
        )
        .await?;
        Ok(())
    }

    pub async fn select(&self, r: &str, values: &[String]) -> Res<Vec<String>> {
        let (rec, s) = self.resolve(r)?;
        input::select_options(&s, rec.backend_node_id, values).await
    }

    pub async fn handle_dialog(&self, accept: bool, prompt_text: Option<&str>) -> Res<()> {
        let mut p = json!({"accept": accept});
        if let Some(t) = prompt_text {
            p["promptText"] = json!(t);
        }
        self.call("Page.handleJavaScriptDialog", p).await?;
        Ok(())
    }

    pub async fn screenshot(&self, format: ImageFormat, full_page: bool) -> Res<Vec<u8>> {
        let mut p = match format {
            ImageFormat::Png => json!({"format": "png"}),
            ImageFormat::Jpeg(q) => json!({"format": "jpeg", "quality": q}),
        };
        if full_page {
            p["captureBeyondViewport"] = json!(true);
            let m = self.call("Page.getLayoutMetrics", json!({})).await?;
            let c = &m["cssContentSize"];
            p["clip"] =
                json!({"x": 0, "y": 0, "width": c["width"], "height": c["height"], "scale": 1});
        }
        let r = self.call("Page.captureScreenshot", p).await?;
        Ok(base64::engine::general_purpose::STANDARD.decode(r["data"].as_str().unwrap_or(""))?)
    }

    /// Snapshot like TS `BrowserTab.snapshot`: when the page shows busy markers (or is a young empty
    /// document) wait for it to settle, then read again. `budget` is the time left for the whole call.
    pub async fn snapshot_settled(&self, include_text: bool, budget: Duration) -> Res<Snapshot> {
        let deadline = Instant::now() + budget;
        let s = self.sess();
        let (first, probe) = tokio::join!(self.snapshot(include_text), settle::probe_settle(&s));
        let mut snap = first?;
        let Some(probe) = probe else { return Ok(snap) };
        let busy_wait =
            probe.busy && *self.st.settle_timed_out.lock().unwrap() != Some(probe.document);
        let empty_wait = !probe.busy
            && (snap.elements.is_empty() || snap.fallback)
            && probe.empty_wait_ms > 0
            && *self.st.empty_waited.lock().unwrap() != Some(probe.document);
        let left = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .saturating_sub(u128::from(settle::SETTLE_RESERVE_MS)) as u64;
        let wait = if busy_wait {
            settle::SETTLE_BUSY_WAIT_MS
        } else {
            probe.empty_wait_ms
        }
        .min(left);
        if (busy_wait || empty_wait) && wait > 0 {
            if empty_wait {
                *self.st.empty_waited.lock().unwrap() = Some(probe.document);
            }
            let settled = settle::wait_for_settle(&s, empty_wait, wait).await;
            if !settled && busy_wait {
                *self.st.settle_timed_out.lock().unwrap() = Some(probe.document);
            }
            snap = self.snapshot(include_text).await?;
        }
        Ok(snap)
    }

    /// The card/secret scrub of this tab (shared with the host, which applies it to snapshots and titles).
    pub fn scrub(&self) -> std::sync::MutexGuard<'_, crate::scrub::CardValueScrub> {
        self.st.scrub.lock().unwrap()
    }

    /// One pointer, key, paste, cut or IME input from the pane (user view). Runs in order with the
    /// caller; it does not wait for dialogs like agent actions do.
    pub async fn pane_input(&self, input: &crate::pane::PaneInput) -> Res<()> {
        use crate::pane::{PaneInput, PointerAction};
        self.live()?;
        let held = *self.st.view_button.lock().unwrap();
        if let PaneInput::Pointer {
            action,
            x,
            y,
            button,
            ..
        } = input
        {
            *self.st.pointer.lock().unwrap() = Some((Point { x: *x, y: *y }, Some(self.st.session.clone())));
            match action {
                PointerAction::Down => *self.st.view_button.lock().unwrap() = Some(*button),
                PointerAction::Up => *self.st.view_button.lock().unwrap() = None,
                _ => {}
            }
        }
        crate::pane::dispatch(&self.sess(), input, held).await
    }

    /// Selected text of the focused field (None when longer than `max` or a password).
    pub async fn selection_text(&self, max: usize) -> Res<Option<String>> {
        self.live()?;
        crate::pane::selection_text(&self.sess(), max).await
    }

    pub async fn drag(&self, from_ref: &str, to_ref: &str) -> Res<ActionOutcome> {
        let ((a, s), (b, s2)) = (self.resolve(from_ref)?, self.resolve(to_ref)?);
        if s.session != s2.session {
            return err("Cross-frame drag is not supported.");
        }
        self.run_input(async move {
            actions::drag(&s, a.backend_node_id, b.backend_node_id, None).await
        })
        .await
    }

    pub async fn upload_files(&self, r: &str, paths: &[String]) -> Res<()> {
        self.live()?;
        let (rec, s) = self.resolve(r)?;
        actions::upload_files(&s, rec.backend_node_id, paths).await
    }

    /// Ambiguity text (own text and list-item text) for refs of the last snapshot.
    pub async fn describe_refs(
        &self,
        refs: &[String],
    ) -> Res<Vec<Option<snapshot::TargetCandidateText>>> {
        // One batch per session (the page, then each frame process); answers keep the order of `refs`.
        type Group = (Option<String>, Vec<(usize, i64)>);
        let mut groups: Vec<Group> = vec![];
        for (i, r) in refs.iter().enumerate() {
            let (rec, s) = self.resolve(r)?;
            match groups.iter_mut().find(|g| g.0 == s.session) {
                Some(g) => g.1.push((i, rec.backend_node_id)),
                None => groups.push((s.session, vec![(i, rec.backend_node_id)])),
            }
        }
        let mut out: Vec<Option<snapshot::TargetCandidateText>> = vec![None; refs.len()];
        for (session, items) in groups {
            let ids: Vec<i64> = items.iter().map(|x| x.1).collect();
            let found = snapshot::describe_target_candidates(self.cdp(), session.as_deref(), &ids).await?;
            for ((i, _), d) in items.iter().zip(found) {
                out[*i] = d;
            }
        }
        Ok(out)
    }

    pub(crate) fn token(&self) -> CancellationToken {
        self.st.token.clone()
    }
}
