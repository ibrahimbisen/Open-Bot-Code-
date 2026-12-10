//! `MachineAlertMonitor` of src/main/machine-alerts.ts: every minute it reads the machine (disk, memory, CPU), and when
//! a reading passes the level of the host's alert settings (`codebot-machine-alerts-v1.json`, the store
//! `Stores::machine_alerts`) it sends a `machine-alert` event to the responsible member (else the owner). An alert is
//! sent again after a day, or at once to a new recipient; it clears 5 points under its level; the CPU must stay over
//! its level for 5 readings. `host-admin:set-machine-alerts` saves through [`MachineAlertMonitor::set_alerts`], which
//! drops the active alerts of another recipient or level. The team API of the host subscribes to the events and asks
//! for the [`MachineAlertMonitor::pending`] ones of a member.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use codebot_app_services::AppServices;
use serde_json::{Value, json};

use crate::fail::Outcome;
use crate::handlers::blocking;
use crate::store::Store;

/// `MACHINE_METRICS`.
pub const MACHINE_METRICS: [&str; 3] = ["disk", "memory", "cpu"];
/// `MACHINE_ALERT_EVENT`.
pub const MACHINE_ALERT_EVENT: &str = "machine-alert";
/// `CHECK_INTERVAL_MS`.
const CHECK_INTERVAL: Duration = Duration::from_secs(60);
/// `REPEAT_MS`.
const REPEAT_MS: f64 = 24.0 * 60.0 * 60_000.0;
/// `CLEAR_MARGIN`.
const CLEAR_MARGIN: f64 = 5.0;
/// `CPU_READINGS`.
const CPU_READINGS: u32 = 5;

/// The readings of the machine (`MachineMetricsSampler.read()`: `MachineMetrics`, `diskUsedBytes`, `diskFreeBytes`,
/// `memoryTotalBytes`, `memoryAvailableBytes`, `cpuPercent`, each a number or `null`).
#[async_trait]
pub trait MachineMetrics: Send + Sync {
    async fn read(&self) -> Outcome<Value>;
}

/// A listener of the alerts: the recipient (`null`: nobody) and the `machine-alert` event.
pub type AlertListener = Arc<dyn Fn(Option<&str>, &Value) + Send + Sync>;

/// `machineAlertLevel(settings, metric)`.
pub fn alert_level(settings: &Value, metric: &str) -> f64 {
    let field = match metric {
        "disk" => "diskPercent",
        "memory" => "memoryPercent",
        _ => "cpuPercent",
    };
    settings.get(field).and_then(Value::as_f64).unwrap_or(f64::NAN)
}

fn number(metrics: &Value, field: &str) -> Option<f64> {
    metrics.get(field).and_then(Value::as_f64)
}

/// `machineMetricRatio(metrics, metric)`: the used part (0 to 1), `None` when the reading is missing.
pub fn metric_ratio(metrics: &Value, metric: &str) -> Option<f64> {
    match metric {
        "cpu" => number(metrics, "cpuPercent").map(|percent| percent / 100.0),
        "disk" => {
            let (used, free) = (number(metrics, "diskUsedBytes")?, number(metrics, "diskFreeBytes")?);
            (used + free > 0.0).then(|| (used / (used + free)).clamp(0.0, 1.0))
        }
        _ => {
            let (total, free) = (number(metrics, "memoryTotalBytes")?, number(metrics, "memoryAvailableBytes")?);
            (total > 0.0).then(|| ((total - free) / total).clamp(0.0, 1.0))
        }
    }
}

fn text<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    value.get(field).and_then(Value::as_str)
}

/// `!member.disabled && canAdministerServer(member.role)`.
fn administers(member: &Value) -> bool {
    let disabled = member.get("disabled").is_some_and(|disabled| match disabled {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0 && !number.is_nan()),
        Value::String(text) => !text.is_empty(),
        _ => true,
    });
    !disabled && matches!(text(member, "role"), Some("owner" | "admin"))
}

/// `canBeResponsible(memberId)` over the members of the team: nobody, or an enabled owner or admin.
pub fn can_be_responsible(members: &[Value], member_id: Option<&str>) -> bool {
    member_id.is_none_or(|member_id| members.iter().any(|member| text(member, "id") == Some(member_id) && administers(member)))
}

/// `#recipient(settings)`: the responsible member when that member may administer the server, else the owner.
pub fn recipient(members: &[Value], settings: &Value) -> Option<String> {
    let responsible = text(settings, "responsibleMemberId");
    let chosen = members
        .iter()
        .find(|member| responsible.is_some() && text(member, "id") == responsible && administers(member))
        .or_else(|| members.iter().find(|member| text(member, "role") == Some("owner")));
    chosen.and_then(|member| text(member, "id")).map(str::to_owned)
}

struct ActiveAlert {
    event: Value,
    sent_at: f64,
    recipient: Option<String>,
}

