//! Port of `src/backend/agent/turn-slots.ts`: how many turns may run at once and which waiting lane starts next.
//! Inside `round` every read of a lane (running, waiting, head, the lane list) is made once and kept until the round ends.
use std::cmp::Ordering;
use std::collections::HashMap;

/// The parts of a queue head that decide the order: whether a person sent it, and when it was created (ISO text).
#[derive(Debug, Clone, PartialEq)]
pub struct Head {
    pub person: bool,
    pub created_at: String,
}

pub trait TurnSlotPorts {
    fn limit(&mut self) -> Option<i64>;
    fn lanes(&mut self) -> Vec<String>;
    fn is_running(&mut self, lane: &str) -> bool;
    fn is_waiting(&mut self, lane: &str) -> bool;
    fn head(&mut self, lane: &str) -> Option<Head>;
}

#[derive(Default)]
struct RoundReads {
    lanes: Option<Vec<String>>,
    running: HashMap<String, bool>,
    waiting: HashMap<String, bool>,
    heads: HashMap<String, Option<Head>>,
}

#[derive(Default)]
pub struct TurnSlots {
    round: Option<RoundReads>,
}

/// JS string `<` compares UTF-16 code units.
fn js_lt(a: &str, b: &str) -> bool {
    a.encode_utf16().cmp(b.encode_utf16()) == Ordering::Less
}

fn starts_before(left: &Head, left_lane: &str, right: &Head, right_lane: &str) -> bool {
    if left.person != right.person {
        return left.person;
    }
    if left.created_at != right.created_at {
        return js_lt(&left.created_at, &right.created_at);
    }
    js_lt(left_lane, right_lane)
}

impl TurnSlots {
    pub fn new() -> Self {
        Self::default()
    }

    /// `round(check)`: a nested call joins the running round.
    pub fn round<P: TurnSlotPorts, T>(&mut self, ports: &mut P, check: impl FnOnce(&mut Self, &mut P) -> T) -> T {
        if self.round.is_some() {
            return check(self, ports);
        }
        self.round = Some(RoundReads::default());
        let out = check(self, ports);
        self.round = None;
        out
    }

    pub fn may_start<P: TurnSlotPorts>(&mut self, ports: &mut P, lane: &str) -> bool {
        let Some(limit) = ports.limit() else { return true };
        let lanes = self.lanes(ports);
        let mut running = 0;
        for id in &lanes {
            if self.is_running(ports, id) {
                running += 1;
            }
        }
        let free = limit - running;
        if free <= 0 {
            return false;
        }
        let Some(head) = self.head(ports, lane) else { return true };
        let mut ahead = 0;
        for other in &lanes {
            if other == lane || self.is_running(ports, other) || !self.is_waiting(ports, other) {
                continue;
            }
            if let Some(other_head) = self.head(ports, other) {
                if starts_before(&other_head, other, &head, lane) {
                    ahead += 1;
                }
            }
        }
        ahead < free
    }

    fn lanes<P: TurnSlotPorts>(&mut self, ports: &mut P) -> Vec<String> {
        match &mut self.round {
            None => ports.lanes(),
            Some(r) => r.lanes.get_or_insert_with(|| ports.lanes()).clone(),
        }
    }

    fn is_running<P: TurnSlotPorts>(&mut self, ports: &mut P, lane: &str) -> bool {
        match &mut self.round {
            None => ports.is_running(lane),
            Some(r) => *r.running.entry(lane.to_string()).or_insert_with(|| ports.is_running(lane)),
        }
    }

    fn is_waiting<P: TurnSlotPorts>(&mut self, ports: &mut P, lane: &str) -> bool {
        match &mut self.round {
            None => ports.is_waiting(lane),
            Some(r) => *r.waiting.entry(lane.to_string()).or_insert_with(|| ports.is_waiting(lane)),
        }
    }

    fn head<P: TurnSlotPorts>(&mut self, ports: &mut P, lane: &str) -> Option<Head> {
        match &mut self.round {
            None => ports.head(lane),
            Some(r) => r.heads.entry(lane.to_string()).or_insert_with(|| ports.head(lane)).clone(),
        }
    }
}
