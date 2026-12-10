//! The browser dock overlay: `src/main/browser-dock-overlay.ts`, its IPC group
//! (`src/main/ipc/browser-dock-handlers.ts`) and the input checks of `packages/contracts/src/ipc-browser-dock.ts`.
//!
//! In Electron a browser tab of the app's own Chromium is a native page (a `WebContentsView`) over the main window, so
//! the message dock of the browser floats above it in a view of its own. The view is laid out from the page bounds and
//! the frame its page reports. The main renderer shows its inline dock while that view is not shown
//! (`browser-dock:shown`). For a tab that the Rust browser hosts, Electron has no native page (`setPage(null)`): the
//! view never shows and the inline dock is the dock. The Tauri browser is always such a pane of the main renderer.
//! The shell keeps Electron's state and answers: the presentation, the sender rules, the frames with their height
//! steps and late shrink, the layout and the shown event. It opens no overlay view: Electron opens a hidden one on the
//! first presentation, and without a native page it can never show. A native page would call [`BrowserDock::set_page`]
//! and attach a view.
use serde_json::{Value, json};

use super::checks::{
    AGENT_DESCRIPTION, AGENT_NAME, AGENT_TITLE, AGENTS, ATTACHMENTS, AVATAR_URL, Field, IDENTIFIER, MESSAGE_TEXT,
    PROMPT_QUESTIONS, SAFE_INTEGER, approval, attachment, avatar_hue, boolean, bounded, identifier, integer_in_range,
    list, nullable, nullable_bounded, number, one_of, optional, optional_boolean, prompt_question, provider_ref, record,
    request_id, string, takeover,
};
use super::contract::prompt_answers;
use super::geometry::{Rect, js_round};
use super::host::{Host, Timer};

pub const INITIAL_HEIGHT: f64 = 160.0;
pub const SHRINK_DELAY_MS: u64 = 500;
pub const HEIGHT_STEP: f64 = 8.0;
/// `BROWSER_DOCK_OVERLAY_WIDTH`.
pub const OVERLAY_WIDTH: f64 = 688.0;

/// `BROWSER_DOCK_LIMITS`.
pub const SKILLS_LIMIT: usize = 500;
pub const SKILL_TEXT_LIMIT: usize = 4_096;
pub const DELIVERIES_LIMIT: usize = 200;
pub const GLASS_LIMIT: usize = 16;
pub const FRAME_SIZE_LIMIT: f64 = 16_384.0;
pub const BLUR_LIMIT: f64 = 64.0;
pub const LABEL_LIMIT: usize = 600;

/// The `INPUT_LIMITS` that only these checks use.
const MCP_SERVERS: usize = 100;
const MCP_SERVER_NAME: usize = 80;
const MCP_COMMAND: usize = 4_096;
const MCP_ARGS: usize = 64;
const MCP_ARG_VALUE: usize = 4_096;
const MCP_URL: usize = 2_048;
const ROUTINE_NAME: usize = 80;
const BROWSER_URL: usize = 8_192;
const SHORT_TEXT: usize = 160;

const QUEUE_DELIVERY_STATUSES: [&str; 7] =
    ["queued", "starting", "running", "completed", "failed", "interrupted", "cancelled"];
const QUEUE_STEER_FALLBACKS: [&str; 2] = ["provider-unsupported", "steer-failed"];
const QUEUE_HOLD_REASONS: [&str; 3] = ["channel-task", "provider-restart", "sign-in"];
const SKILL_STATES: [&str; 4] = ["installed", "update-available", "modified", "needs-repair"];
const SKILL_ORIGINS: [&str; 4] = ["marketplace", "managed", "local", "workspace"];
const MCP_TRANSPORTS: [&str; 2] = ["stdio", "http"];
const SEND_SHORTCUTS: [&str; 3] = ["enter", "meta-enter", "ctrl-enter"];

/// The events of the group.
pub const PRESENTATION_EVENT: &str = "browser-dock:presentation";
pub const ACTION_EVENT: &str = "browser-dock:action";
pub const SHOWN_EVENT: &str = "browser-dock:shown";

