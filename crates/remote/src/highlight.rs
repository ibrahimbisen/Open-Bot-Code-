//! The window the Computer Use highlight frames (`src/main/computer-use-target-window.ts`) and its placement on one
//! display (`#place`, `cursorIn`, `inDisplay` of `computer-use-highlight-window.ts`). Window-free: the shell draws.
//!
//! The driver's `list_windows` and `sessions` answers are read as the TypeScript reads them: the live session of an
//! agent (not the CLI's, not the highlight's own reads) idle for at most 60 s, then the window of the last agent
//! action, else the held window while the agent is idle for more than 2 s, else the front window; windows of this
//! app, of the driver's own overlay, off screen, on another Space or smaller than 120 points are not targets. The
//! parts of the target that windows in front of it cover are kept as non-overlapping rectangles.
use crate::daemon::SESSION_ID;
use crate::tap::{ObservedAction, ObservedPointer};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashSet;

const MINIMUM_TARGET_SIZE: f64 = 120.0;
const DRIVER_OVERLAY_APP: &str = "cua-driver";
const LIVE_SESSION_IDLE_SECONDS: f64 = 60.0;
const AGENT_ACTION_SECONDS: f64 = 2.0;
/// `COMPUTER_USE_ACTION_MAX_AGE_MS`: the last action this recent picks the window.
pub const ACTION_MAX_AGE_MS: f64 = 60_000.0;
/// `COMPUTER_USE_CURSOR_MAX_AGE_MS`: the agent cursor of a pointer this recent.
pub const CURSOR_MAX_AGE_MS: f64 = 15_000.0;
/// `DEFAULT_CORNER_RADIUS`.
pub const CORNER_RADIUS: f64 = 12.0;

/// `HIGHLIGHT_OWNER_SHORT_ID`: the last 8 characters of the highlight's daemon session id.
pub fn highlight_owner_short_id() -> &'static str {
    &SESSION_ID[SESSION_ID.len() - 8..]
}

/// An Electron `Rectangle` (points).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self { x, y, width, height }
    }
}

/// An Electron `Point`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq)]
struct DriverWindow {
    window_id: f64,
    pid: f64,
    app_name: String,
    title: String,
    bounds: Rect,
    z_index: f64,
    on_screen: bool,
    on_current_space: bool,
}

/// `ComputerUseHighlightTarget`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub window_id: f64,
    pub title: String,
    pub bounds: Rect,
    pub covered: Vec<Rect>,
}

/// `LiveSession`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveSession {
    pub idle_seconds: f64,
}

/// `liveSession(payload, maxIdleSeconds)`: the least idle active agent session.
pub fn live_session(payload: &Value, max_idle_seconds: f64) -> Option<LiveSession> {
    let limit = max_idle_seconds.min(LIVE_SESSION_IDLE_SECONDS);
    let sessions = payload.as_object()?.get("sessions")?.as_array()?;
    let mut busiest: Option<LiveSession> = None;
    for entry in sessions {
        let Some(entry) = entry.as_object() else { continue };
        if entry.get("client_kind") == Some(&json!("cli"))
            || entry.get("owner_short_id").and_then(Value::as_str) == Some(highlight_owner_short_id())
        {
            continue;
        }
        if entry.get("state") != Some(&json!("active")) {
            continue;
        }
        let idle_seconds = entry.get("idle_seconds").and_then(Value::as_f64).unwrap_or(0.0);
        if idle_seconds > limit {
            continue;
        }
        if busiest.is_none_or(|busiest| idle_seconds < busiest.idle_seconds) {
            busiest = Some(LiveSession { idle_seconds });
        }
    }
    busiest
}

/// `TargetChoice`.
pub struct TargetChoice<'a> {
    pub windows: &'a Value,
    pub session: Option<LiveSession>,
    pub action: Option<&'a ObservedAction>,
    pub own_pid: f64,
    pub own_covering_window_ids: &'a HashSet<u64>,
    pub previous: Option<&'a Target>,
    /// `toDesktop` (Windows: `screen.screenToDipRect`); `None` keeps the driver's bounds.
    pub to_desktop: Option<&'a dyn Fn(Rect) -> Rect>,
}

/// `pointerOnDesktop(pointer, windows)`: a pointer in a window's screenshot, on the desktop.
pub fn pointer_on_desktop(pointer: &ObservedPointer, windows: &Value) -> Option<Point> {
    let (Some(window_id), Some(screenshot_width)) = (pointer.window_id, pointer.screenshot_width) else {
        return Some(Point { x: pointer.x, y: pointer.y });
    };
    let window = read_windows(windows).into_iter().find(|entry| entry.window_id == window_id)?;
    let scale = window.bounds.width / screenshot_width;
    Some(Point { x: window.bounds.x + pointer.x * scale, y: window.bounds.y + pointer.y * scale })
}

