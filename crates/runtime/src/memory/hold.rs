//! `MemoryHold` of `agent/memory-hold.ts`: what the app does when the computer runs low on memory (RAM, not the agent
//! memories of this module). It lets no new turn drain a queue while memory is low, tells each held agent once, frees
//! idle threads and browser tabs, and starts the held agents again when memory is back to normal.
//!
//! The TypeScript runs the sampling as effects on a scope. Here the sampling is a plain call: the host calls
//! [`MemoryHold::sampled`] whenever the memory level changes (the subscription of the TypeScript), or, when there is no
//! memory monitor, [`MemoryHold::retry_tick`] every [`SLOT_RETRY_INTERVAL_MS`].

use std::collections::BTreeSet;

/// `SLOT_RETRY_INTERVAL`.
pub const SLOT_RETRY_INTERVAL_MS: u64 = 5_000;
const LOW_MEMORY_SERVER: &str =
    "This server is low on memory. Your message waits in the queue and starts when memory is free.";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HostMemoryLevel {
    Ok,
    Low,
    Critical,
}

/// `HostMemory`.
pub trait HostMemory {
    fn level(&self) -> HostMemoryLevel;
    /// `reserveTurn()`: the returned function gives the reservation back.
    fn reserve_turn(&mut self) -> Box<dyn FnOnce()>;
    fn turn_limit(&self) -> Option<usize>;
}

/// `chosenTurnLimit()`: a number, `"unlimited"` or nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChosenTurnLimit {
    Count(usize),
    Unlimited,
}

/// `MemoryHoldHooks`. An `Err` is the message of the failure.
pub trait MemoryHoldHooks {
    fn schedule_all(&mut self);
    fn retry_waiting(&mut self);
    fn release_idle_threads(&mut self) -> Result<(), String>;
    fn release_quiet_background_threads(&mut self) -> Result<(), String>;
    fn release_idle_browser_tabs(&mut self);
    fn emit_error(&mut self, code: &str, error: &str, agent_id: Option<&str>);
}

/// What `start()` asks the host to do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Start {
    /// Already started.
    Already,
    /// Call [`MemoryHold::sampled`] on each change of the memory level.
    OnLevelChange,
    /// No memory monitor: call [`MemoryHold::retry_tick`] now and then every [`SLOT_RETRY_INTERVAL_MS`].
    RetryEvery(u64),
}

pub struct MemoryHold<M: HostMemory, H: MemoryHoldHooks> {
    memory: Option<M>,
    chosen_turn_limit: Box<dyn Fn() -> Option<ChosenTurnLimit> + Send>,
    hooks: H,
    told: BTreeSet<String>,
    release_failed: bool,
    releasing: bool,
    critical_released: bool,
    started: bool,
}

impl<M: HostMemory, H: MemoryHoldHooks> MemoryHold<M, H> {
    pub fn new(
        memory: Option<M>,
        chosen_turn_limit: Option<Box<dyn Fn() -> Option<ChosenTurnLimit> + Send>>,
        hooks: H,
    ) -> Self {
        Self {
            memory,
            chosen_turn_limit: chosen_turn_limit.unwrap_or_else(|| Box::new(|| None)),
            hooks,
            told: BTreeSet::new(),
            release_failed: false,
            releasing: false,
            critical_released: false,
            started: false,
        }
    }

    pub fn hooks(&mut self) -> &mut H {
        &mut self.hooks
    }

    /// `start()`.
    pub fn start(&mut self) -> Start {
        if self.started {
            return Start::Already;
        }
        self.started = true;
        if self.memory.is_none() {
            Start::RetryEvery(SLOT_RETRY_INTERVAL_MS)
        } else {
            Start::OnLevelChange
        }
    }

    /// `dispose()`: the host stops its timer or subscription; `start()` works again afterwards.
    pub fn dispose(&mut self) {
        self.started = false;
    }

    /// One tick of the retry timer of a hold without a memory monitor.
    pub fn retry_tick(&mut self) {
        if matches!((self.chosen_turn_limit)(), Some(ChosenTurnLimit::Count(_))) {
            self.hooks.retry_waiting();
        }
    }

    /// `mayDrain(agentId)`.
    pub fn may_drain(&self, _agent_id: &str) -> bool {
        self.memory
            .as_ref()
            .map_or(HostMemoryLevel::Ok, |m| m.level())
            == HostMemoryLevel::Ok
    }