pub const MAIN_RENDERER: &str = "main renderer";
pub const OVERLAY_RENDERER: &str = "browser dock overlay";
pub const PRESENTATION_INVALID: &str = "Browser dock presentation is invalid.";
pub const ACTION_INVALID: &str = "Browser dock action is invalid.";
pub const FRAME_INVALID: &str = "Browser dock frame is invalid.";

/// `requireBrowserDockSender`.
pub fn rejected(name: &str) -> String {
    format!("Rejected browser dock IPC request outside the {name}.")
}

/// `BrowserDockGlass`: a glass shape of the dock page, in page pixels from the bottom centre of the anchor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glass {
    pub left: f64,
    pub bottom: f64,
    pub width: f64,
    pub height: f64,
    pub radius: f64,
    pub blur: f64,
}

/// `BrowserDockFrame` (after [`parse_frame`]); `anchor` is the anchor width.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub seq: u64,
    pub height: f64,
    pub glass: Vec<Glass>,
    pub anchor: Option<f64>,
}

/// `BrowserMainPage`: where the native page is in the main window, and its zoom.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Page {
    pub bounds: Rect,
    pub zoom_factor: f64,
}

/// A glass view of Electron (a blur behind the dock). The shell lays them out but draws none: no view shows here.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, PartialEq)]
pub struct GlassShape {
    pub bounds: Rect,
    pub radius: f64,
    pub blur: f64,
}

/// `BrowserDockLayout`.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub overlay: Rect,
    #[cfg_attr(not(test), allow(dead_code))]
    pub glass: Vec<GlassShape>,
}

/// `browserDockLayout`: the overlay at the bottom centre of the page, `anchor` wide (688 by default) and `height` high
/// at the page zoom, both at most the page size; the glass shapes clipped to it.
pub fn layout(page: &Page, height: f64, glass: &[Glass], anchor: Option<f64>) -> Layout {
    let zoom = if page.zoom_factor > 0.0 { page.zoom_factor } else { 1.0 };
    let bounds = page.bounds;
    let wanted = js_round(anchor.unwrap_or(OVERLAY_WIDTH) * zoom);
    let width = wanted.min(f64::from(bounds.width));
    let overlay_height = js_round(height * zoom).min(f64::from(bounds.height));
    let x = f64::from(bounds.x) + js_round((f64::from(bounds.width) - width) / 2.0);
    let y = f64::from(bounds.y) + f64::from(bounds.height) - overlay_height;
    let bottom = y + overlay_height;
    let origin = x + (width - wanted) / 2.0;
    let mut shapes = Vec::new();
    for shape in glass {
        let left = x.max(js_round(origin + shape.left * zoom));
        let right = (x + width).min(js_round(origin + (shape.left + shape.width) * zoom));
        let top = y.max(js_round(bottom - (shape.bottom + shape.height) * zoom));
        let end = bottom.min(js_round(bottom - shape.bottom * zoom));
        if right <= left || end <= top {
            continue;
        }
        let (shape_width, shape_height) = (right - left, end - top);
        shapes.push(GlassShape {
            bounds: Rect::new(left as i32, top as i32, shape_width as i32, shape_height as i32),
            radius: (shape.radius * zoom).min(shape_width / 2.0).min(shape_height / 2.0),
            blur: shape.blur.min(BLUR_LIMIT),
        });
    }
    Layout { overlay: Rect::new(x as i32, y as i32, width as i32, overlay_height as i32), glass: shapes }
}

/// `BrowserDockOverlay`.
pub struct BrowserDock {
    presentation: Option<Value>,
    page: Option<Page>,
    /// The loaded overlay view over the native page. The Tauri shell attaches none (see the module notes).
    view: Option<String>,
    height: f64,
    glass: Vec<Glass>,
    anchor: Option<f64>,
    seq: Option<u64>,
    /// The late shrink: its timer generation and the height it sets.
    shrink: Option<(u64, f64)>,
    generation: u64,
    shown: bool,
    destroyed: bool,
}