/// `chooseTarget(choice)`.
pub fn choose_target(choice: &TargetChoice<'_>) -> Option<Target> {
    let session = choice.session?;
    let visible = visible_windows(choice.windows, choice.own_pid, choice.own_covering_window_ids, choice.to_desktop);
    let candidates = workable_windows(&visible, choice.own_pid);
    if let Some(acted) = acted_window(&candidates, choice.action) {
        return Some(as_target(acted, &visible));
    }
    if choice.action.is_some() {
        return None;
    }
    let held =
        choice.previous.and_then(|previous| candidates.iter().find(|window| window.window_id == previous.window_id));
    if let Some(held) = held
        && session.idle_seconds > AGENT_ACTION_SECONDS
    {
        return Some(as_target(held, &visible));
    }
    match front_window(candidates.iter()) {
        Some(front) => Some(as_target(front, &visible)),
        None => held.map(|held| as_target(held, &visible)),
    }
}

fn acted_window<'a>(candidates: &'a [DriverWindow], action: Option<&ObservedAction>) -> Option<&'a DriverWindow> {
    let action = action?;
    if let Some(exact) = candidates.iter().find(|window| Some(window.window_id) == action.window_id) {
        return Some(exact);
    }
    let pid = action.pid?;
    front_window(candidates.iter().filter(|window| window.pid == pid))
}

fn as_target(window: &DriverWindow, visible: &[DriverWindow]) -> Target {
    Target {
        window_id: window.window_id,
        title: if window.title.is_empty() { window.app_name.clone() } else { window.title.clone() },
        bounds: window.bounds,
        covered: covered_areas(window, visible),
    }
}

fn covered_areas(window: &DriverWindow, visible: &[DriverWindow]) -> Vec<Rect> {
    let covers: Vec<Rect> = visible
        .iter()
        .filter(|other| other.window_id != window.window_id && other.z_index > window.z_index)
        .filter_map(|other| intersection(other.bounds, window.bounds))
        .collect();
    without_overlap(&covers)
}

fn intersection(left: Rect, right: Rect) -> Option<Rect> {
    let x = left.x.max(right.x);
    let y = left.y.max(right.y);
    let width = (left.x + left.width).min(right.x + right.width) - x;
    let height = (left.y + left.height).min(right.y + right.height) - y;
    (width > 0.0 && height > 0.0).then_some(Rect { x, y, width, height })
}

/// `withoutOverlap`: the union of the rectangles as columns between their vertical edges, merged runs per column.
fn without_overlap(rectangles: &[Rect]) -> Vec<Rect> {
    if rectangles.len() < 2 {
        return rectangles.to_vec();
    }
    let mut edges: Vec<f64> =
        rectangles.iter().flat_map(|rectangle| [rectangle.x, rectangle.x + rectangle.width]).collect();
    edges.sort_by(f64::total_cmp);
    edges.dedup();
    let mut parts = Vec::new();
    for pair in edges.windows(2) {
        let (left, right) = (pair[0], pair[1]);
        if right <= left {
            continue;
        }
        let mut spans: Vec<(f64, f64)> = rectangles
            .iter()
            .filter(|rectangle| rectangle.x <= left && rectangle.x + rectangle.width >= right)
            .map(|rectangle| (rectangle.y, rectangle.y + rectangle.height))
            .collect();
        // A stable sort by top, as `Array.prototype.sort`.
        spans.sort_by(|one, other| one.0.total_cmp(&other.0));
        let mut open: Option<(f64, f64)> = None;
        for (top, bottom) in spans {
            if let Some(current) = open.as_mut()
                && top <= current.1
            {
                current.1 = current.1.max(bottom);
                continue;
            }
            if let Some((open_top, open_bottom)) = open {
                parts.push(Rect { x: left, y: open_top, width: right - left, height: open_bottom - open_top });
            }
            open = Some((top, bottom));
        }
        if let Some((open_top, open_bottom)) = open {
            parts.push(Rect { x: left, y: open_top, width: right - left, height: open_bottom - open_top });
        }
    }
    parts
}

/// `frontWindow`: the highest z-index (the first one on a tie).
fn front_window<'a>(candidates: impl Iterator<Item = &'a DriverWindow>) -> Option<&'a DriverWindow> {
    let mut best: Option<&DriverWindow> = None;
    for window in candidates {
        if best.is_none_or(|best| window.z_index > best.z_index) {
            best = Some(window);
        }
    }
    best
}