#[derive(Default)]
struct State {
    /// A JS `Map` by metric (insertion order).
    active: Vec<(&'static str, ActiveAlert)>,
    cpu_readings_above: u32,
    listeners: Vec<(u64, AlertListener)>,
}

impl State {
    fn delete(&mut self, metric: &str) {
        self.active.retain(|(known, _)| *known != metric);
    }
}

/// `MachineAlertMonitor`.
pub struct MachineAlertMonitor {
    store: Arc<Store>,
    services: AppServices,
    state: Mutex<State>,
    checking: AtomicBool,
    next_listener: AtomicU64,
    timer: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl MachineAlertMonitor {
    /// The members of the team come from the host (`teamStore.configured ? teamStore.listMembers() : []`).
    pub fn new(store: Arc<Store>, services: AppServices) -> Self {
        Self {
            store,
            services,
            state: Mutex::new(State::default()),
            checking: AtomicBool::new(false),
            next_listener: AtomicU64::new(0),
            timer: Mutex::new(None),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn members(&self) -> Vec<Value> {
        self.services.host().team_members().await
    }

    async fn settings(&self) -> Outcome<Value> {
        let store = Arc::clone(&self.store);
        blocking(move || store.get()).await
    }

    /// `alerts()`: the saved settings.
    pub async fn alerts(&self) -> Outcome<Value> {
        self.settings().await
    }

    /// `canBeResponsible(memberId)`.
    pub async fn can_be_responsible(&self, member_id: Option<&str>) -> bool {
        member_id.is_none() || can_be_responsible(&self.members().await, member_id)
    }

    /// `setAlerts(settings)`: saved, then the active alerts of another recipient or another level are dropped.
    pub async fn set_alerts(&self, settings: Value) -> Outcome<Value> {
        let store = Arc::clone(&self.store);
        let saved = blocking(move || store.set(settings)).await?;
        let recipient = recipient(&self.members().await, &saved);
        self.state().active.retain(|(metric, alert)| {
            alert.recipient == recipient && alert_level(&saved, metric) == alert.event["level"].as_f64().unwrap_or(f64::NAN)
        });
        Ok(saved)
    }

    /// `subscribe(listener)`: the returned id ends it with [`Self::unsubscribe`].
    pub fn subscribe(&self, listener: AlertListener) -> u64 {
        let id = self.next_listener.fetch_add(1, Ordering::Relaxed);
        self.state().listeners.push((id, listener));
        id
    }

    pub fn unsubscribe(&self, id: u64) {
        self.state().listeners.retain(|(known, _)| *known != id);
    }

    /// `pending(memberId)`: the active alerts of the member, when the member is the recipient now.
    pub async fn pending(&self, member_id: &str) -> Vec<Value> {
        let Ok(settings) = self.settings().await else { return Vec::new() };
        if recipient(&self.members().await, &settings).as_deref() != Some(member_id) {
            return Vec::new();
        }
        let state = self.state();
        state.active.iter().filter(|(_, alert)| alert.recipient.as_deref() == Some(member_id)).map(|(_, alert)| alert.event.clone()).collect()
    }

    /// `#evaluate(metrics, now)`.
    pub fn evaluate(&self, metrics: &Value, now: f64, settings: &Value, members: &[Value]) {
        let mut sends: Vec<(Option<String>, Value)> = Vec::new();
        let listeners: Vec<AlertListener>;
        {
            let mut state = self.state();
            for metric in MACHINE_METRICS {
                let Some(ratio) = metric_ratio(metrics, metric) else { continue };
                let percent = (ratio * 100.0).floor();
                let level = alert_level(settings, metric);
                if metric == "cpu" {
                    state.cpu_readings_above = if percent >= level { state.cpu_readings_above + 1 } else { 0 };
                }
                if percent < level - CLEAR_MARGIN {
                    state.delete(metric);
                    continue;
                }
                if percent < level || (metric == "cpu" && state.cpu_readings_above < CPU_READINGS) {
                    continue;
                }
                let to = recipient(members, settings);
                let active = state.active.iter().find(|(known, _)| *known == metric).map(|(_, alert)| alert);
                if active.is_some_and(|active| active.recipient == to && now - active.sent_at < REPEAT_MS) {
                    continue;
                }
                let event = json!({
                    "type": MACHINE_ALERT_EVENT,
                    "alertId": format!("{metric}-{}", now as i64),
                    "metric": metric,
                    "percent": percent as i64,
                    "level": settings.get(match metric { "disk" => "diskPercent", "memory" => "memoryPercent", _ => "cpuPercent" }),
                });
                let alert = ActiveAlert { event: event.clone(), sent_at: now, recipient: to.clone() };
                match state.active.iter_mut().find(|(known, _)| *known == metric) {
                    Some(entry) => entry.1 = alert,
                    None => state.active.push((metric, alert)),
                }
                sends.push((to, event));
            }
            listeners = state.listeners.iter().map(|(_, listener)| Arc::clone(listener)).collect();
        }
        for (to, event) in &sends {
            for listener in &listeners {
                listener(to.as_deref(), event);
            }
        }
    }

    /// `#check()`: one reading at a time; a failed reading is logged.
    pub async fn check(&self, metrics: &dyn MachineMetrics) {
        if self.checking.swap(true, Ordering::AcqRel) {
            return;
        }
        let result = async {
            let reading = metrics.read().await?;
            let settings = self.settings().await?;
            let members = self.members().await;
            self.evaluate(&reading, jiff::Timestamp::now().as_millisecond() as f64, &settings, &members);
            Outcome::Ok(())
        }
        .await;
        if let Err(failure) = result {
            tracing::warn!(target: "machine-alerts", error = %failure.message, "The machine alert check failed.");
        }
        self.checking.store(false, Ordering::Release);
    }

    /// `start()`: a check now, then every minute (on the current tokio runtime).
    pub fn start(self: &Arc<Self>, metrics: Arc<dyn MachineMetrics>) {
        let mut timer = self.timer.lock().unwrap_or_else(PoisonError::into_inner);
        if timer.is_some() {
            return;
        }
        let this = Arc::downgrade(self);
        *timer = Some(tokio::spawn(async move {
            let mut ticks = tokio::time::interval(CHECK_INTERVAL);
            loop {
                ticks.tick().await;
                let Some(monitor) = this.upgrade() else { return };
                monitor.check(metrics.as_ref()).await;
            }
        }));
    }

    /// `close()`: the checks stop and the listeners go.
    pub fn close(&self) {
        if let Some(timer) = self.timer.lock().unwrap_or_else(PoisonError::into_inner).take() {
            timer.abort();
        }
        self.state().listeners.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings;

    fn member(id: &str, role: &str, disabled: bool) -> Value {
        json!({ "id": id, "role": role, "disabled": disabled })
    }

    fn reading(disk: f64, memory: f64, cpu: Option<f64>) -> Value {
        json!({
            "diskUsedBytes": disk, "diskFreeBytes": 100.0 - disk, "diskTotalBytes": 100,
            "memoryTotalBytes": 100, "memoryAvailableBytes": 100.0 - memory, "cpuPercent": cpu,
        })
    }

    #[test]
    fn ratios_levels_and_recipients() {
        assert_eq!(metric_ratio(&reading(91.0, 10.0, None), "disk"), Some(0.91));
        assert_eq!(metric_ratio(&reading(91.0, 10.0, None), "cpu"), None);
        assert_eq!(metric_ratio(&json!({ "memoryTotalBytes": 0, "memoryAvailableBytes": 0 }), "memory"), None);
        let members = [member("o", "owner", false), member("a", "admin", false), member("d", "admin", true), member("m", "member", false)];
        assert!(can_be_responsible(&members, None));
        assert!(can_be_responsible(&members, Some("a")));
        assert!(!can_be_responsible(&members, Some("d")) && !can_be_responsible(&members, Some("m")));
        assert_eq!(recipient(&members, &json!({ "responsibleMemberId": "a" })).as_deref(), Some("a"));
        assert_eq!(recipient(&members, &json!({ "responsibleMemberId": "d" })).as_deref(), Some("o"));
        assert_eq!(recipient(&[], &json!({ "responsibleMemberId": null })), None);
    }

    #[tokio::test]
    async fn alerts_are_sent_repeated_cleared_and_reset() {
        let folder = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(&settings::MACHINE_ALERTS, folder.path()));
        let monitor = MachineAlertMonitor::new(Arc::clone(&store), AppServices::default());
        type Sent = Vec<(Option<String>, Value)>;
        let sent: Arc<Mutex<Sent>> = Arc::default();
        let noted = Arc::clone(&sent);
        monitor.subscribe(Arc::new(move |to, event| noted.lock().unwrap().push((to.map(str::to_owned), event.clone()))));
        let settings = store.get().unwrap();
        let members = [member("o", "owner", false)];
        let disk = alert_level(&settings, "disk");
        monitor.evaluate(&reading(disk, 0.0, Some(100.0)), 1000.0, &settings, &members);
        {
            let sent = sent.lock().unwrap();
            assert_eq!(sent.len(), 1, "the CPU waits for 5 readings: {sent:?}");
            assert_eq!(sent[0].0.as_deref(), Some("o"));
            assert_eq!(sent[0].1["alertId"], "disk-1000");
            assert_eq!(sent[0].1["percent"], json!(disk as i64));
        }
        monitor.evaluate(&reading(disk, 0.0, Some(100.0)), 2000.0, &settings, &members);
        assert_eq!(sent.lock().unwrap().len(), 1, "no repeat within a day");
        for now in 3..6 {
            monitor.evaluate(&reading(disk, 0.0, Some(100.0)), f64::from(now) * 1000.0, &settings, &members);
        }
        assert_eq!(sent.lock().unwrap().last().unwrap().1["metric"], "cpu");
        assert_eq!(monitor.state().active.len(), 2);
        monitor.evaluate(&reading(disk - CLEAR_MARGIN - 1.0, 0.0, Some(100.0)), 6000.0, &settings, &members);
        assert_eq!(monitor.state().active.iter().map(|(metric, _)| *metric).collect::<Vec<_>>(), vec!["cpu"]);
        let mut changed = settings.clone();
        changed["cpuPercent"] = json!(alert_level(&settings, "cpu") as i64 - 1);
        monitor.set_alerts(changed).await.unwrap();
        assert!(monitor.state().active.is_empty(), "a new level drops the alert");
    }
}