impl Default for BrowserDock {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowserDock {
    pub fn new() -> Self {
        Self {
            presentation: None,
            page: None,
            view: None,
            height: INITIAL_HEIGHT,
            glass: Vec::new(),
            anchor: None,
            seq: None,
            shrink: None,
            generation: 0,
            shown: false,
            destroyed: false,
        }
    }

    /// `overlayRendererIds`: the calls of the dock page come from its view.
    pub fn is_overlay(&self, label: &str) -> bool {
        self.view.as_deref() == Some(label)
    }

    /// `presentation` (`browser-dock:get-presentation`).
    pub fn presentation(&self) -> Value {
        self.presentation.clone().unwrap_or(Value::Null)
    }

    /// `publish` (`browser-dock:publish-presentation`).
    pub fn publish(&mut self, host: &dyn Host, presentation: Option<Value>) {
        if self.destroyed || (self.presentation == presentation && (presentation.is_none() || self.view.is_some())) {
            return;
        }
        self.presentation = presentation;
        if let Some(view) = &self.view {
            host.send(view, PRESENTATION_EVENT, self.presentation());
        }
        self.sync(host);
    }

    /// `setPage`: the native page under the dock, or none. The Tauri browser has no native page (module notes).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_page(&mut self, host: &dyn Host, page: Option<Page>) {
        if self.destroyed {
            return;
        }
        self.page = page;
        self.sync(host);
    }

    /// `performAction` (`browser-dock:perform-action`): the main renderer does it (`browser-dock:action`).
    pub fn perform_action(&self, host: &dyn Host, action: Value) {
        if let Some(main) = host.main_window() {
            host.send(&main, ACTION_EVENT, action);
        }
    }

    /// `setFrame` (`browser-dock:set-frame`): newer frames only; the height in steps of 8, taller at once and shorter
    /// after [`SHRINK_DELAY_MS`].
    pub fn set_frame(&mut self, host: &dyn Host, frame: Frame) {
        if self.destroyed || self.seq.is_some_and(|seq| frame.seq <= seq) {
            return;
        }
        self.seq = Some(frame.seq);
        self.glass = frame.glass;
        self.anchor = frame.anchor;
        let height = (frame.height / HEIGHT_STEP).ceil() * HEIGHT_STEP;
        self.shrink = None;
        if height >= self.height {
            self.height = height;
        } else {
            self.generation += 1;
            self.shrink = Some((self.generation, height));
            host.schedule(SHRINK_DELAY_MS, Timer::BrowserDockShrink { generation: self.generation });
        }
        self.sync(host);
    }

    /// The late shrink is due (a later frame cancels it).
    pub fn shrink_due(&mut self, host: &dyn Host, generation: u64) {
        let Some((pending, height)) = self.shrink else { return };
        if pending != generation {
            return;
        }
        self.shrink = None;
        self.height = height;
        self.sync(host);
    }

    /// `render-process-gone` of the view (a closed view in the shell).
    pub fn on_closed(&mut self, host: &dyn Host, label: &str) {
        if self.is_overlay(label) {
            self.drop_view(host);
        }
    }

    /// `destroy` (the app quits).
    pub fn destroy(&mut self, host: &dyn Host) {
        if self.destroyed {
            return;
        }
        self.destroyed = true;
        self.shrink = None;
        self.presentation = None;
        self.page = None;
        if self.view.is_some() {
            self.drop_view(host);
        }
    }

    /// `#dropView`: the view's frame state starts again.
    fn drop_view(&mut self, host: &dyn Host) {
        if let Some(view) = self.view.take() {
            host.close(&view);
        }
        self.seq = None;
        self.height = INITIAL_HEIGHT;
        self.glass.clear();
        self.anchor = None;
        self.sync(host);
    }

