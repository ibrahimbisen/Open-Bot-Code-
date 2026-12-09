//! Host methods added in the fourth pass: cookie banners, idle sleep and freeze, identity, location, computer proxy.
//! (`impl Host` continues here so `host.rs` stays readable; `Host::handle` hands unknown methods to `handle_ext`.)

use crate::{
    Res, computer::{self, BridgeLink, ComputerExit}, consent, err,
    host::{Host, event},
    identity::{self, Identity},
    location::{self, Location, LocationRequests},
    relay::{Exit, Relay},
    tab::{ImageFormat, Tab, WaitUntil},
    tablimits::SleepRules,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex as StdMutex, atomic::{AtomicBool, Ordering}},
    time::Duration,
};
use tokio::{sync::Mutex, task::JoinHandle};

/// What a sleeping tab remembers (TS `tab.sleeping`: title and preview) and loads again on wake.
pub(crate) struct Sleeping {
    pub url: String,
    pub title: String,
    pub preview: Option<Vec<u8>>,
}

pub(crate) struct Ext {
    pub identity: StdMutex<Option<Identity>>,
    pub memory_low: AtomicBool,
    pub rules: StdMutex<Option<SleepRules>>,
    pub sleeping: Mutex<HashMap<String, Sleeping>>,
    pub wake_lock: Mutex<()>,
    pub consent: AtomicBool,
    /// The script world of the running banner watcher per tab (`consent::refuse`), needed to stop it.
    pub consent_worlds: StdMutex<HashMap<String, i64>>,
    pub locations: Arc<StdMutex<LocationRequests>>,
    /// Tabs whose question state changed (filled by the `LocationRequests` callback, drained by `flush_locations`).
    pub changed: Arc<StdMutex<Vec<String>>>,
    pub shared: StdMutex<HashMap<String, Location>>,
    pub always: StdMutex<HashMap<String, Location>>,
    pub answering: StdMutex<HashSet<String>>,
    pub bridge: Mutex<Option<Arc<BridgeLink>>>,
    pub watcher: Mutex<Option<JoinHandle<()>>>,
}

impl Ext {
    pub fn new() -> Ext {
        let changed: Arc<StdMutex<Vec<String>>> = Arc::default();
        let c2 = changed.clone();
        Ext {
            identity: StdMutex::new(None),
            memory_low: AtomicBool::new(false),
            rules: StdMutex::new(None),
            sleeping: Mutex::default(),
            wake_lock: Mutex::new(()),
            consent: AtomicBool::new(true),
            consent_worlds: StdMutex::default(),
            locations: Arc::new(StdMutex::new(LocationRequests::new(move |t| c2.lock().unwrap_or_else(|e| e.into_inner()).push(t.to_string())))),
            changed,
            shared: StdMutex::default(),
            always: StdMutex::default(),
            answering: StdMutex::default(),
            bridge: Mutex::new(None),
            watcher: Mutex::new(None),
        }
    }
}

