//! Pointer forwarding of the windows that let the pointer through. Electron forwards the mouse moves to a window that
//! ignores the mouse (`setIgnoreMouseEvents(true, { forward: true })`), so its page still sees the pointer arrive and
//! can take the pointer back. macOS gets the moves from NSEvent monitors (`macos.rs`), as Chromium does. Windows uses
//! this gate, ported from `PointerForwardingGate` (src/main/pointer-forwarding-gate.ts): the cursor is polled every
//! 50 ms near a window and up to every 250 ms far from it; while the cursor is inside a window that lets the pointer
//! through, the page gets the cursor every [`FORWARD_POLL_MS`] (the web view of a Tauri window has no input hook).
use std::collections::BTreeMap;

use super::geometry::{Point, Rect};

pub const CURSOR_POLL_MS: u64 = 50;
pub const FAR_CURSOR_POLL_MS: u64 = 250;
pub const FORWARD_POLL_MS: u64 = 16;
const CURSOR_REACH_PX_PER_MS: f64 = 4.0;
const POLLS_TO_STOP: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Gated {
    ignoring: bool,
    forwarding: bool,
    outside: u32,
}

/// What the shell does after one poll.
#[derive(Debug, Clone, PartialEq)]
pub enum Forward {
    /// The cursor is in the window (window coordinates): the page gets a mouse move.
    Move { label: String, x: f64, y: f64 },
    /// The cursor left the window: the page gets the pointer leaving.
    Leave { label: String },
}

/// A window as the gate sees it: its bounds, and whether it is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seen {
    pub bounds: Rect,
    pub visible: bool,
}

#[derive(Debug, Default)]
pub struct PointerGate {
    windows: BTreeMap<String, Gated>,
    last: Option<Point>,
}

impl PointerGate {
    /// `setIgnoring`: the window lets the pointer through (or takes it). Returns the first forward when the cursor is
    /// already inside.
    pub fn set_ignoring(&mut self, label: &str, ignoring: bool, cursor: Point, seen: Option<Seen>) -> Vec<Forward> {
        let entry = self.windows.entry(label.to_owned()).or_default();
        let was_forwarding = entry.forwarding;
        entry.ignoring = ignoring;
        entry.outside = 0;
        entry.forwarding = ignoring && seen.is_some_and(|seen| seen.visible && seen.bounds.contains(cursor));
        match (was_forwarding, entry.forwarding, seen) {
            (false, true, Some(seen)) => vec![moved(label, seen.bounds, cursor)],
            (true, false, _) if ignoring => vec![Forward::Leave { label: label.to_owned() }],
            _ => Vec::new(),
        }
    }

    pub fn forget(&mut self, label: &str) {
        self.windows.remove(label);
    }

    /// Whether any shown window lets the pointer through (the poll runs only then).
    pub fn active(&self, seen: &dyn Fn(&str) -> Option<Seen>) -> bool {
        self.windows.iter().any(|(label, entry)| entry.ignoring && seen(label).is_some_and(|seen| seen.visible))
    }

    /// One poll: the forwards to make and the delay to the next poll (`None`: stop polling).
    pub fn poll(&mut self, cursor: Point, seen: &dyn Fn(&str) -> Option<Seen>) -> (Vec<Forward>, Option<u64>) {
        let moved_since = self.last != Some(cursor);
        self.last = Some(cursor);
        let mut forwards = Vec::new();
        let mut nearest = f64::INFINITY;
        let mut gone = Vec::new();
        for (label, entry) in &mut self.windows {
            let Some(window) = seen(label) else {
                gone.push(label.clone());
                continue;
            };
            if !entry.ignoring {
                continue;
            }
            if window.visible && window.bounds.contains(cursor) {
                entry.outside = 0;
                nearest = 0.0;
                if !entry.forwarding || moved_since {
                    forwards.push(moved(label, window.bounds, cursor));
                }
                entry.forwarding = true;
                continue;
            }
            entry.outside += 1;
            if entry.forwarding && (entry.outside >= POLLS_TO_STOP || !window.visible) {
                entry.forwarding = false;
                forwards.push(Forward::Leave { label: label.clone() });
            }
            if entry.forwarding {
                nearest = 0.0;
            } else if window.visible {
                nearest = nearest.min(window.bounds.distance_to(cursor));
            }
        }
        for label in gone {
            self.windows.remove(&label);
        }
        if !self.active(seen) {
            return (forwards, None);
        }
        let forwarding = self.windows.values().any(|entry| entry.forwarding);
        (forwards, Some(if forwarding { FORWARD_POLL_MS } else { poll_delay(nearest) }))
    }
}