    /// `#sync`: the view shows over the page while there is a presentation, a page, a view and a main window.
    fn sync(&mut self, host: &dyn Host) {
        let main = host.main_window();
        let shown = match (&self.view, &self.page) {
            (Some(view), Some(page)) if !self.destroyed && self.presentation.is_some() && main.is_some() => {
                let layout = layout(page, self.height, &self.glass, self.anchor);
                host.set_bounds(view, layout.overlay, None);
                host.show_inactive(view);
                host.move_top(view);
                if host.zoom(view) != page.zoom_factor {
                    host.set_zoom(view, page.zoom_factor);
                }
                true
            }
            (view, _) => {
                if let Some(view) = view {
                    if host.is_focused(view)
                        && let Some(main) = &main
                    {
                        host.focus(main, None);
                    }
                    host.hide(view);
                }
                false
            }
        };
        if self.shown != shown {
            self.shown = shown;
            if let Some(main) = main {
                host.send(&main, SHOWN_EVENT, json!(shown));
            }
        }
    }

    #[cfg(test)]
    fn attach_view(&mut self, label: &str) {
        self.view = Some(label.to_owned());
    }
}

// The input checks of `ipc-browser-dock.ts` (the shared contract checks are in `checks.rs`).

fn count(value: Field<'_>) -> bool {
    integer_in_range(value, 0.0, SAFE_INTEGER)
}


fn dock_agent(value: Field<'_>) -> bool {
    let Some(agent) = record(value) else { return false };
    identifier(agent.get("id"))
        && bounded(agent.get("name"), AGENT_NAME)
        && bounded(agent.get("title"), AGENT_TITLE)
        && bounded(agent.get("description"), AGENT_DESCRIPTION)
        && bounded(agent.get("avatarSeed"), IDENTIFIER)
        && nullable(agent.get("avatarHue"), avatar_hue)
        && nullable_bounded(agent.get("avatarUrl"), AVATAR_URL)
}

fn dock_skill(value: Field<'_>) -> bool {
    let Some(skill) = record(value) else { return false };
    bounded(skill.get("skillId"), SKILL_TEXT_LIMIT)
        && bounded(skill.get("slug"), SKILL_TEXT_LIMIT)
        && bounded(skill.get("name"), SKILL_TEXT_LIMIT)
        && one_of(skill.get("state"), &SKILL_STATES)
        && optional_boolean(skill.get("enabled"))
        && optional(skill.get("origin"), |origin| one_of(origin, &SKILL_ORIGINS))
        && optional(skill.get("description"), |text| bounded(text, SKILL_TEXT_LIMIT))
}

fn dock_mcp_server(value: Field<'_>) -> bool {
    let Some(server) = record(value) else { return false };
    identifier(server.get("id"))
        && bounded(server.get("name"), MCP_SERVER_NAME)
        && boolean(server.get("enabled"))
        && one_of(server.get("transport"), &MCP_TRANSPORTS)
        && bounded(server.get("command"), MCP_COMMAND)
        && list(server.get("args"), MCP_ARGS, |arg| bounded(arg, MCP_ARG_VALUE))
        && bounded(server.get("url"), MCP_URL)
}

fn draft(value: Field<'_>) -> bool {
    record(value).is_some_and(|draft| bounded(draft.get("text"), MESSAGE_TEXT) && count(draft.get("revision")))
}

/// `isQueueSender`.
fn queue_sender(value: Field<'_>) -> bool {
    let Some(sender) = record(value) else { return false };
    match sender.get("kind").and_then(Value::as_str) {
        Some("user") => true,
        Some("agent") => identifier(sender.get("agentId")),
        Some("routine") => {
            identifier(sender.get("routineId"))
                && identifier(sender.get("runId"))
                && bounded(sender.get("routineName"), ROUTINE_NAME)
                && bounded(sender.get("scheduledFor"), SHORT_TEXT)
        }
        _ => false,
    }
}

/// `isQueueDelivery`.
fn queue_delivery(value: Field<'_>) -> bool {
    let Some(delivery) = record(value) else { return false };
    identifier(delivery.get("id"))
        && identifier(delivery.get("messageId"))
        && identifier(delivery.get("recipientAgentId"))
        && queue_sender(delivery.get("sender"))
        && bounded(delivery.get("text"), MESSAGE_TEXT)
        && list(delivery.get("attachments"), ATTACHMENTS, attachment)
        && nullable(delivery.get("replyToMessageId"), identifier)
        && one_of(delivery.get("status"), &QUEUE_DELIVERY_STATUSES)
        && nullable(delivery.get("position"), |position| {
            number(position).is_some_and(|position| position.fract() == 0.0 && position >= 1.0)
        })
        && nullable(delivery.get("turnId"), identifier)
        && nullable_bounded(delivery.get("error"), MESSAGE_TEXT)
        && bounded(delivery.get("createdAt"), SHORT_TEXT)
        && optional_boolean(delivery.get("editing"))
        && optional_boolean(delivery.get("expectsReply"))
        && optional(delivery.get("steerFallback"), |fallback| one_of(fallback, &QUEUE_STEER_FALLBACKS))
}