fn lock<T>(m: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn flag(p: &Value, k: &str) -> Option<bool> {
    p[k].as_bool()
}

impl Host {
    /// The caller's clock for tests (`nowMs`), else the real one.
    pub(crate) fn now_of(p: &Value) -> u64 {
        p["nowMs"].as_u64().unwrap_or_else(crate::host::now_ms)
    }

    // ---------- identity ----------

    /// Build the identity from the running browser and apply it to every tab attached from now on.
    pub(crate) async fn setup_identity(&self, p: &Value) -> Res<()> {
        let b = self.browser().await?;
        let langs: Vec<String> = p["languages"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
        let system = p["systemVersion"].as_str().map(String::from).unwrap_or_else(identity::detect_system_version);
        let id = Identity::from_version(&b.version().await?, &system, &langs)?;
        b.add_attach_command("Emulation.setUserAgentOverride", id.override_params());
        *lock(&self.ext.identity) = Some(id);
        Ok(())
    }

    // ---------- location: page shim and events ----------

    pub(crate) async fn setup_location(&self) -> Res<()> {
        let b = self.browser().await?;
        b.add_attach_command("Runtime.addBinding", json!({"name": location::BINDING}));
        b.add_attach_command("Page.addScriptToEvaluateOnNewDocument", json!({"source": location::PAGE_SHIM}));
        b.add_attach_command("Runtime.evaluate", json!({"expression": location::PAGE_SHIM}));
        Ok(())
    }

    /// Send `permission.request` events for tabs whose question changed.
    pub(crate) fn flush_locations(&self) {
        let tabs: Vec<String> = std::mem::take(&mut *lock(&self.ext.changed));
        for t in tabs {
            let req = lock(&self.ext.locations).request(&t);
            let _ = self.out.try_send(event("permission.request", json!({"tabId": t, "request": req.map(|r| json!({"id": r.id, "origin": r.origin, "permission": "geolocation"}))})));
        }
    }

    async fn set_location_override(&self, tab: &Tab, loc: Option<Location>) -> Res<()> {
        let (c, s) = (tab.cdp(), Some(tab.session()));
        match loc {
            Some(l) => c.send("Emulation.setGeolocationOverride", l.override_params(), s).await.map(|_| ()),
            None => c.send("Emulation.clearGeolocationOverride", json!({}), s).await.map(|_| ()),
        }
    }

    /// The page asked for the position (the shim called the binding): ask the user's side, then answer the page.
    pub(crate) async fn geo_asked(self: &Arc<Self>, tab_id: &str, payload: &str) {
        let Some(id) = serde_json::from_str::<Value>(payload).ok().and_then(|v| v["id"].as_i64()) else { return };
        let Ok(tab) = self.tab_raw(tab_id).await else { return };
        let (owner, usable) = {
            let l = lock(&self.limits);
            let m = l.get(tab_id);
            (m.and_then(|m| location::owner_of(m.owner_agent.as_deref(), m.owner_thread.as_deref())), m.is_some_and(|m| !m.secret && !m.private_session && !m.closing))
        };
        let origin = tab.url().await.ok().and_then(|u| location::origin_of(&u));
        let (tx, rx) = tokio::sync::oneshot::channel();
        let asked = match (owner, origin, usable) {
            (Some(owner), Some(origin), true) => {
                lock(&self.ext.locations).ask(tab_id, &owner, &origin, crate::host::now_ms(), Box::new(move |g| { let _ = tx.send(g); }));
                Some((owner, origin))
            }
            _ => {
                let _ = tx.send(false);
                None
            }
        };
        self.flush_locations();
        if asked.is_some() {
            let host = Arc::downgrade(self);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(location::LOCATION_ANSWER_TIMEOUT_MS)).await;
                if let Some(h) = host.upgrade() {
                    lock(&h.ext.locations).expire(crate::host::now_ms());
                    h.flush_locations();
                }
            });
        }
        let host = self.clone();
        let tab_id = tab_id.to_string();
        tokio::spawn(async move {
            let granted = rx.await.unwrap_or(false);
            let mut answer = granted;
            if let (true, Some((owner, origin))) = (granted, asked.as_ref()) {
                let shared = lock(&host.ext.shared).get(&tab_id).copied().or_else(|| lock(&host.ext.always).get(&location::always_key(owner, origin)).copied());
                if let Some(s) = shared {
                    lock(&host.ext.shared).insert(tab_id.clone(), s);
                    answer = host.set_location_override(&tab, Some(s)).await.is_ok() && lock(&host.ext.shared).get(&tab_id) == Some(&s);
                }
            }
            if let Some((_, origin)) = &asked {
                let setting = if answer { "granted" } else { "denied" };
                if let Ok(b) = host.browser().await {
                    let _ = b.cdp().send("Browser.setPermission", json!({"permission": {"name": "geolocation"}, "setting": setting, "origin": origin}), None).await;
                }
            }
            let _ = tab.cdp().send("Runtime.evaluate", json!({"expression": format!("window.__codebotGeoAnswer({id}, {answer})")}), Some(tab.session())).await;
        });
    }

    /// `answerPermission` / `#applyLocationAnswer`.
    async fn location_answer(&self, p: &Value) -> Res<Value> {
        let tab_id = crate::host::need(p, "tabId")?.to_string();
        let request_id = crate::host::need(p, "requestId")?.to_string();
        let tab = self.tab_raw(&tab_id).await?;
        let Some(origin) = lock(&self.ext.locations).pending_origin(&tab_id, &request_id) else { return Ok(json!({"ok": true})) };
        if !lock(&self.ext.answering).insert(request_id.clone()) {
            return Ok(json!({"ok": true}));
        }
        let r = self.apply_location_answer(&tab, &tab_id, &origin, &request_id, p).await;
        lock(&self.ext.answering).remove(&request_id);
        self.flush_locations();
        r.map(|_| json!({"ok": true}))
    }

    async fn apply_location_answer(&self, tab: &Tab, tab_id: &str, origin: &str, request_id: &str, p: &Value) -> Res<()> {
        let allow = p["allow"] == json!(true);
        let loc = if allow { Location::from_json(&p["location"]) } else { None };
        if let Some(l) = loc {
            if self.set_location_override(tab, Some(l)).await.is_err() {
                lock(&self.ext.locations).decide(tab_id, request_id, false, None);
                return err("Could not set the location for the page.");
            }
            lock(&self.ext.shared).insert(tab_id.to_string(), l);
        } else if lock(&self.ext.shared).remove(tab_id).is_some() {
            let _ = self.set_location_override(tab, None).await;
        }
        let owner = lock(&self.limits).get(tab_id).and_then(|m| location::owner_of(m.owner_agent.as_deref(), m.owner_thread.as_deref()));
        let always_owner: Option<String> = if allow && p["always"] == json!(true) && owner.is_some() { Some(if loc.is_some() { owner.clone().unwrap_or_default() } else { location::EVERY_LOCATION_OWNER.to_string() }) } else { None };
        let always_key = always_owner.as_ref().filter(|_| loc.is_some()).map(|o| location::always_key(o, origin));
        let before = always_key.as_ref().and_then(|k| lock(&self.ext.always).get(k).copied());
        if let (Some(k), Some(l)) = (&always_key, loc) {
            lock(&self.ext.always).insert(k.clone(), l);
        }
        if lock(&self.ext.locations).decide(tab_id, request_id, allow, always_owner.as_deref()) {
            return Ok(());
        }
        if let Some(k) = &always_key
            && lock(&self.ext.always).get(k).copied() == loc
        {
            match before {
                Some(b) => lock(&self.ext.always).insert(k.clone(), b),
                None => lock(&self.ext.always).remove(k),
            };
        }
        if let Some(l) = loc
            && lock(&self.ext.shared).get(tab_id) == Some(&l)
        {
            lock(&self.ext.shared).remove(tab_id);
            let _ = self.set_location_override(tab, None).await;
        }
        Ok(())
    }

    /// A main-frame navigation: drop questions and decisions for the old origin (TS `did-navigate`).
    pub(crate) async fn location_navigated(&self, tab_id: &str, url: &str) {
        let dropped = lock(&self.ext.locations).navigated(tab_id, location::origin_of(url).as_deref());
        self.flush_locations();
        if dropped && lock(&self.ext.shared).remove(tab_id).is_some()
            && let Ok(t) = self.tab_raw(tab_id).await
        {
            let _ = self.set_location_override(&t, None).await;
        }
    }

    pub(crate) fn forget_location(&self, tab_id: &str) {
        lock(&self.ext.locations).forget(tab_id);
        lock(&self.ext.shared).remove(tab_id);
        self.flush_locations();
    }

    // ---------- events: cookie banners and location ----------

    /// One task reads the browser's events for what the host reacts to by itself.
    pub(crate) async fn start_watcher(self: &Arc<Self>) -> Res<()> {
        let b = self.browser().await?;
        let mut rx = b.cdp().subscribe();
        let host = Arc::downgrade(self);
        let h = tokio::spawn(async move {
            loop {
                let ev = match rx.recv().await {
                    Ok(e) => e,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                };
                let Some(host) = host.upgrade() else { break };
                let Some(session) = ev.session_id.as_deref() else { continue };
                let Ok(b) = host.browser().await else { continue };
                let Some(tab_id) = b.target_of_session(session) else { continue };
                match ev.method.as_str() {
                    // TS: `dom-ready` of a tab an agent runs.
                    "Page.domContentEventFired" if host.ext.consent.load(Ordering::Relaxed) && lock(&host.limits).agent_runs(&tab_id) => {
                        lock(&host.ext.consent_worlds).remove(&tab_id);
                        if let Ok(t) = host.tab_raw(&tab_id).await {
                            let h2 = host.clone();
                            tokio::spawn(async move {
                                let id = t.target_id().to_string();
                                if let Ok(Some(c)) = consent::refuse(&t).await {
                                    lock(&h2.ext.consent_worlds).insert(id.clone(), c);
                                    // A take-over that began while the script was starting: stop it again.
                                    if !lock(&h2.limits).agent_runs(&id) {
                                        let _ = consent::stop(&t, Some(c)).await;
                                    }
                                }
                            });
                        }
                    }
                    "Runtime.bindingCalled" if ev.params["name"] == location::BINDING => {
                        let payload = ev.params["payload"].as_str().unwrap_or("").to_string();
                        host.geo_asked(&tab_id, &payload).await;
                    }
                    "Page.frameNavigated" if ev.params["frame"]["parentId"].is_null() => {
                        let url = ev.params["frame"]["url"].as_str().unwrap_or("").to_string();
                        host.location_navigated(&tab_id, &url).await;
                    }
                    _ => {}
                }
            }
        });
        *self.ext.watcher.lock().await = Some(h);
        Ok(())
    }

    // ---------- sleep, freeze, wake ----------

    async fn set_frozen(&self, tab: &Tab, frozen: bool) -> Res<()> {
        tab.cdp().send("Page.setWebLifecycleState", json!({"state": if frozen { "frozen" } else { "active" }}), Some(tab.session())).await?;
        lock(&self.limits).set_frozen(tab.target_id(), frozen);
        Ok(())
    }

    /// `#sleep`: remember address, title and a preview, then unload the page (about:blank) to free its memory.
    pub async fn sleep_tab(&self, id: &str) -> Res<bool> {
        let t = self.tab_raw(id).await?;
        {
            let l = lock(&self.limits);
            if l.is_sleeping(id) || l.get(id).is_none() {
                return Ok(false);
            }
        }
        let requested = lock(&self.limits).get(id).and_then(|m| m.requested_url.clone());
        let url = t.url().await.unwrap_or_default();
        let title = t.title().await.unwrap_or_default();
        if lock(&self.limits).get(id).is_some_and(|m| m.frozen) {
            self.set_frozen(&t, false).await?;
        }
        let preview = if url == "about:blank" { None } else { t.screenshot(ImageFormat::Jpeg(60), false).await.ok() };
        if t.pending_dialog().is_some() {
            let _ = t.handle_dialog(false, None).await;
        }
        self.forget_location(id);
        t.navigate("about:blank", WaitUntil::Load, Duration::from_secs(10)).await?;
        let url = requested.filter(|u| !u.is_empty()).unwrap_or(url);
        self.ext.sleeping.lock().await.insert(id.to_string(), Sleeping { url, title: title.clone(), preview });
        lock(&self.limits).set_sleeping(id, true);
        let _ = self.out.try_send(event("tab.sleep", json!({"tabId": id, "sleeping": true, "title": title})));
        Ok(true)
    }

    /// `#wake` (`loadSavedPage`): open the saved address again and forget the history of the blank page.
    pub async fn wake_tab(&self, id: &str, now: u64) -> Res<bool> {
        let _g = self.ext.wake_lock.lock().await;
        if !lock(&self.limits).is_sleeping(id) {
            return Ok(false);
        }
        let t = self.tab_raw(id).await?;
        let saved = self.ext.sleeping.lock().await.get(id).map(|s| s.url.clone());
        if let Some(url) = saved.filter(|u| !u.is_empty() && u != "about:blank") {
            t.navigate(&url, WaitUntil::Load, Duration::from_secs(30)).await?;
            let _ = t.cdp().send("Page.resetNavigationHistory", json!({}), Some(t.session())).await;
        }
        self.ext.sleeping.lock().await.remove(id);
        {
            let mut l = lock(&self.limits);
            l.set_sleeping(id, false);
            l.touch(id, now);
        }
        let _ = self.out.try_send(event("tab.sleep", json!({"tabId": id, "sleeping": false})));
        Ok(true)
    }

    /// Before a tab is used: wake it if it sleeps, thaw it if frozen, and count the use (`lastUsedAt`).
    pub(crate) async fn resume(&self, id: &str, now: u64) -> Res<()> {
        let (sleeping, frozen) = {
            let mut l = lock(&self.limits);
            l.touch(id, now);
            l.get(id).map(|m| (m.sleeping, m.frozen)).unwrap_or((false, false))
        };
        if sleeping {
            self.wake_tab(id, now).await?;
        } else if frozen {
            let t = self.tab_raw(id).await?;
            self.set_frozen(&t, false).await?;
        }
        Ok(())
    }

    /// One sleep sweep: freeze tabs idle for 2 minutes, sleep tabs idle for 15 (5 when memory is low) and the ones
    /// beyond the 3 most recent after 2 minutes. Returns `(frozen, slept)` ids.
    pub async fn sleep_sweep(&self, now: u64) -> (Vec<String>, Vec<String>) {
        let rules = lock(&self.ext.rules).unwrap_or_default().with_memory(self.ext.memory_low.load(Ordering::Relaxed));
        let dialogs: HashSet<String> = self.tabs.lock().await.iter().filter(|(_, t)| t.pending_dialog().is_some()).map(|(id, _)| id.clone()).collect();
        // A tab with an open location question is busy (TS `#tabBusy`: `permissionRequest`).
        let asking: Vec<String> = lock(&self.limits).ids().into_iter().filter(|id| lock(&self.ext.locations).request(id).is_some()).collect();
        for id in asking {
            lock(&self.limits).touch(&id, now);
        }
        let plan = lock(&self.limits).plan_sleep(now, rules, &|id| dialogs.contains(id));
        let (mut frozen, mut slept) = (vec![], vec![]);
        for id in plan.freeze {
            if let Ok(t) = self.tab_raw(&id).await {
                match self.set_frozen(&t, true).await {
                    Ok(()) => frozen.push(id),
                    Err(e) => eprintln!("browser: unable to change the lifecycle state of a tab: {e}"),
                }
            }
        }
        for id in plan.sleep {
            match self.sleep_tab(&id).await {
                Ok(true) => slept.push(id),
                Ok(false) => {}
                Err(e) => eprintln!("browser: unable to sleep a tab: {e}"),
            }
        }
        (frozen, slept)
    }

    // ---------- computer proxy ----------

    /// Start the loopback bridge for computer exits (once) and return it.
    pub(crate) async fn bridge(&self) -> Res<Arc<BridgeLink>> {
        let mut g = self.ext.bridge.lock().await;
        if let Some(b) = g.as_ref() {
            return Ok(b.clone());
        }
        let b = BridgeLink::start(self.out.clone()).await?;
        *g = Some(b.clone());
        Ok(b)
    }

    /// Relay through a member's computer: returns `(rules, sign-in)` for `--proxy-server`.
    pub(crate) async fn open_computer_relay(&self, member_id: &str) -> Res<(String, (String, String))> {
        let link = self.bridge().await?;
        let exit: Arc<dyn Exit> = Arc::new(ComputerExit::new(member_id, link));
        let r = Relay::open(exit).await?;
        let out = (r.rules(), (r.username.to_string(), r.password.clone()));
        *self.relay.lock().await = Some(r);
        Ok(out)
    }

    // ---------- methods ----------

    pub(crate) async fn handle_ext(self: &Arc<Self>, method: &str, p: Value) -> Option<Res<Value>> {
        Some(match method {
            // Flags the TS side pushes (see `For p4-core`): shared context, uploads, secret, take-over, user control.
            "tabsFlags" => (|| {
                let id = crate::host::need(&p, "tabId")?;
                let mut l = lock(&self.limits);
                let Some(t) = l.get_mut(id) else { return Ok(json!({"ok": true})) };
                if let Some(v) = flag(&p, "held") { t.held = v }
                if let Some(v) = flag(&p, "sharedContext") { t.shared_context = v }
                if let Some(v) = flag(&p, "uploads") { t.uploads = v }
                if let Some(v) = flag(&p, "secret") { t.secret = v }
                if let Some(v) = flag(&p, "userControl") { t.user_control = v }
                let took_over = flag(&p, "takeover").is_some_and(|v| v && !t.takeover);
                if let Some(v) = flag(&p, "takeover") { t.takeover = v }
                drop(l);
                if took_over {
                    let host = self.clone();
                    let id = id.to_string();
                    tokio::spawn(async move {
                        if let Ok(t) = host.tab_raw(&id).await {
                            let c = lock(&host.ext.consent_worlds).remove(&id);
                            let _ = consent::stop(&t, c).await;
                        }
                    });
                }
                Ok(json!({"ok": true}))
            })(),
            "tabsMemory" => {
                self.ext.memory_low.store(p["low"] == json!(true), Ordering::Relaxed);
                Ok(json!({"ok": true}))
            }
            "tabsSleepConfig" => {
                let mut r = SleepRules::default();
                if let Some(v) = p["idleMs"].as_u64() { r.idle_ms = v }
                if let Some(v) = p["awakeGraceMs"].as_u64() { r.awake_grace_ms = v }
                if let Some(v) = p["freezeMs"].as_u64() { r.freeze_ms = v }
                if let Some(v) = p["maxAwake"].as_u64() { r.max_awake = v as usize }
                *lock(&self.ext.rules) = Some(r);
                Ok(json!({"ok": true}))
            }
            "tabsSleepSweep" => {
                let (frozen, slept) = self.sleep_sweep(Self::now_of(&p)).await;
                Ok(json!({"frozen": frozen, "slept": slept}))
            }
            // `releaseIdleTabs`: sleep the tabs of owners whose threads are not running.
            "tabsRelease" => {
                let running: HashSet<String> = p["runningThreadIds"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
                let ids = lock(&self.limits).plan_release(&|t| running.contains(t));
                let mut slept = vec![];
                for id in ids {
                    match self.sleep_tab(&id).await {
                        Ok(true) => slept.push(id),
                        Ok(false) => {}
                        Err(e) => eprintln!("browser: unable to sleep a tab to free memory: {e}"),
                    }
                }
                Ok(json!({"slept": slept}))
            }
            "tabSleep" => (async { Ok(json!({"slept": self.sleep_tab(crate::host::need(&p, "tabId")?).await?})) }).await,
            "tabWake" => (async { Ok(json!({"woke": self.wake_tab(crate::host::need(&p, "tabId")?, Self::now_of(&p)).await?})) }).await,
            "tabSleepState" => (async {
                let id = crate::host::need(&p, "tabId")?;
                let (sleeping, frozen) = lock(&self.limits).get(id).map(|m| (m.sleeping, m.frozen)).unwrap_or((false, false));
                let title = self.ext.sleeping.lock().await.get(id).map(|s| s.title.clone());
                Ok(json!({"sleeping": sleeping, "frozen": frozen, "title": title}))
            }).await,
            // The saved preview of a sleeping tab (TS: `sleeping.preview`), base64 JPEG.
            "tabPreview" => (async {
                use base64::Engine;
                let id = crate::host::need(&p, "tabId")?;
                match self.ext.sleeping.lock().await.get(id) {
                    Some(s) => match &s.preview {
                        Some(b) => Ok(json!({"data": base64::engine::general_purpose::STANDARD.encode(b), "format": "jpeg"})),
                        None => err("Browser preview is not saved for a sleeping tab."),
                    },
                    None => err("The tab is not sleeping."),
                }
            }).await,
            "consentEnable" => {
                self.ext.consent.store(p["enabled"] != json!(false), Ordering::Relaxed);
                Ok(json!({"ok": true}))
            }
            // Run the banner watcher now (tests, or a caller that wants it before `DOMContentLoaded`) / stop it.
            "consentRefuse" => (async {
                let id = crate::host::need(&p, "tabId")?;
                let started = consent::refuse(&self.tab_raw(id).await?).await?;
                if let Some(c) = started {
                    lock(&self.ext.consent_worlds).insert(id.to_string(), c);
                }
                Ok(json!({"started": started.is_some()}))
            }).await,
            "consentStop" => (async {
                let id = crate::host::need(&p, "tabId")?;
                let c = lock(&self.ext.consent_worlds).remove(id);
                consent::stop(&self.tab_raw(id).await?, c).await.map(|_| json!({"ok": true}))
            }).await,
            "identity" => Ok(json!(lock(&self.ext.identity).as_ref().map(|i| i.override_params()))),
            "locationRequest" => (|| {
                let id = crate::host::need(&p, "tabId")?;
                Ok(json!({"request": lock(&self.ext.locations).request(id).map(|r| json!({"id": r.id, "origin": r.origin, "permission": "geolocation"}))}))
            })(),
            "locationAnswer" => self.location_answer(&p).await,
            "locationForget" => (|| {
                self.forget_location(crate::host::need(&p, "tabId")?);
                Ok(json!({"ok": true}))
            })(),
            "locationClear" => {
                lock(&self.ext.locations).clear();
                lock(&self.ext.shared).clear();
                lock(&self.ext.always).clear();
                self.flush_locations();
                Ok(json!({"ok": true}))
            }
            // Set or clear the position of one tab directly (no question): `{latitude, longitude, accuracyMeters}` or none.
            "locationSet" => (async {
                let t = self.tab_raw(crate::host::need(&p, "tabId")?).await?;
                let loc = Location::from_json(&p);
                self.set_location_override(&t, loc).await?;
                Ok(json!({"ok": true}))
            }).await,
            "egressRefuse" => (async {
                let link = self.bridge().await?;
                Ok(json!({"refused": computer::refuse_from_params(&link, &p)?}))
            }).await,
            "egressBridge" => (async {
                let link = self.bridge().await?;
                Ok(json!({"bridge": link.address()}))
            }).await,
            _ => return None,
        })
    }
}