    /// `held(agentId)`: tell the agent's owner once that it waits for memory.
    pub fn held(&mut self, agent_id: &str) {
        if !self.told.insert(agent_id.to_string()) {
            return;
        }
        self.hooks
            .emit_error("host_memory_low", LOW_MEMORY_SERVER, Some(agent_id));
    }

    /// `reserveTurn()`.
    pub fn reserve_turn(&mut self) -> Box<dyn FnOnce()> {
        match self.memory.as_mut() {
            Some(memory) => memory.reserve_turn(),
            None => Box::new(|| {}),
        }
    }

    /// `turnLimit()`.
    pub fn turn_limit(&self) -> Option<usize> {
        match (self.chosen_turn_limit)() {
            Some(ChosenTurnLimit::Unlimited) => None,
            Some(ChosenTurnLimit::Count(n)) => Some(n),
            None => self.memory.as_ref().and_then(|m| m.turn_limit()),
        }
    }

    /// `#sampled()`: the memory level changed.
    pub fn sampled(&mut self) {
        self.hooks.retry_waiting();
        let level = self
            .memory
            .as_ref()
            .map_or(HostMemoryLevel::Ok, |m| m.level());
        if level != HostMemoryLevel::Critical {
            self.critical_released = false;
        }
        let critical = level == HostMemoryLevel::Critical && !self.critical_released;
        if !self.releasing && level != HostMemoryLevel::Ok {
            self.releasing = true;
            // The TypeScript builds the list first (the quiet threads), then adds the idle threads and tabs.
            let mut releases: Vec<&'static str> = vec!["quiet"];
            if critical || !self.told.is_empty() {
                releases.extend(["idle", "tabs"]);
            }
            if critical {
                self.critical_released = true;
            }
            for release in releases {
                let outcome = match release {
                    "quiet" => self.hooks.release_quiet_background_threads(),
                    "idle" => self.hooks.release_idle_threads(),
                    _ => {
                        self.hooks.release_idle_browser_tabs();
                        Ok(())
                    }
                };
                if let Err(error) = outcome {
                    if self.release_failed && !critical {
                        continue;
                    }
                    self.release_failed = true;
                    self.hooks
                        .emit_error("idle_thread_release_failed", &error, None);
                }
            }
            self.releasing = false;
        }
        if level == HostMemoryLevel::Ok {
            self.release_failed = false;
        }
        if level == HostMemoryLevel::Ok && !self.told.is_empty() {
            self.told.clear();
            self.hooks.schedule_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Clone)]
    struct Memory {
        level: Rc<RefCell<HostMemoryLevel>>,
        limit: Option<usize>,
    }

    impl HostMemory for Memory {
        fn level(&self) -> HostMemoryLevel {
            *self.level.borrow()
        }
        fn reserve_turn(&mut self) -> Box<dyn FnOnce()> {
            Box::new(|| {})
        }
        fn turn_limit(&self) -> Option<usize> {
            self.limit
        }
    }

    #[derive(Default)]
    struct Hooks {
        calls: Rc<RefCell<Vec<String>>>,
        fail: bool,
    }

    impl MemoryHoldHooks for Hooks {
        fn schedule_all(&mut self) {
            self.calls.borrow_mut().push("scheduleAll".into());
        }
        fn retry_waiting(&mut self) {
            self.calls.borrow_mut().push("retryWaiting".into());
        }
        fn release_idle_threads(&mut self) -> Result<(), String> {
            self.calls.borrow_mut().push("idleThreads".into());
            if self.fail {
                Err("boom".into())
            } else {
                Ok(())
            }
        }
        fn release_quiet_background_threads(&mut self) -> Result<(), String> {
            self.calls.borrow_mut().push("quietThreads".into());
            if self.fail {
                Err("boom".into())
            } else {
                Ok(())
            }
        }
        fn release_idle_browser_tabs(&mut self) {
            self.calls.borrow_mut().push("browserTabs".into());
        }
        fn emit_error(&mut self, code: &str, error: &str, agent_id: Option<&str>) {
            self.calls
                .borrow_mut()
                .push(format!("error {code} {error} {}", agent_id.unwrap_or("-")));
        }
    }