/// `isQueueHold`.
fn queue_hold(value: Field<'_>) -> bool {
    let Some(hold) = record(value) else { return false };
    if !one_of(hold.get("reason"), &QUEUE_HOLD_REASONS) {
        return false;
    }
    if hold.get("reason").and_then(Value::as_str) != Some("channel-task") {
        return provider_ref(hold.get("provider"));
    }
    identifier(hold.get("channelId"))
        && bounded(hold.get("channelName"), AGENT_TITLE)
        && identifier(hold.get("agentId"))
}

/// `isBrowserDockIsland`.
fn dock_island(value: Field<'_>) -> bool {
    let Some(island) = record(value) else { return false };
    match island.get("kind").and_then(Value::as_str) {
        Some("activity") => {
            if island.get("control").and_then(Value::as_str) == Some("agent") {
                bounded(island.get("label"), LABEL_LIMIT)
            } else {
                one_of(island.get("control"), &["user", "request"])
            }
        }
        Some("secret") => takeover(island.get("request")),
        Some("prompt") => {
            request_id(island.get("requestId"))
                && list(island.get("questions"), PROMPT_QUESTIONS, prompt_question)
                && island.get("questions").and_then(Value::as_array).is_some_and(|questions| !questions.is_empty())
                && count(island.get("attempt"))
        }
        Some("approval") => approval(island.get("approval")) && count(island.get("attempt")),
        Some("reply") => {
            identifier(island.get("id"))
                && bounded(island.get("body"), MESSAGE_TEXT)
                && optional_boolean(island.get("question"))
                && optional_boolean(island.get("answerInChat"))
        }
        _ => false,
    }
}

/// `isBrowserDockPresentation`.
pub fn is_presentation(value: Field<'_>) -> bool {
    let Some(presentation) = record(value) else { return false };
    let field = |key: &str| presentation.get(key);
    dock_agent(field("agent"))
        && list(field("agents"), AGENTS, dock_agent)
        && list(field("skills"), SKILLS_LIMIT, dock_skill)
        && list(field("mcpServers"), MCP_SERVERS, dock_mcp_server)
        && draft(field("draft"))
        && count(field("focusRequest"))
        && one_of(field("sendShortcut"), &SEND_SHORTCUTS)
        && boolean(field("working"))
        && list(field("deliveries"), DELIVERIES_LIMIT, queue_delivery)
        && nullable(field("hold"), queue_hold)
        && nullable(field("editingDeliveryId"), identifier)
        && boolean(field("canSteer"))
        && boolean(field("steerSupported"))
        && boolean(field("canRunAsTask"))
        && nullable(field("island"), dock_island)
        && boolean(field("handoffPending"))
        && boolean(field("canHandoff"))
}

/// `isBrowserDockAction`.
pub fn is_action(value: Field<'_>) -> bool {
    let Some(action) = record(value) else { return false };
    let field = |key: &str| action.get(key);
    match action.get("type").and_then(Value::as_str) {
        Some("value-change" | "send") => bounded(field("text"), MESSAGE_TEXT),
        Some("steer" | "run-as-task" | "cancel" | "edit") => identifier(field("deliveryId")),
        Some("reorder") => list(field("deliveryIds"), DELIVERIES_LIMIT, identifier),
        Some("dismiss-reply") => identifier(field("id")),
        Some("answer-prompt") => {
            request_id(field("requestId")) && prompt_answers(field("answers").unwrap_or(&Value::Null))
        }
        Some("respond-approval") => request_id(field("requestId")) && one_of(field("decision"), &["accept", "decline"]),
        Some("select-agent") => identifier(field("agentId")),
        Some("open-link") => {
            bounded(field("url"), BROWSER_URL) && string(field("url")).is_some_and(|url| !url.is_empty())
        }
        Some("stop" | "cancel-edit" | "handoff" | "open-chat") => true,
        _ => false,
    }
}