fn moved(label: &str, bounds: Rect, cursor: Point) -> Forward {
    Forward::Move { label: label.to_owned(), x: cursor.x - f64::from(bounds.x), y: cursor.y - f64::from(bounds.y) }
}

/// `pollDelay`: as often as the cursor could reach the nearest window at 4 px per ms, between 50 and 250 ms.
pub fn poll_delay(nearest_px: f64) -> u64 {
    let wait = (nearest_px / CURSOR_REACH_PX_PER_MS).floor();
    if wait.is_nan() || wait >= FAR_CURSOR_POLL_MS as f64 {
        return FAR_CURSOR_POLL_MS;
    }
    (wait as u64).clamp(CURSOR_POLL_MS, FAR_CURSOR_POLL_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn island() -> Seen {
        Seen { bounds: Rect::new(449, 0, 614, 50), visible: true }
    }

    #[test]
    fn the_poll_slows_down_far_from_the_windows() {
        assert_eq!(poll_delay(0.0), 50);
        assert_eq!(poll_delay(400.0), 100);
        assert_eq!(poll_delay(5000.0), 250);
        assert_eq!(poll_delay(f64::INFINITY), 250);
    }

    #[test]
    fn the_page_gets_the_pointer_while_it_is_inside() {
        let mut gate = PointerGate::default();
        let seen = |_: &str| Some(island());
        assert!(gate.set_ignoring("island", true, Point { x: 0.0, y: 500.0 }, Some(island())).is_empty());
        let (forwards, next) = gate.poll(Point { x: 0.0, y: 500.0 }, &seen);
        assert!(forwards.is_empty());
        assert_eq!(next, Some(112), "449 px away: 449 / 4 ms");
        let (forwards, next) = gate.poll(Point { x: 500.0, y: 10.0 }, &seen);
        assert_eq!(forwards, vec![Forward::Move { label: "island".into(), x: 51.0, y: 10.0 }]);
        assert_eq!(next, Some(FORWARD_POLL_MS));
        assert!(gate.poll(Point { x: 500.0, y: 10.0 }, &seen).0.is_empty(), "no move, no event");
        let (forwards, next) = gate.poll(Point { x: 500.0, y: 70.0 }, &seen);
        assert!(forwards.is_empty(), "one poll outside keeps the forwarding");
        assert_eq!(next, Some(FORWARD_POLL_MS));
        let (forwards, _) = gate.poll(Point { x: 500.0, y: 90.0 }, &seen);
        assert_eq!(forwards, vec![Forward::Leave { label: "island".into() }]);
    }

    #[test]
    fn a_window_that_takes_the_pointer_is_not_polled() {
        let mut gate = PointerGate::default();
        let seen = |_: &str| Some(island());
        gate.set_ignoring("island", true, Point::default(), Some(island()));
        assert_eq!(
            gate.set_ignoring("island", true, Point { x: 500.0, y: 10.0 }, Some(island())),
            vec![Forward::Move { label: "island".into(), x: 51.0, y: 10.0 }]
        );
        assert!(gate.set_ignoring("island", false, Point { x: 500.0, y: 10.0 }, Some(island())).is_empty());
        assert_eq!(gate.poll(Point { x: 500.0, y: 10.0 }, &seen), (vec![], None));
        let hidden = |_: &str| Some(Seen { visible: false, ..island() });
        gate.set_ignoring("island", true, Point::default(), Some(island()));
        assert_eq!(gate.poll(Point::default(), &hidden), (vec![], None), "hidden windows stop the poll");
        assert_eq!(gate.poll(Point::default(), &|_| None), (vec![], None));
        assert!(!gate.active(&seen), "closed windows are forgotten");
    }
}