    fn hold(
        level: HostMemoryLevel,
        fail: bool,
    ) -> (
        MemoryHold<Memory, Hooks>,
        Rc<RefCell<HostMemoryLevel>>,
        Rc<RefCell<Vec<String>>>,
    ) {
        let level = Rc::new(RefCell::new(level));
        let calls = Rc::new(RefCell::new(Vec::new()));
        let memory = Memory {
            level: level.clone(),
            limit: Some(3),
        };
        (
            MemoryHold::new(
                Some(memory),
                None,
                Hooks {
                    calls: calls.clone(),
                    fail,
                },
            ),
            level,
            calls,
        )
    }

    #[test]
    fn held_agent_is_told_once_and_started_again_when_memory_is_back() {
        let (mut hold, level, calls) = hold(HostMemoryLevel::Low, false);
        assert!(!hold.may_drain("a"));
        hold.held("a");
        hold.held("a");
        assert_eq!(calls.borrow().len(), 1);
        hold.sampled();
        assert_eq!(
            calls.borrow()[1..],
            ["retryWaiting", "quietThreads", "idleThreads", "browserTabs"]
        );
        calls.borrow_mut().clear();
        *level.borrow_mut() = HostMemoryLevel::Ok;
        hold.sampled();
        assert_eq!(*calls.borrow(), ["retryWaiting", "scheduleAll"]);
        assert!(hold.may_drain("a"));
        hold.held("a");
        assert_eq!(
            calls.borrow().len(),
            3,
            "told again after the memory was back"
        );
    }

    #[test]
    fn critical_releases_everything_once() {
        let (mut hold, level, calls) = hold(HostMemoryLevel::Critical, false);
        hold.sampled();
        assert_eq!(
            *calls.borrow(),
            ["retryWaiting", "quietThreads", "idleThreads", "browserTabs"]
        );
        calls.borrow_mut().clear();
        hold.sampled();
        assert_eq!(
            *calls.borrow(),
            ["retryWaiting", "quietThreads"],
            "critical releases the idle ones once"
        );
        *level.borrow_mut() = HostMemoryLevel::Low;
        calls.borrow_mut().clear();
        hold.sampled();
        *level.borrow_mut() = HostMemoryLevel::Critical;
        calls.borrow_mut().clear();
        hold.sampled();
        assert_eq!(calls.borrow().len(), 4);
    }

    #[test]
    fn a_failed_release_is_reported_once_unless_critical() {
        let (mut hold, level, calls) = hold(HostMemoryLevel::Low, true);
        hold.sampled();
        hold.sampled();
        let errors = calls
            .borrow()
            .iter()
            .filter(|c| c.starts_with("error"))
            .count();
        assert_eq!(errors, 1);
        *level.borrow_mut() = HostMemoryLevel::Critical;
        calls.borrow_mut().clear();
        hold.sampled();
        let errors = calls
            .borrow()
            .iter()
            .filter(|c| c.starts_with("error"))
            .count();
        assert_eq!(errors, 2, "critical reports each failed release");
        assert_eq!(
            calls
                .borrow()
                .iter()
                .filter(|c| *c == "browserTabs")
                .count(),
            1
        );
    }

    #[test]
    fn turn_limit_prefers_the_choice_and_without_a_monitor_the_hold_retries() {
        let (mut hold, _, _) = hold(HostMemoryLevel::Ok, false);
        assert_eq!(hold.turn_limit(), Some(3));
        assert_eq!(hold.start(), Start::OnLevelChange);
        assert_eq!(hold.start(), Start::Already);
        hold.dispose();
        assert_eq!(hold.start(), Start::OnLevelChange);
        let calls = Rc::new(RefCell::new(Vec::new()));
        let chosen: Box<dyn Fn() -> Option<ChosenTurnLimit> + Send> =
            Box::new(|| Some(ChosenTurnLimit::Count(2)));
        let mut bare: MemoryHold<Memory, Hooks> = MemoryHold::new(
            None,
            Some(chosen),
            Hooks {
                calls: calls.clone(),
                fail: false,
            },
        );
        assert_eq!(bare.start(), Start::RetryEvery(5_000));
        assert_eq!(bare.turn_limit(), Some(2));
        assert!(bare.may_drain("a"));
        bare.retry_tick();
        assert_eq!(*calls.borrow(), ["retryWaiting"]);
    }
}