fn size(value: Field<'_>) -> bool {
    number(value).is_some_and(|size| (0.0..=FRAME_SIZE_LIMIT).contains(&size))
}

fn offset(value: Field<'_>) -> bool {
    number(value).is_some_and(|offset| (-FRAME_SIZE_LIMIT..=FRAME_SIZE_LIMIT).contains(&offset))
}

fn glass(value: Field<'_>) -> bool {
    record(value).is_some_and(|glass| {
        offset(glass.get("left"))
            && offset(glass.get("bottom"))
            && size(glass.get("width"))
            && size(glass.get("height"))
            && size(glass.get("radius"))
            && number(glass.get("blur")).is_some_and(|blur| (0.0..=BLUR_LIMIT).contains(&blur))
    })
}

/// `isBrowserDockFrame`.
pub fn is_frame(value: Field<'_>) -> bool {
    let Some(frame) = record(value) else { return false };
    integer_in_range(frame.get("seq"), 0.0, SAFE_INTEGER)
        && size(frame.get("height"))
        && list(frame.get("glass"), GLASS_LIMIT, glass)
        && optional(frame.get("anchor"), |anchor| record(anchor).is_some_and(|anchor| size(anchor.get("width"))))
}

/// `parseBrowserDockPresentation`: a presentation or `null`.
pub fn parse_presentation(input: &Value) -> Result<Option<Value>, String> {
    if input.is_null() {
        return Ok(None);
    }
    if is_presentation(Some(input)) { Ok(Some(input.clone())) } else { Err(PRESENTATION_INVALID.into()) }
}

/// `parseBrowserDockAction`.
pub fn parse_action(input: &Value) -> Result<Value, String> {
    if is_action(Some(input)) { Ok(input.clone()) } else { Err(ACTION_INVALID.into()) }
}

/// `parseBrowserDockFrame`.
pub fn parse_frame(input: &Value) -> Result<Frame, String> {
    if !is_frame(Some(input)) {
        return Err(FRAME_INVALID.into());
    }
    let float = |value: &Value, key: &str| value.get(key).and_then(Value::as_f64).unwrap_or_default();
    let glass = input["glass"].as_array().map(Vec::as_slice).unwrap_or_default();
    Ok(Frame {
        seq: float(input, "seq") as u64,
        height: float(input, "height"),
        glass: glass
            .iter()
            .map(|shape| Glass {
                left: float(shape, "left"),
                bottom: float(shape, "bottom"),
                width: float(shape, "width"),
                height: float(shape, "height"),
                radius: float(shape, "radius"),
                blur: float(shape, "blur"),
            })
            .collect(),
        anchor: input.get("anchor").map(|anchor| float(anchor, "width")),
    })
}

#[cfg(test)]
mod tests {
    use super::super::checks::recorded;
    use super::super::host::Platform;
    use super::super::host::fake::{FakeHost, FakeWindow};
    use super::*;

    fn host() -> FakeHost {
        FakeHost::new(Platform::Mac, Vec::new()).with_main(Rect::new(0, 0, 1400, 900))
    }

    fn with_view(host: &FakeHost, dock: &mut BrowserDock) {
        host.windows.borrow_mut().insert("browser-dock".into(), FakeWindow { zoom: 1.0, ..FakeWindow::default() });
        dock.attach_view("browser-dock");
    }

    fn page() -> Page {
        Page { bounds: Rect::new(300, 80, 1000, 700), zoom_factor: 1.0 }
    }

    fn frame(seq: u64, height: f64) -> Frame {
        Frame { seq, height, glass: Vec::new(), anchor: None }
    }

    fn presentation() -> Value {
        recorded::sample("browser-dock-presentation", 0)
    }

