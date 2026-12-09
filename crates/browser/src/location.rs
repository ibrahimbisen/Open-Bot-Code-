//! Location (geolocation) requests and overrides. Port of `backend/browser-location.ts` (`BrowserLocationRequests`:
//! one pending question per tab, the decision per tab and origin, "always allow" per owner or for every owner, the
//! 10 minute answer limit) and of the apply step of `browser-cdp.ts` (`Emulation.setGeolocationOverride`, accuracy 50).
//!
//! Electron asks through `setPermissionRequestHandler`; a separate Chromium has no such hook over CDP. The host puts a
//! small script in the top frame of every tab (`PAGE_SHIM`, installed with `Page.addScriptToEvaluateOnNewDocument`)
//! that holds each `navigator.geolocation` call until the host answers through the `__codebotGeo` binding, then the
//! host sets `Browser.setPermission` for the origin. The state machine below is the TS one, with the clock passed in.

use rand::Rng;
use std::collections::HashSet;

pub const LOCATION_ANSWER_TIMEOUT_MS: u64 = 10 * 60_000;
pub const EVERY_LOCATION_OWNER: &str = "*";
pub const DEFAULT_ACCURACY: f64 = 50.0;
pub const BINDING: &str = "__codebotGeo";

/// Shim for the top frame: every geolocation call waits for the host's answer (`__codebotGeoAnswer(id, granted)`).
pub const PAGE_SHIM: &str = r#"(() => {
  if (window !== window.top || !navigator.geolocation || window.__codebotGeoShim) return;
  Object.defineProperty(window, "__codebotGeoShim", { value: true });
  const geo = navigator.geolocation;
  const real = { getCurrentPosition: geo.getCurrentPosition.bind(geo), watchPosition: geo.watchPosition.bind(geo), clearWatch: geo.clearWatch.bind(geo) };
  const waiting = new Map();
  let asked = 0;
  let watches = 0;
  const cleared = new Set();
  const live = new Map();
  Object.defineProperty(window, "__codebotGeoAnswer", { value: (id, granted) => { const done = waiting.get(id); if (done) { waiting.delete(id); done(granted); } } });
  const ask = () => new Promise((resolve) => {
    const id = ++asked;
    waiting.set(id, resolve);
    try { window.__codebotGeo(JSON.stringify({ id })); } catch { waiting.delete(id); resolve(false); }
  });
  const denied = () => ({ code: 1, message: "User denied Geolocation", PERMISSION_DENIED: 1, POSITION_UNAVAILABLE: 2, TIMEOUT: 3 });
  geo.getCurrentPosition = (ok, fail, options) => { ask().then((granted) => { if (granted) real.getCurrentPosition(ok, fail, options); else if (fail) fail(denied()); }); };
  geo.watchPosition = (ok, fail, options) => {
    const id = ++watches;
    ask().then((granted) => {
      if (cleared.has(id)) return;
      if (granted) live.set(id, real.watchPosition(ok, fail, options)); else if (fail) fail(denied());
    });
    return id;
  };
  geo.clearWatch = (id) => { cleared.add(id); if (live.has(id)) real.clearWatch(live.get(id)); live.delete(id); };
})();"#;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Location {
    pub latitude: f64,
    pub longitude: f64,
    pub accuracy_meters: Option<f64>,
}

impl Location {
    pub fn from_json(v: &serde_json::Value) -> Option<Location> {
        Some(Location { latitude: v["latitude"].as_f64()?, longitude: v["longitude"].as_f64()?, accuracy_meters: v["accuracyMeters"].as_f64() })
    }
    /// Parameters of `Emulation.setGeolocationOverride`.
    pub fn override_params(&self) -> serde_json::Value {
        serde_json::json!({"latitude": self.latitude, "longitude": self.longitude, "accuracy": self.accuracy_meters.unwrap_or(DEFAULT_ACCURACY)})
    }
}

pub fn always_key(owner: &str, origin: &str) -> String {
    format!("{owner}\n{origin}")
}

/// `locationOwner`: `agent:<id>` first, then `thread:<id>`.
pub fn owner_of(agent: Option<&str>, thread: Option<&str>) -> Option<String> {
    agent.map(|a| format!("agent:{a}")).or_else(|| thread.map(|t| format!("thread:{t}")))
}

/// `locationOrigin`: only http(s) pages have one.
pub fn origin_of(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    matches!(u.scheme(), "http" | "https").then(|| u.origin().ascii_serialization())
}