fn visible_windows(
    payload: &Value,
    own_pid: f64,
    own_covering_window_ids: &HashSet<u64>,
    to_desktop: Option<&dyn Fn(Rect) -> Rect>,
) -> Vec<DriverWindow> {
    read_windows(payload)
        .into_iter()
        .filter(|window| {
            (window.pid != own_pid || own_covering_window_ids.contains(&(window.window_id as u64)))
                && window.app_name != DRIVER_OVERLAY_APP
                && window.on_screen
        })
        .map(|window| match to_desktop {
            Some(to_desktop) => DriverWindow { bounds: to_desktop(window.bounds), ..window },
            None => window,
        })
        .collect()
}

fn workable_windows(visible: &[DriverWindow], own_pid: f64) -> Vec<DriverWindow> {
    visible
        .iter()
        .filter(|window| {
            window.pid != own_pid
                && window.on_current_space
                && window.bounds.width >= MINIMUM_TARGET_SIZE
                && window.bounds.height >= MINIMUM_TARGET_SIZE
        })
        .cloned()
        .collect()
}

fn read_windows(payload: &Value) -> Vec<DriverWindow> {
    let Some(entries) = payload.as_object().and_then(|payload| payload.get("windows")).and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut windows = Vec::new();
    for entry in entries {
        let Some(entry) = entry.as_object() else { continue };
        let number = |key: &str| entry.get(key).and_then(Value::as_f64);
        let (Some(bounds), Some(window_id), Some(pid), Some(z_index)) =
            (entry.get("bounds").and_then(read_bounds), number("window_id"), number("pid"), number("z_index"))
        else {
            continue;
        };
        let text = |key: &str| entry.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
        windows.push(DriverWindow {
            window_id,
            pid,
            app_name: text("app_name"),
            title: text("title"),
            bounds,
            z_index,
            on_screen: entry.get("is_on_screen") != Some(&Value::Bool(false)),
            on_current_space: entry.get("on_current_space") != Some(&Value::Bool(false)),
        });
    }
    windows
}

fn read_bounds(value: &Value) -> Option<Rect> {
    let record = value.as_object()?;
    let number = |key: &str| record.get(key).and_then(Value::as_f64);
    let (x, y, width, height) = (number("x")?, number("y")?, number("width")?, number("height")?);
    Some(Rect { x: js_round(x), y: js_round(y), width: js_round(width), height: js_round(height) })
}

/// `Math.round`: halves go up.
fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// `ComputerUseHighlightPlacement` of `target` for the overlay of the display at `display` (`#place`).
pub fn placement(target: &Target, display: Rect, pointer: Option<Point>, corner_radius: f64) -> Value {
    json!({
        "x": target.bounds.x - display.x,
        "y": target.bounds.y - display.y,
        "width": target.bounds.width,
        "height": target.bounds.height,
        "cornerRadius": corner_radius,
        "windowTitle": target.title,
        "cursor": cursor_in(pointer, display),
        "covered": target.covered.iter().map(|area| in_display(*area, display)).collect::<Vec<_>>(),
    })
}

/// `cursorIn`: the pointer in the display's space, when on it (edges included).
fn cursor_in(point: Option<Point>, display: Rect) -> Option<Point> {
    let point = point?;
    let (x, y) = (point.x - display.x, point.y - display.y);
    (x >= 0.0 && y >= 0.0 && x <= display.width && y <= display.height).then_some(Point { x, y })
}