    #[test]
    fn javascript_rounding_goes_up_at_halves() {
        assert_eq!(js_round(2.5), 3.0);
        assert_eq!(js_round(-2.5), -2.0);
        assert_eq!(js_round(-2.6), -3.0);
        assert_eq!(js_round(0.499_999_999_999_999_94), 0.0);
        assert_eq!(js_round(4_503_599_627_370_497.0), 4_503_599_627_370_497.0);
    }

    #[test]
    fn the_overlay_sits_at_the_bottom_centre_of_the_page_at_its_zoom() {
        let glass = [Glass { left: -10.0, bottom: 0.0, width: 300.0, height: 48.0, radius: 40.0, blur: 99.0 }];
        let at_one = layout(&page(), 160.0, &glass, None);
        assert_eq!(at_one.overlay, Rect::new(456, 620, 688, 160));
        // The first shape starts left of the overlay and is clipped to it; its radius is at most half its height.
        assert_eq!(at_one.glass, vec![GlassShape { bounds: Rect::new(456, 732, 290, 48), radius: 24.0, blur: 64.0 }]);
        let zoomed = Page { zoom_factor: 1.25, ..page() };
        let at_zoom = layout(&zoomed, 160.0, &glass, Some(400.0));
        assert_eq!(at_zoom.overlay, Rect::new(550, 580, 500, 200));
        assert_eq!(at_zoom.glass[0].bounds, Rect::new(550, 720, 363, 60));
        assert_eq!(at_zoom.glass[0].radius, 30.0);
        // A zoom of 0 counts as 1; the overlay is at most the page size.
        let small = Page { bounds: Rect::new(0, 0, 500, 100), zoom_factor: 0.0 };
        assert_eq!(layout(&small, 160.0, &[], None).overlay, Rect::new(0, 0, 500, 100));
        // Shapes outside the overlay are left out.
        let outside = [Glass { left: 700.0, bottom: 0.0, width: 10.0, height: 10.0, radius: 0.0, blur: 0.0 }];
        assert!(layout(&page(), 160.0, &outside, None).glass.is_empty());
    }

    #[test]
    fn a_presentation_without_a_native_page_keeps_the_inline_dock() {
        let host = host();
        let mut dock = BrowserDock::new();
        let presentation = presentation();
        dock.publish(&host, Some(presentation.clone()));
        assert_eq!(dock.presentation(), presentation);
        assert!(host.sent_to("main", SHOWN_EVENT).is_empty());
        dock.publish(&host, None);
        assert_eq!(dock.presentation(), Value::Null);
        assert!(!dock.is_overlay("main"));
        assert!(host.labels().is_empty());
    }

    #[test]
    fn the_view_shows_over_a_native_page_and_the_main_renderer_hears_it_once() {
        let host = host();
        let mut dock = BrowserDock::new();
        with_view(&host, &mut dock);
        let presentation = presentation();
        dock.publish(&host, Some(presentation.clone()));
        assert_eq!(host.sent_to("browser-dock", PRESENTATION_EVENT), vec![presentation.clone()]);
        assert!(host.sent_to("main", SHOWN_EVENT).is_empty());
        dock.set_page(&host, Some(Page { zoom_factor: 1.5, ..page() }));
        let view = host.window("browser-dock");
        assert!(view.visible);
        assert_eq!(view.zoom, 1.5);
        assert_eq!(view.bounds, Rect::new(300, 540, 1000, 240));
        // The same presentation again: nothing is sent.
        dock.publish(&host, Some(presentation));
        assert_eq!(host.sent_to("browser-dock", PRESENTATION_EVENT).len(), 1);
        dock.set_page(&host, Some(page()));
        assert_eq!(host.sent_to("main", SHOWN_EVENT), vec![json!(true)]);
        // The page goes: the view hides and gives the focus back to the main window.
        host.focus_only(Some("browser-dock"));
        dock.set_page(&host, None);
        assert!(!host.window("browser-dock").visible);
        assert!(host.window("main").focused);
        assert_eq!(host.sent_to("main", SHOWN_EVENT), vec![json!(true), json!(false)]);
    }