pub type Answer = Box<dyn FnOnce(bool) + Send>;

struct Pending {
    id: String,
    origin: String,
    answers: Vec<Answer>,
    deadline_ms: u64,
}

struct TabLocation {
    owner: String,
    pending: Option<Pending>,
    decision: Option<(String, bool)>,
}

/// `{id, origin, permission: "geolocation"}`.
#[derive(Clone, Debug, PartialEq)]
pub struct PermissionRequest {
    pub id: String,
    pub origin: String,
}

fn settle(pending: Option<Pending>, granted: bool) {
    if let Some(p) = pending {
        for answer in p.answers {
            answer(granted);
        }
    }
}

fn request_id() -> String {
    let mut b = [0u8; 16];
    rand::rng().fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

pub struct LocationRequests {
    /// Insertion order = TS `Map` order.
    tabs: Vec<(String, TabLocation)>,
    always: HashSet<String>,
    changed: Box<dyn Fn(&str) + Send>,
}

impl LocationRequests {
    pub fn new(changed: impl Fn(&str) + Send + 'static) -> Self {
        LocationRequests { tabs: vec![], always: HashSet::new(), changed: Box::new(changed) }
    }

    fn index(&self, tab: &str) -> Option<usize> {
        self.tabs.iter().position(|(id, _)| id == tab)
    }

    fn always_allowed(&self, owner: &str, origin: &str) -> bool {
        self.always.contains(&always_key(EVERY_LOCATION_OWNER, origin)) || self.always.contains(&always_key(owner, origin))
    }

    pub fn ask(&mut self, tab: &str, owner: &str, origin: &str, now: u64, answer: Answer) {
        let i = match self.index(tab) {
            Some(i) => i,
            None => {
                self.tabs.push((tab.into(), TabLocation { owner: owner.into(), pending: None, decision: None }));
                self.tabs.len() - 1
            }
        };
        self.tabs[i].1.owner = owner.into();
        if let Some((o, allowed)) = &self.tabs[i].1.decision
            && o == origin
        {
            let allowed = *allowed;
            answer(allowed);
            return;
        }
        if let Some(p) = self.tabs[i].1.pending.as_mut()
            && p.origin == origin
        {
            p.answers.push(answer);
            return;
        }
        let replaced = self.tabs[i].1.pending.take();
        let had_replaced = replaced.is_some();
        settle(replaced, false);
        if self.always_allowed(owner, origin) {
            self.tabs[i].1.decision = Some((origin.into(), true));
            if had_replaced {
                (self.changed)(tab);
            }
            answer(true);
            return;
        }
        self.tabs[i].1.pending = Some(Pending { id: request_id(), origin: origin.into(), answers: vec![answer], deadline_ms: now + LOCATION_ANSWER_TIMEOUT_MS });
        (self.changed)(tab);
    }

    pub fn allowed(&self, tab: &str, owner: &str, origin: &str) -> bool {
        if let Some((_, t)) = self.tabs.iter().find(|(id, _)| id == tab)
            && let Some((o, allowed)) = &t.decision
            && o == origin
        {
            return *allowed;
        }
        self.always_allowed(owner, origin)
    }

    pub fn request(&self, tab: &str) -> Option<PermissionRequest> {
        let p = self.tabs.iter().find(|(id, _)| id == tab)?.1.pending.as_ref()?;
        Some(PermissionRequest { id: p.id.clone(), origin: p.origin.clone() })
    }

    pub fn pending_origin(&self, tab: &str, request_id: &str) -> Option<String> {
        let p = self.tabs.iter().find(|(id, _)| id == tab)?.1.pending.as_ref()?;
        (p.id == request_id).then(|| p.origin.clone())
    }

    /// Answer the pending question. `always_owner`: remember it for that owner (or `EVERY_LOCATION_OWNER`).
    pub fn decide(&mut self, tab: &str, request_id: &str, allowed: bool, always_owner: Option<&str>) -> bool {
        let Some(i) = self.index(tab) else { return false };
        let Some(origin) = self.tabs[i].1.pending.as_ref().filter(|p| p.id == request_id).map(|p| p.origin.clone()) else { return false };
        let Some(owner) = always_owner.filter(|_| allowed) else {
            self.settle_tab(i, allowed);
            return true;
        };
        self.always.insert(always_key(owner, &origin));
        for k in 0..self.tabs.len() {
            if owner != EVERY_LOCATION_OWNER && self.tabs[k].1.owner != owner {
                continue;
            }
            if let Some((o, a)) = &self.tabs[k].1.decision
                && *o == origin
                && !*a
            {
                self.tabs[k].1.decision = None;
            }
            if self.tabs[k].1.pending.as_ref().is_some_and(|p| p.origin == origin) {
                self.settle_tab(k, true);
            }
        }
        true
    }

    fn settle_tab(&mut self, i: usize, allowed: bool) {
        let Some(p) = self.tabs[i].1.pending.take() else { return };
        self.tabs[i].1.decision = Some((p.origin.clone(), allowed));
        let tab = self.tabs[i].0.clone();
        settle(Some(p), allowed);
        (self.changed)(&tab);
    }

    /// The tab moved to `origin`. True when an allowed decision for another origin was dropped (the caller clears its override).
    pub fn navigated(&mut self, tab: &str, origin: Option<&str>) -> bool {
        let Some(i) = self.index(tab) else { return false };
        let t = &mut self.tabs[i].1;
        let pending_dropped = t.pending.as_ref().is_some_and(|p| Some(p.origin.as_str()) != origin);
        let allowed_dropped = t.decision.as_ref().is_some_and(|(o, a)| Some(o.as_str()) != origin && *a);
        if pending_dropped {
            settle(t.pending.take(), false);
        }
        if t.decision.as_ref().is_some_and(|(o, _)| Some(o.as_str()) != origin) {
            t.decision = None;
        }
        if t.pending.is_none() && t.decision.is_none() {
            self.tabs.remove(i);
        }
        if pending_dropped {
            (self.changed)(tab);
        }
        allowed_dropped
    }

    pub fn forget(&mut self, tab: &str) {
        let Some(i) = self.index(tab) else { return };
        let (_, state) = self.tabs.remove(i);
        let had = state.pending.is_some();
        settle(state.pending, false);
        if had {
            (self.changed)(tab);
        }
    }

    pub fn clear(&mut self) {
        let ids: Vec<String> = self.tabs.iter().map(|(id, _)| id.clone()).collect();
        for id in ids {
            self.forget(&id);
        }
        self.always.clear();
    }

    /// Questions nobody answered for 10 minutes are refused (TS: a timer per question). Returns `(tab, request id)` refused.
    pub fn expire(&mut self, now: u64) -> Vec<(String, String)> {
        let due: Vec<(String, String)> = self
            .tabs
            .iter()
            .filter_map(|(tab, t)| t.pending.as_ref().filter(|p| p.deadline_ms <= now).map(|p| (tab.clone(), p.id.clone())))
            .collect();
        for (tab, id) in &due {
            self.decide(tab, id, false, None);
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    type Log = Arc<Mutex<Vec<String>>>;

    fn setup() -> (LocationRequests, Log) {
        let log: Log = Arc::default();
        let l2 = log.clone();
        (LocationRequests::new(move |t| l2.lock().unwrap().push(format!("changed {t}"))), log)
    }

    fn answer(log: &Log, name: &str) -> Answer {
        let (l, n) = (log.clone(), name.to_string());
        Box::new(move |g| l.lock().unwrap().push(format!("{n}={g}")))
    }

    #[test]
    fn ask_decide_and_remember() {
        let (mut r, log) = setup();
        r.ask("t1", "agent:a", "https://x.test", 0, answer(&log, "a1"));
        r.ask("t1", "agent:a", "https://x.test", 5, answer(&log, "a2"));
        let req = r.request("t1").unwrap();
        assert_eq!(req.origin, "https://x.test");
        assert_eq!(r.pending_origin("t1", &req.id).as_deref(), Some("https://x.test"));
        assert!(r.pending_origin("t1", "nope").is_none());
        assert!(!r.decide("t1", "nope", true, None));
        assert!(r.decide("t1", &req.id, true, None));
        assert_eq!(*log.lock().unwrap(), ["changed t1", "a1=true", "a2=true", "changed t1"]);
        assert!(r.allowed("t1", "agent:a", "https://x.test"));
        // The decision answers a new question for the same origin at once.
        r.ask("t1", "agent:a", "https://x.test", 9, answer(&log, "a3"));
        assert_eq!(log.lock().unwrap().last().unwrap(), "a3=true");
        // Navigating to another origin drops an allowed decision and reports it.
        assert!(r.navigated("t1", Some("https://y.test")));
        assert!(!r.allowed("t1", "agent:a", "https://x.test"));
    }

    #[test]
    fn always_for_owner_and_for_everyone() {
        let (mut r, log) = setup();
        r.ask("t1", "agent:a", "https://x.test", 0, answer(&log, "t1"));
        r.ask("t2", "agent:a", "https://x.test", 0, answer(&log, "t2"));
        r.ask("t3", "agent:b", "https://x.test", 0, answer(&log, "t3"));
        let id = r.request("t1").unwrap().id;
        assert!(r.decide("t1", &id, true, Some("agent:a")));
        let l = log.lock().unwrap().clone();
        assert!(l.contains(&"t1=true".to_string()) && l.contains(&"t2=true".to_string()) && !l.contains(&"t3=true".to_string()));
        assert!(r.request("t3").is_some());
        drop(l);
        // Always for the same owner answers a fresh tab without asking; another owner still asks.
        r.ask("t4", "agent:a", "https://x.test", 0, answer(&log, "t4"));
        assert_eq!(log.lock().unwrap().last().unwrap(), "t4=true");
        assert!(r.request("t4").is_none());
        // "Every owner" settles the other owner's question too.
        let id3 = r.request("t3").unwrap().id;
        assert!(r.decide("t3", &id3, true, Some(EVERY_LOCATION_OWNER)));
        assert!(r.allowed("t9", "agent:zzz", "https://x.test"));
        assert!(!r.allowed("t9", "agent:zzz", "https://other.test"));
    }

    #[test]
    fn refusal_new_question_navigation_forget_expire() {
        let (mut r, log) = setup();
        r.ask("t1", "thread:1", "https://x.test", 1_000, answer(&log, "q1"));
        // A question for another origin refuses the old one.
        r.ask("t1", "thread:1", "https://y.test", 2_000, answer(&log, "q2"));
        assert!(log.lock().unwrap().contains(&"q1=false".to_string()));
        // A refusal is remembered for the origin.
        let id = r.request("t1").unwrap().id;
        r.decide("t1", &id, false, Some("thread:1"));
        assert!(!r.allowed("t1", "thread:1", "https://y.test"));
        r.ask("t1", "thread:1", "https://y.test", 3_000, answer(&log, "q3"));
        assert_eq!(log.lock().unwrap().last().unwrap(), "q3=false");
        // Expiry: exactly 10 minutes after the question.
        r.ask("t2", "thread:1", "https://z.test", 10_000, answer(&log, "q4"));
        assert!(r.expire(10_000 + LOCATION_ANSWER_TIMEOUT_MS - 1).is_empty());
        let due = r.expire(10_000 + LOCATION_ANSWER_TIMEOUT_MS);
        assert_eq!(due.len(), 1);
        assert_eq!(log.lock().unwrap().iter().filter(|l| *l == "q4=false").count(), 1);
        // Forget and navigation refuse an open question.
        r.ask("t5", "thread:1", "https://a.test", 0, answer(&log, "q5"));
        assert!(!r.navigated("t5", Some("https://b.test")));
        assert!(log.lock().unwrap().contains(&"q5=false".to_string()));
        r.ask("t6", "thread:1", "https://a.test", 0, answer(&log, "q6"));
        r.forget("t6");
        assert!(log.lock().unwrap().contains(&"q6=false".to_string()));
        r.ask("t7", "thread:1", "https://a.test", 0, answer(&log, "q7"));
        r.clear();
        assert!(log.lock().unwrap().contains(&"q7=false".to_string()));
    }

    #[test]
    fn owners_origins_and_override_params() {
        assert_eq!(owner_of(Some("a"), Some("t")).as_deref(), Some("agent:a"));
        assert_eq!(owner_of(None, Some("t")).as_deref(), Some("thread:t"));
        assert_eq!(owner_of(None, None), None);
        assert_eq!(origin_of("https://a.test:8443/x?y#z").as_deref(), Some("https://a.test:8443"));
        assert_eq!(origin_of("file:///x"), None);
        assert_eq!(origin_of("not a url"), None);
        let l = Location { latitude: 1.5, longitude: -2.5, accuracy_meters: None };
        assert_eq!(l.override_params(), serde_json::json!({"latitude": 1.5, "longitude": -2.5, "accuracy": 50.0}));
        assert_eq!(always_key("agent:a", "https://x"), "agent:a\nhttps://x");
    }
}