/// `inDisplay`.
fn in_display(area: Rect, display: Rect) -> Rect {
    Rect { x: area.x - display.x, y: area.y - display.y, width: area.width, height: area.height }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: f64, pid: f64, z: f64, bounds: [f64; 4]) -> Value {
        json!({ "window_id": id, "pid": pid, "app_name": format!("App {pid}"), "title": format!("W{id}"),
                "bounds": { "x": bounds[0], "y": bounds[1], "width": bounds[2], "height": bounds[3] }, "z_index": z })
    }

    fn action(pid: Option<f64>, window_id: Option<f64>) -> ObservedAction {
        ObservedAction { tool: "click".into(), pid, window_id, at: 0.0 }
    }

    fn choose(
        windows: &Value,
        idle: f64,
        action: Option<&ObservedAction>,
        previous: Option<&Target>,
    ) -> Option<Target> {
        let own = HashSet::new();
        choose_target(&TargetChoice {
            windows,
            session: Some(LiveSession { idle_seconds: idle }),
            action,
            own_pid: 1.0,
            own_covering_window_ids: &own,
            previous,
            to_desktop: None,
        })
    }

    #[test]
    fn owner_short_id_is_the_last_eight_characters() {
        assert_eq!(highlight_owner_short_id(), "ighlight");
    }

    #[test]
    fn live_session_takes_the_least_idle_agent_session() {
        let payload = json!({ "sessions": [
            { "state": "active", "idle_seconds": 9 },
            { "state": "active", "idle_seconds": 3, "client_kind": "cli" },
            { "state": "active", "idle_seconds": 1, "owner_short_id": "ighlight" },
            { "state": "closed", "idle_seconds": 0 },
            { "state": "active", "idle_seconds": 4 },
            "not a record",
        ]});
        assert_eq!(live_session(&payload, 60.0), Some(LiveSession { idle_seconds: 4.0 }));
        assert_eq!(live_session(&payload, 3.5), None, "the turn's age caps the idle time");
        assert_eq!(
            live_session(&json!({ "sessions": [{ "state": "active" }] }), 60.0),
            Some(LiveSession { idle_seconds: 0.0 })
        );
        assert_eq!(live_session(&json!({ "sessions": [{ "state": "active", "idle_seconds": 61 }] }), 600.0), None);
        assert_eq!(live_session(&json!({}), 60.0), None);
        assert_eq!(live_session(&json!([]), 60.0), None);
    }

    #[test]
    fn acted_window_wins_then_held_then_front() {
        let windows = json!({ "windows": [
            window(10.0, 2.0, 1.0, [0.0, 0.0, 400.0, 300.0]),
            window(11.0, 3.0, 5.0, [100.0, 100.0, 400.0, 300.0]),
            window(12.0, 3.0, 2.0, [600.0, 0.0, 400.0, 300.0]),
        ]});
        assert_eq!(choose(&windows, 0.0, None, None).unwrap().window_id, 11.0, "front window");
        let exact = action(Some(9.0), Some(10.0));
        assert_eq!(choose(&windows, 0.0, Some(&exact), None).unwrap().window_id, 10.0);
        let by_pid = action(Some(3.0), Some(99.0));
        assert_eq!(choose(&windows, 0.0, Some(&by_pid), None).unwrap().window_id, 11.0, "front window of the pid");
        let elsewhere = action(Some(8.0), Some(99.0));
        assert_eq!(choose(&windows, 0.0, Some(&elsewhere), None), None, "an action elsewhere hides the highlight");
        let no_pid = action(None, Some(99.0));
        assert_eq!(choose(&windows, 0.0, Some(&no_pid), None), None);
        let held = choose(&windows, 0.0, Some(&exact), None).unwrap();
        assert_eq!(choose(&windows, 2.5, None, Some(&held)).unwrap().window_id, 10.0, "held while idle > 2 s");
        assert_eq!(choose(&windows, 2.0, None, Some(&held)).unwrap().window_id, 11.0, "front while busy");
    }

    #[test]
    fn filters_own_small_off_screen_other_space_and_overlay_windows() {
        let mut own = window(20.0, 1.0, 9.0, [0.0, 0.0, 500.0, 500.0]);
        own["title"] = json!("Own");
        let mut overlay = window(21.0, 5.0, 8.0, [0.0, 0.0, 500.0, 500.0]);
        overlay["app_name"] = json!("cua-driver");
        let mut hidden = window(22.0, 5.0, 7.0, [0.0, 0.0, 500.0, 500.0]);
        hidden["is_on_screen"] = json!(false);
        let mut away = window(23.0, 5.0, 6.0, [0.0, 0.0, 500.0, 500.0]);
        away["on_current_space"] = json!(false);
        let small = window(24.0, 5.0, 5.0, [0.0, 0.0, 119.0, 500.0]);
        let target = window(25.0, 5.0, 1.0, [0.0, 0.0, 120.0, 120.4]);
        let windows = json!({ "windows": [own, overlay, hidden, away, small, target, { "window_id": 1 }] });
        let chosen = choose(&windows, 0.0, None, None).unwrap();
        assert_eq!(chosen.window_id, 25.0);
        // Covered by the window on another Space (visible) and the small one, not by its own app's or the overlay.
        // `withoutOverlap` cuts columns at the vertical edges (TS keeps the columns apart): 0..119 and 119..120.
        assert_eq!(chosen.covered, vec![Rect::new(0.0, 0.0, 119.0, 120.0), Rect::new(119.0, 0.0, 1.0, 120.0)]);
        assert_eq!(
            choose_target(&TargetChoice {
                windows: &windows,
                session: None,
                action: None,
                own_pid: 1.0,
                own_covering_window_ids: &HashSet::new(),
                previous: None,
                to_desktop: None,
            }),
            None,
            "no live session"
        );
        // This app's covering windows (the help window) count as covers.
        let own_ids = HashSet::from([20]);
        let covered = choose_target(&TargetChoice {
            windows: &windows,
            session: Some(LiveSession { idle_seconds: 0.0 }),
            action: None,
            own_pid: 1.0,
            own_covering_window_ids: &own_ids,
            previous: None,
            to_desktop: None,
        })
        .unwrap();
        assert_eq!((covered.window_id, covered.covered.len()), (25.0, 2));
    }

    #[test]
    fn title_falls_back_to_the_app_and_bounds_round() {
        let mut entry = window(30.0, 5.0, 1.0, [10.4, 10.5, 200.49, 200.5]);
        entry["title"] = json!("");
        let target = choose(&json!({ "windows": [entry] }), 0.0, None, None).unwrap();
        assert_eq!(target.title, "App 5");
        assert_eq!(target.bounds, Rect::new(10.0, 11.0, 200.0, 201.0));
    }

    #[test]
    fn covered_areas_do_not_overlap() {
        let windows = json!({ "windows": [
            window(1.0, 5.0, 1.0, [0.0, 0.0, 1000.0, 1000.0]),
            window(2.0, 6.0, 2.0, [100.0, 100.0, 300.0, 300.0]),
            window(3.0, 7.0, 3.0, [200.0, 200.0, 300.0, 300.0]),
            window(4.0, 8.0, 0.0, [0.0, 0.0, 50.0, 50.0]),
        ]});
        let action = action(Some(5.0), Some(1.0));
        let target = choose(&windows, 0.0, Some(&action), None).unwrap();
        assert_eq!(
            target.covered,
            vec![
                Rect::new(100.0, 100.0, 100.0, 300.0),
                Rect::new(200.0, 100.0, 200.0, 400.0),
                Rect::new(400.0, 200.0, 100.0, 300.0),
            ]
        );
        let split = without_overlap(&[Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(0.0, 20.0, 10.0, 10.0)]);
        assert_eq!(split, vec![Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(0.0, 20.0, 10.0, 10.0)]);
    }

    #[test]
    fn pointer_on_desktop_scales_screenshot_points() {
        let windows = json!({ "windows": [window(7.0, 5.0, 1.0, [100.0, 50.0, 800.0, 600.0])] });
        let pointer = |window_id, width| ObservedPointer {
            tool: "click".into(),
            window_id,
            screenshot_width: width,
            x: 40.0,
            y: 30.0,
            at: 0.0,
        };
        assert_eq!(pointer_on_desktop(&pointer(None, Some(1600.0)), &windows), Some(Point { x: 40.0, y: 30.0 }));
        assert_eq!(pointer_on_desktop(&pointer(Some(7.0), None), &windows), Some(Point { x: 40.0, y: 30.0 }));
        assert_eq!(pointer_on_desktop(&pointer(Some(7.0), Some(1600.0)), &windows), Some(Point { x: 120.0, y: 65.0 }));
        assert_eq!(pointer_on_desktop(&pointer(Some(8.0), Some(1600.0)), &windows), None);
    }

    #[test]
    fn placement_is_in_the_display_space() {
        let target = Target {
            window_id: 1.0,
            title: "Notes".into(),
            bounds: Rect::new(1600.0, 100.0, 400.0, 300.0),
            covered: vec![Rect::new(1700.0, 150.0, 50.0, 50.0)],
        };
        let display = Rect::new(1512.0, -200.0, 1920.0, 1080.0);
        let placed = placement(&target, display, Some(Point { x: 1512.0, y: 880.0 }), CORNER_RADIUS);
        assert_eq!(
            placed,
            json!({ "x": 88.0, "y": 300.0, "width": 400.0, "height": 300.0, "cornerRadius": 12.0,
            "windowTitle": "Notes", "cursor": { "x": 0.0, "y": 1080.0 },
            "covered": [{ "x": 188.0, "y": 350.0, "width": 50.0, "height": 50.0 }] })
        );
        let off = placement(&target, display, Some(Point { x: 1511.0, y: 0.0 }), CORNER_RADIUS);
        assert_eq!(off["cursor"], Value::Null);
        assert_eq!(placement(&target, display, None, CORNER_RADIUS)["cursor"], Value::Null);
    }
}