    #[test]
    fn frames_count_in_order_grow_at_once_and_shrink_late() {
        let host = host();
        let mut dock = BrowserDock::new();
        with_view(&host, &mut dock);
        dock.publish(&host, Some(presentation()));
        dock.set_page(&host, Some(page()));
        dock.set_frame(&host, frame(1, 201.0));
        assert_eq!(host.window("browser-dock").bounds.height, 208);
        dock.set_frame(&host, frame(1, 400.0));
        dock.set_frame(&host, frame(0, 400.0));
        assert_eq!(host.window("browser-dock").bounds.height, 208);
        dock.set_frame(&host, frame(2, 100.0));
        assert_eq!(host.window("browser-dock").bounds.height, 208);
        let timers = host.take_timers();
        assert_eq!(timers, vec![(SHRINK_DELAY_MS, Timer::BrowserDockShrink { generation: 1 })]);
        // A later frame cancels the shrink; its own shrink lands when due.
        dock.set_frame(&host, frame(3, 90.0));
        dock.shrink_due(&host, 1);
        assert_eq!(host.window("browser-dock").bounds.height, 208);
        dock.shrink_due(&host, 2);
        assert_eq!(host.window("browser-dock").bounds.height, 96);
        dock.set_frame(&host, frame(4, 300.0));
        dock.shrink_due(&host, 2);
        assert_eq!(host.window("browser-dock").bounds.height, 304);
    }

    #[test]
    fn a_closed_view_starts_its_frames_again_and_destroy_ends_the_dock() {
        let host = host();
        let mut dock = BrowserDock::new();
        with_view(&host, &mut dock);
        dock.publish(&host, Some(presentation()));
        dock.set_page(&host, Some(page()));
        dock.set_frame(&host, frame(9, 300.0));
        dock.on_closed(&host, "browser-dock");
        assert!(!dock.is_overlay("browser-dock"));
        assert_eq!(host.sent_to("main", SHOWN_EVENT), vec![json!(true), json!(false)]);
        with_view(&host, &mut dock);
        dock.set_frame(&host, frame(0, 10.0));
        dock.set_page(&host, Some(page()));
        assert_eq!(host.window("browser-dock").bounds.height, 160);
        dock.destroy(&host);
        assert_eq!(dock.presentation(), Value::Null);
        assert!(!host.exists("browser-dock"));
        dock.publish(&host, Some(presentation()));
        assert_eq!(dock.presentation(), Value::Null);
    }

    #[test]
    fn actions_go_to_the_main_renderer() {
        let host = host();
        let dock = BrowserDock::new();
        dock.perform_action(&host, json!({ "type": "stop" }));
        assert_eq!(host.sent_to("main", ACTION_EVENT), vec![json!({ "type": "stop" })]);
    }

    #[test]
    fn the_parsers_answer_with_the_electron_texts() {
        assert_eq!(parse_presentation(&Value::Null), Ok(None));
        assert_eq!(parse_presentation(&json!({})), Err(PRESENTATION_INVALID.to_owned()));
        assert_eq!(parse_action(&json!({ "type": "nope" })), Err(ACTION_INVALID.to_owned()));
        assert_eq!(parse_frame(&json!({ "seq": -1, "height": 0, "glass": [] })), Err(FRAME_INVALID.to_owned()));
        let parsed = parse_frame(&recorded::sample("browser-dock-frame", 0)).expect("frame");
        assert_eq!(
            parsed,
            Frame {
                seq: 4,
                height: 160.5,
                glass: vec![Glass { left: -10.0, bottom: 0.0, width: 300.0, height: 48.0, radius: 24.0, blur: 20.0 }],
                anchor: Some(688.0),
            }
        );
        assert_eq!(rejected(OVERLAY_RENDERER), "Rejected browser dock IPC request outside the browser dock overlay.");
    }

    #[test]
    fn the_checks_give_the_verdicts_of_the_contract_checks() {
        recorded::verify("browser-dock-presentation", |value| is_presentation(Some(value)));
        recorded::verify("browser-dock-action", |value| is_action(Some(value)));
        recorded::verify("browser-dock-frame", |value| is_frame(Some(value)));
    }
}
