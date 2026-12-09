//! Port of `src/main/cua-driver-action-tap.ts`: a proxy in front of the cua-driver socket. Providers connect to the tap, the tap
//! forwards every request line to the driver and every answer line back, and on the way it
//!  - remembers the last action and pointer (windows, pids, coordinates) so the app can highlight them,
//!  - copies `structuredContent` into a text item and adds error reasons (`structured_text`),
//!  - hides the driver's own cursor tools (and `parallel_mouse_drag` in foreground mode) from the tool list,
//!  - forces `delivery_mode: foreground` on calls when the platform has no separate agent display,
//!  - optionally turns big PNG screenshots into JPEG (`Compactor`),
//!  - tells the supervisor when macOS refused Accessibility (`kAXErrorAPIDisabled` / `AXError -25211`).
//!
//! The byte handling is in `Connection`, a plain synchronous state machine (chunks in, chunks out) so it can be replayed
//! against transcripts recorded from the TS tap. `ActionTap` is the socket glue (Unix socket, or a named pipe on Windows).

use crate::jsjson::{self, number_in, num_value, parse, parse_answer_line, utf16_len};
use crate::structured_text::rewrite_call_answer;
use serde_json::{Map, Value};
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex as StdMutex};

pub const MAX_REQUEST_LINE_CHARS: usize = 1_048_576;
pub const MAX_ANSWER_LINE_BYTES: usize = 33_554_432;
const MAX_SCREENSHOT_WINDOWS: usize = 32;
const MIN_COMPACTED_BASE64_CHARS: usize = 262_144;
const FOREGROUND: &str = "foreground";
const RUN_STEPS_TOOL: &str = "run_steps";
const DRIVER_CURSOR_TOOLS: [&str; 4] = ["set_agent_cursor_enabled", "set_agent_cursor_motion", "set_agent_cursor_theme", "get_agent_cursor_state"];
const FOREGROUND_HIDDEN_TOOLS: [&str; 5] = ["set_agent_cursor_enabled", "set_agent_cursor_motion", "set_agent_cursor_theme", "get_agent_cursor_state", "parallel_mouse_drag"];
const POINTER_TOOLS: [&str; 3] = ["click", "move_cursor", "scroll"];
const STEP_KEYS: [&str; 5] = ["tool", "args", "wait_for", "expect", "timeout_ms"];
const WINDOW_KEYS: [&str; 4] = ["pid", "window_id", "app", "window"];

/// PNG to JPEG for big screenshots (TS `CompactScreenshot`). `compact::ImageCompactor` is the default in the supervisor.
pub trait Compactor: Send + Sync {
    fn compact(&self, png: &[u8]) -> Option<Vec<u8>>;
}

#[derive(Debug, Clone, PartialEq)]
pub struct ObservedAction {
    pub tool: String,
    pub pid: Option<f64>,
    pub window_id: Option<f64>,
    pub at: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ObservedPointer {
    pub tool: String,
    pub window_id: Option<f64>,
    pub screenshot_width: Option<f64>,
    pub x: f64,
    pub y: f64,
    pub at: f64,
}

fn opt_num(value: Option<f64>) -> Value {
    value.map_or(Value::Null, num_value)
}

impl ObservedAction {
    /// Same JSON as the TS object (`windowId`, camelCase).
    pub fn to_json(&self) -> Value {
        serde_json::json!({ "tool": self.tool, "pid": opt_num(self.pid), "windowId": opt_num(self.window_id), "at": num_value(self.at) })
    }
}

impl ObservedPointer {
    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "tool": self.tool,
            "windowId": opt_num(self.window_id),
            "screenshotWidth": opt_num(self.screenshot_width),
            "x": num_value(self.x),
            "y": num_value(self.y),
            "at": num_value(self.at)
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TapEvent {
    /// A tool call went through (TS `onToolCall`).
    ToolCall,
    /// macOS refused Accessibility to the driver (TS `onAccessibilityRefused`).
    AccessibilityRefused,
    /// The last action changed (`None`: cleared).
    Action(Option<ObservedAction>),
    Pointer(Option<ObservedPointer>),
}

#[derive(Debug, Clone, PartialEq)]
enum PointerRead {
    None,
    Unplaced,
    Placed(ObservedPointer),
}

struct ObservedRequest {
    tool: Option<String>,
    list: bool,
    action: Option<ObservedAction>,
    pointer: PointerRead,
}

fn nothing() -> ObservedRequest {
    ObservedRequest { tool: None, list: false, action: None, pointer: PointerRead::None }
}

fn read_request(line: &str, at: f64, width_of: &dyn Fn(f64) -> Option<f64>) -> ObservedRequest {
    let Some(Value::Object(parsed)) = parse(line) else { return nothing() };
    if parsed.get("method") == Some(&Value::String("list".into())) {
        return ObservedRequest { list: true, ..nothing() };
    }
    if parsed.get("method") != Some(&Value::String("call".into())) {
        return nothing();
    }
    let Some(Value::String(tool)) = parsed.get("name") else { return nothing() };
    let empty = Map::new();
    let args = match parsed.get("args") {
        Some(Value::Object(o)) => o,
        _ => &empty,
    };
    if tool == RUN_STEPS_TOOL {
        let (action, pointer) = read_steps(args, at, width_of);
        return ObservedRequest { tool: Some(tool.clone()), list: false, action, pointer };
    }
    ObservedRequest { tool: Some(tool.clone()), list: false, action: read_target(tool, args, at), pointer: read_pointer(tool, args, at, width_of) }
}

fn window_of(args: &Map<String, Value>) -> Option<Map<String, Value>> {
    let mut out = Map::new();
    for key in WINDOW_KEYS {
        match args.get(key) {
            None | Some(Value::Null) => {}
            Some(value) => {
                out.insert(key.to_string(), value.clone());
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

fn read_step(raw: &Value) -> Option<(String, Map<String, Value>)> {
    let raw = raw.as_object()?;
    if let Some(Value::String(tool)) = raw.get("tool") {
        if let Some(Value::Object(args)) = raw.get("args") {
            return Some((tool.clone(), args.clone()));
        }
        let args: Map<String, Value> = raw.iter().filter(|(k, _)| !STEP_KEYS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
        return Some((tool.clone(), args));
    }
    let named: Vec<&String> = jsjson::ordered_entries(raw).into_iter().map(|(k, _)| k).filter(|k| !STEP_KEYS.contains(&k.as_str())).collect();
    if named.len() != 1 {
        return None;
    }
    let tool = named[0];
    match raw.get(tool) {
        Some(Value::Object(args)) => Some((tool.clone(), args.clone())),
        _ => None,
    }
}

fn read_steps(args: &Map<String, Value>, at: f64, width_of: &dyn Fn(f64) -> Option<f64>) -> (Option<ObservedAction>, PointerRead) {
    let mut context = window_of(args);
    let mut action = None;
    let mut pointer = PointerRead::None;
    let steps: &[Value] = match args.get("steps") {
        Some(Value::Array(items)) => items,
        _ => &[],
    };
    for raw in steps {
        let Some((tool, step_args)) = read_step(raw) else { continue };
        let named = window_of(&step_args);
        if let Some(named) = &named {
            context = Some(named.clone());
        }
        let merged = match (&named, &context) {
            (None, Some(context)) => {
                let mut merged = context.clone();
                for (k, v) in &step_args {
                    merged.insert(k.clone(), v.clone());
                }
                merged
            }
            _ => step_args,
        };
        if let Some(found) = read_target(&tool, &merged, at) {
            action = Some(found);
        }
        match read_pointer(&tool, &merged, at, width_of) {
            PointerRead::None => {}
            other => pointer = other,
        }
    }
    (action, pointer)
}

fn read_target(tool: &str, args: &Map<String, Value>, at: f64) -> Option<ObservedAction> {
    let empty = Map::new();
    let target = match args.get("target") {
        Some(Value::Object(o)) => o,
        _ => &empty,
    };
    let pid = number_in(args.get("pid")).or_else(|| number_in(target.get("pid")));
    let window_id = number_in(args.get("window_id")).or_else(|| number_in(target.get("window_id")));
    if pid.is_none() && window_id.is_none() {
        return None;
    }
    Some(ObservedAction { tool: tool.to_string(), pid, window_id, at })
}

enum PointerWindow {
    Desktop,
    Window(f64),
    Unplaced,
}

fn pointer_window(tool: &str, args: &Map<String, Value>) -> PointerWindow {
    if tool == "move_cursor" {
        return PointerWindow::Desktop;
    }
    let empty = Map::new();
    let target = match args.get("target") {
        Some(Value::Object(o)) => o,
        _ => &empty,
    };
    let is = |v: Option<&Value>, s: &str| v == Some(&Value::String(s.into()));
    if is(args.get("scope"), "desktop") || is(args.get("coordinate_frame"), "desktop") || is(target.get("kind"), "desktop") {
        return PointerWindow::Desktop;
    }
    let window_id = number_in(args.get("window_id")).or_else(|| number_in(target.get("window_id")));
    let is_string = |v: Option<&Value>| matches!(v, Some(Value::String(_)));
    if window_id.is_none() && (is_string(args.get("app")) || is_string(args.get("window"))) {
        return PointerWindow::Unplaced;
    }
    if window_id.is_none() && number_in(args.get("pid")).is_none() && number_in(target.get("pid")).is_none() {
        return PointerWindow::Desktop;
    }
    match window_id {
        Some(id) if args.get("from_zoom") != Some(&Value::Bool(true)) => PointerWindow::Window(id),
        _ => PointerWindow::Unplaced,
    }
}

fn read_pointer(tool: &str, args: &Map<String, Value>, at: f64, width_of: &dyn Fn(f64) -> Option<f64>) -> PointerRead {
    if !POINTER_TOOLS.contains(&tool) {
        return PointerRead::None;
    }
    let (Some(x), Some(y)) = (number_in(args.get("x")), number_in(args.get("y"))) else { return PointerRead::None };
    match pointer_window(tool, args) {
        PointerWindow::Unplaced => PointerRead::Unplaced,
        PointerWindow::Desktop => PointerRead::Placed(ObservedPointer { tool: tool.to_string(), window_id: None, screenshot_width: None, x, y, at }),
        PointerWindow::Window(id) => match width_of(id) {
            None => PointerRead::Unplaced,
            Some(width) => PointerRead::Placed(ObservedPointer { tool: tool.to_string(), window_id: Some(id), screenshot_width: Some(width), x, y, at }),
        },
    }
}

fn delivery_mode_tools(tools: &[Value]) -> HashSet<String> {
    let mut names = HashSet::new();
    for tool in tools {
        let Some(tool) = tool.as_object() else { continue };
        let Some(Value::String(name)) = tool.get("name") else { continue };
        let Some(Value::Object(schema)) = tool.get("input_schema") else { continue };
        if let Some(Value::Object(properties)) = schema.get("properties")
            && properties.contains_key("delivery_mode")
        {
            names.insert(name.clone());
        }
    }
    names
}

fn in_foreground(line: &str, tools: &HashSet<String>) -> String {
    if !line.contains("\"call\"") {
        return line.to_string();
    }
    let Some(mut parsed) = parse_answer_line(line) else { return line.to_string() };
    let name = match (parsed.get("method"), parsed.get("name")) {
        (Some(Value::String(m)), Some(Value::String(n))) if m == "call" => n.clone(),
        _ => return line.to_string(),
    };
    if !tools.contains(&name) {
        return line.to_string();
    }
    let mut args = match parsed.get("args") {
        Some(Value::Object(o)) => o.clone(),
        _ => Map::new(),
    };
    if name == RUN_STEPS_TOOL
        && let Some(Value::Array(steps)) = args.get("steps")
    {
        let steps: Vec<Value> = steps.iter().map(|s| if let Value::Object(o) = s { Value::Object(step_in_foreground(o)) } else { s.clone() }).collect();
        args.insert("steps".into(), Value::Array(steps));
    }
    args.insert("delivery_mode".into(), Value::String(FOREGROUND.into()));
    parsed.insert("args".into(), Value::Object(args));
    jsjson::stringify(&Value::Object(parsed))
}

fn step_in_foreground(step: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for (key, value) in jsjson::ordered_entries(step) {
        let new = if key == "delivery_mode" {
            Value::String(FOREGROUND.into())
        } else if let Value::Object(inner) = value
            && inner.contains_key("delivery_mode")
        {
            let mut inner = inner.clone();
            inner.insert("delivery_mode".into(), Value::String(FOREGROUND.into()));
            Value::Object(inner)
        } else {
            value.clone()
        };
        out.insert(key.clone(), new);
    }
    out
}

fn screenshot_of(answer: &Map<String, Value>) -> Option<(f64, f64)> {
    if answer.get("ok") != Some(&Value::Bool(true)) {
        return None;
    }
    let result = answer.get("result")?.as_object()?;
    let structured = result.get("structuredContent").and_then(Value::as_object);
    let observation = structured.and_then(|s| s.get("observation")).and_then(Value::as_object);
    let state = match observation.and_then(|o| o.get("state")).and_then(Value::as_object) {
        Some(state) => Some(state),
        None => structured,
    };
    let window_id = number_in(state?.get("window_id"))?;
    let width = number_in(state?.get("screenshot_width"))?;
    (width > 0.0).then_some((window_id, width))
}

fn lenient_base64(data: &str) -> Vec<u8> {
    use base64::Engine;
    let clean: String = data.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '+' || *c == '/').collect();
    base64::engine::general_purpose::STANDARD_NO_PAD.decode(clean.trim_end_matches('=')).or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&clean[..clean.len() - clean.len() % 4])).unwrap_or_default()
}

fn compacted_image_data(item: &Value, compactor: &dyn Compactor) -> Option<String> {
    use base64::Engine;
    let item = item.as_object()?;
    if item.get("type") != Some(&Value::String("image".into())) || item.get("mimeType") != Some(&Value::String("image/png".into())) {
        return None;
    }
    let Some(Value::String(data)) = item.get("data") else { return None };
    if utf16_len(data) < MIN_COMPACTED_BASE64_CHARS {
        return None;
    }
    let jpeg = compactor.compact(&lenient_base64(data))?;
    Some(base64::engine::general_purpose::STANDARD.encode(jpeg))
}

fn with_compact_images(answer: &Map<String, Value>, compactor: &dyn Compactor) -> Option<Map<String, Value>> {
    if answer.get("ok") != Some(&Value::Bool(true)) {
        return None;
    }
    let result = answer.get("result")?.as_object()?;
    let content = result.get("content")?.as_array()?;
    let mut changed = false;
    let content: Vec<Value> = content
        .iter()
        .map(|item| match compacted_image_data(item, compactor) {
            Some(jpeg) => {
                changed = true;
                let mut item = item.as_object().cloned().unwrap_or_default();
                item.insert("data".into(), Value::String(jpeg));
                item.insert("mimeType".into(), Value::String("image/jpeg".into()));
                Value::Object(item)
            }
            None => item.clone(),
        })
        .collect();
    if !changed {
        return None;
    }
    let mut result = result.clone();
    result.insert("content".into(), Value::Array(content));
    let mut out = answer.clone();
    out.insert("result".into(), Value::Object(result));
    Some(out)
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    let n = needle.as_bytes();
    !n.is_empty() && haystack.windows(n.len()).any(|w| w == n)
}

fn is_accessibility_refusal(line: &[u8]) -> bool {
    if !contains(line, "kAXErrorAPIDisabled") && !contains(line, "AXError -25211") {
        return false;
    }
    contains(line, "\"ok\":false") || contains(line, "\"isError\":true")
}

/// The line without its final newline, as text (`line.toString("utf8", 0, line.length - 1)`).
fn line_text(line: &[u8]) -> String {
    String::from_utf8_lossy(&line[..line.len().saturating_sub(1)]).into_owned()
}

type ToolsReader<'a> = &'a mut dyn FnMut(&[Value]);
type AnswerReader<'a> = &'a mut dyn FnMut(&Map<String, Value>);

fn with_listed_tools(line: &[u8], hidden: &[&str], read: Option<ToolsReader>) -> Vec<u8> {
    if read.is_none() && !contains(line, "agent_cursor") {
        return line.to_vec();
    }
    let Some(parsed) = parse_answer_line(&line_text(line)) else { return line.to_vec() };
    let result = if parsed.get("ok") == Some(&Value::Bool(true)) { parsed.get("result") } else { None };
    let Some(Value::Object(result)) = result else { return line.to_vec() };
    let Some(Value::Array(tools)) = result.get("tools") else { return line.to_vec() };
    if let Some(read) = read {
        read(tools);
    }
    let kept: Vec<Value> = tools.iter().filter(|t| !matches!(t.as_object().and_then(|o| o.get("name")), Some(Value::String(name)) if hidden.contains(&name.as_str()))).cloned().collect();
    if kept.len() == tools.len() {
        return line.to_vec();
    }
    let mut result = result.clone();
    result.insert("tools".into(), Value::Array(kept));
    let mut out = parsed.clone();
    out.insert("result".into(), Value::Object(result));
    format!("{}\n", jsjson::stringify(&Value::Object(out))).into_bytes()
}

fn with_copy(line: &[u8], read: Option<AnswerReader>, compactor: Option<&dyn Compactor>) -> Vec<u8> {
    let png_compactor = compactor.filter(|_| contains(line, "\"image/png\""));
    if png_compactor.is_none() && !contains(line, "\"structuredContent\"") && !contains(line, "\"ok\":false") && !contains(line, "\"isError\":true") {
        return line.to_vec();
    }
    let Some(parsed) = parse_answer_line(&line_text(line)) else { return line.to_vec() };
    if let Some(read) = read {
        read(&parsed);
    }
    let compacted = png_compactor.and_then(|c| with_compact_images(&parsed, c));
    let rewritten = rewrite_call_answer(compacted.as_ref().unwrap_or(&parsed));
    if let Some(text) = rewritten {
        return format!("{text}\n").into_bytes();
    }
    match compacted {
        Some(answer) => format!("{}\n", jsjson::stringify(&Value::Object(answer))).into_bytes(),
        None => line.to_vec(),
    }
}

/// UTF-8 text from byte chunks, holding back an incomplete character at the end (Node `StringDecoder`).
#[derive(Default)]
struct Utf8Chunks {
    carry: Vec<u8>,
}

impl Utf8Chunks {
    fn write(&mut self, bytes: &[u8]) -> String {
        self.carry.extend_from_slice(bytes);
        let input = std::mem::take(&mut self.carry);
        let mut out = String::new();
        let mut at = 0;
        while at < input.len() {
            match std::str::from_utf8(&input[at..]) {
                Ok(text) => {
                    out.push_str(text);
                    break;
                }
                Err(error) => {
                    let valid = error.valid_up_to();
                    out.push_str(&String::from_utf8_lossy(&input[at..at + valid]));
                    at += valid;
                    match error.error_len() {
                        Some(skip) => {
                            out.push('\u{FFFD}');
                            at += skip;
                        }
                        None => {
                            self.carry = input[at..].to_vec();
                            break;
                        }
                    }
                }
            }
        }
        out
    }
}

#[derive(Debug, Clone)]
enum Expected {
    Call { tool: String },
    List,
    Nothing,
}

#[derive(PartialEq)]
enum LineMode {
    Pass,
    Hold,
}

/// State shared by every connection of one tap.
pub struct TapShared {
    state: StdMutex<SharedState>,
    now: Arc<dyn Fn() -> f64 + Send + Sync>,
    events: StdMutex<Option<tokio::sync::mpsc::UnboundedSender<TapEvent>>>,
    foreground: bool,
    compactor: Option<Arc<dyn Compactor>>,
}

#[derive(Default)]
struct SharedState {
    action: Option<ObservedAction>,
    pointer: Option<ObservedPointer>,
    /// Oldest first; at most `MAX_SCREENSHOT_WINDOWS`.
    widths: Vec<(f64, f64)>,
    delivery_tools: HashSet<String>,
}

pub fn system_now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64)
}

impl TapShared {
    pub fn new(foreground: bool, compactor: Option<Arc<dyn Compactor>>, now: Arc<dyn Fn() -> f64 + Send + Sync>) -> Arc<Self> {
        Arc::new(Self { state: StdMutex::default(), now, events: StdMutex::new(None), foreground, compactor })
    }

    pub fn set_events(&self, tx: Option<tokio::sync::mpsc::UnboundedSender<TapEvent>>) {
        *self.events.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = tx;
    }

    fn emit(&self, event: TapEvent) {
        if let Some(tx) = self.events.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref() {
            let _ = tx.send(event);
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, SharedState> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn last_action(&self, max_age_ms: f64) -> Option<ObservedAction> {
        let action = self.state().action.clone()?;
        ((self.now)() - action.at <= max_age_ms).then_some(action)
    }

    pub fn last_pointer(&self, max_age_ms: f64) -> Option<ObservedPointer> {
        let pointer = self.state().pointer.clone()?;
        ((self.now)() - pointer.at <= max_age_ms).then_some(pointer)
    }

    /// What `close()` forgets: action, pointer, screenshot widths. The tool list knowledge stays, like in TS.
    pub fn reset(&self) {
        let mut state = self.state();
        state.action = None;
        state.pointer = None;
        state.widths.clear();
    }

    fn width_of(&self, window_id: f64) -> Option<f64> {
        self.state().widths.iter().find(|(id, _)| *id == window_id).map(|(_, w)| *w)
    }

    fn keep_width(&self, window_id: f64, width: f64) {
        let mut state = self.state();
        state.widths.retain(|(id, _)| *id != window_id);
        state.widths.push((window_id, width));
        if state.widths.len() > MAX_SCREENSHOT_WINDOWS {
            state.widths.remove(0);
        }
    }
}

/// One client connection: request lines in, answer lines out.
pub struct Connection {
    shared: Arc<TapShared>,
    // requests
    pending: String,
    skipping: bool,
    decoder: Utf8Chunks,
    // answers
    expected: VecDeque<Expected>,
    mode: Option<LineMode>,
    answering: Option<Expected>,
    held: Vec<u8>,
}

impl Connection {
    pub fn new(shared: Arc<TapShared>) -> Self {
        Self { shared, pending: String::new(), skipping: false, decoder: Utf8Chunks::default(), expected: VecDeque::new(), mode: None, answering: None, held: Vec::new() }
    }

    /// Bytes from the provider. Returns what goes to the driver, in order.
    pub fn client_chunk(&mut self, chunk: &[u8]) -> Vec<u8> {
        let mut to_driver = Vec::new();
        let foreground = self.shared.foreground;
        if !foreground {
            to_driver.extend_from_slice(chunk);
        }
        self.pending.push_str(&self.decoder.write(chunk));
        while let Some(newline) = self.pending.find('\n') {
            let line: String = self.pending[..newline].to_string();
            self.pending.drain(..=newline);
            if foreground {
                let text = if self.skipping { line.clone() } else { in_foreground(&line, &self.shared.state().delivery_tools) };
                to_driver.extend_from_slice(text.as_bytes());
                to_driver.push(b'\n');
            }
            if self.skipping {
                self.expected.push_back(Expected::Nothing);
            } else {
                let at = (self.shared.now)();
                let shared = self.shared.clone();
                let request = read_request(&line, at, &|id| shared.width_of(id));
                self.expected.push_back(if request.list {
                    Expected::List
                } else {
                    match &request.tool {
                        None => Expected::Nothing,
                        Some(tool) => Expected::Call { tool: tool.clone() },
                    }
                });
                if request.tool.is_some() {
                    self.shared.emit(TapEvent::ToolCall);
                }
                if let Some(action) = request.action {
                    self.shared.state().action = Some(action.clone());
                    self.shared.emit(TapEvent::Action(Some(action)));
                }
                match request.pointer {
                    PointerRead::None => {}
                    PointerRead::Unplaced => {
                        self.shared.state().pointer = None;
                        self.shared.emit(TapEvent::Pointer(None));
                    }
                    PointerRead::Placed(pointer) => {
                        self.shared.state().pointer = Some(pointer.clone());
                        self.shared.emit(TapEvent::Pointer(Some(pointer)));
                    }
                }
            }
            self.skipping = false;
        }
        if utf16_len(&self.pending) > MAX_REQUEST_LINE_CHARS {
            if foreground {
                to_driver.extend_from_slice(self.pending.as_bytes());
            }
            self.pending.clear();
            self.skipping = true;
        }
        to_driver
    }

    /// Bytes from the driver. Returns what goes to the provider.
    pub fn daemon_chunk(&mut self, chunk: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut start = 0;
        while start < chunk.len() {
            if self.mode.is_none() {
                self.answering = self.expected.pop_front().filter(|e| !matches!(e, Expected::Nothing));
                self.mode = Some(if self.answering.is_some() { LineMode::Hold } else { LineMode::Pass });
            }
            let newline = chunk[start..].iter().position(|b| *b == b'\n').map(|p| p + start);
            let end = newline.map_or(chunk.len(), |n| n + 1);
            let piece = &chunk[start..end];
            start = end;
            if self.mode == Some(LineMode::Pass) {
                out.extend_from_slice(piece);
            } else {
                self.held.extend_from_slice(piece);
                if self.held.len() > MAX_ANSWER_LINE_BYTES {
                    self.release(false, &mut out);
                    self.mode = Some(LineMode::Pass);
                }
            }
            if newline.is_some() {
                if self.mode == Some(LineMode::Hold) {
                    self.release(true, &mut out);
                }
                self.answering = None;
                self.mode = None;
            }
        }
        out
    }

    /// The driver closed: whatever is held goes out as it is.
    pub fn daemon_end(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        self.release(false, &mut out);
        out
    }

    fn release(&mut self, whole: bool, out: &mut Vec<u8>) {
        if self.held.is_empty() {
            return;
        }
        let line = std::mem::take(&mut self.held);
        if !whole {
            out.extend_from_slice(&line);
            return;
        }
        let shared = self.shared.clone();
        if matches!(self.answering, Some(Expected::List)) {
            if shared.foreground {
                let mut read = |tools: &[Value]| shared.state().delivery_tools = delivery_mode_tools(tools);
                out.extend(with_listed_tools(&line, &FOREGROUND_HIDDEN_TOOLS, Some(&mut read)));
            } else {
                out.extend(with_listed_tools(&line, &DRIVER_CURSOR_TOOLS, None));
            }
            return;
        }
        let screenshots = matches!(&self.answering, Some(Expected::Call { tool }) if tool == "get_window_state" || tool == RUN_STEPS_TOOL);
        let mut capture = |answer: &Map<String, Value>| {
            if let Some((window_id, width)) = screenshot_of(answer) {
                shared.keep_width(window_id, width);
            }
        };
        let read: Option<AnswerReader> = if screenshots { Some(&mut capture) } else { None };
        out.extend(with_copy(&line, read, shared.compactor.as_deref()));
        if is_accessibility_refusal(&line) {
            shared.emit(TapEvent::AccessibilityRefused);
        }
    }
}


// ---- socket glue ----

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

fn lock(connection: &StdMutex<Connection>) -> std::sync::MutexGuard<'_, Connection> {
    connection.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// One provider connection: connect to the driver, then pump both directions through `Connection`.
async fn serve<S>(shared: Arc<TapShared>, client: S, upstream: String, cancel: CancellationToken)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let Ok(daemon) = crate::daemon::open(&upstream).await else { return };
    let (mut client_read, mut client_write) = tokio::io::split(client);
    let (mut daemon_read, mut daemon_write) = tokio::io::split(daemon);
    let connection = Arc::new(StdMutex::new(Connection::new(shared)));
    let up = {
        let connection = connection.clone();
        async move {
            let mut buffer = vec![0u8; 64 * 1024];
            loop {
                let n = match client_read.read(&mut buffer).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => n,
                };
                let out = lock(&connection).client_chunk(&buffer[..n]);
                if daemon_write.write_all(&out).await.is_err() || daemon_write.flush().await.is_err() {
                    return;
                }
            }
        }
    };
    let down = {
        let connection = connection.clone();
        async move {
            let mut buffer = vec![0u8; 64 * 1024];
            loop {
                let n = match daemon_read.read(&mut buffer).await {
                    Ok(0) | Err(_) => {
                        let rest = lock(&connection).daemon_end();
                        let _ = client_write.write_all(&rest).await;
                        let _ = client_write.shutdown().await;
                        return;
                    }
                    Ok(n) => n,
                };
                let out = lock(&connection).daemon_chunk(&buffer[..n]);
                if client_write.write_all(&out).await.is_err() || client_write.flush().await.is_err() {
                    return;
                }
            }
        }
    };
    tokio::select! {
        () = up => {}
        () = down => {}
        () = cancel.cancelled() => {}
    }
}

struct Running {
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
    address: String,
}

/// The listening tap. `listen` binds the tap address (a Unix socket path, or a Windows pipe name); `close` stops it and
/// forgets the last action and pointer.
pub struct ActionTap {
    shared: Arc<TapShared>,
    running: tokio::sync::Mutex<Option<Running>>,
    address: StdMutex<Option<String>>,
}

impl ActionTap {
    pub fn new(shared: Arc<TapShared>) -> Self {
        Self { shared, running: tokio::sync::Mutex::new(None), address: StdMutex::new(None) }
    }

    pub fn shared(&self) -> &Arc<TapShared> {
        &self.shared
    }

    pub fn address(&self) -> Option<String> {
        self.address.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    pub fn last_action(&self, max_age_ms: f64) -> Option<ObservedAction> {
        self.shared.last_action(max_age_ms)
    }

    pub fn last_pointer(&self, max_age_ms: f64) -> Option<ObservedPointer> {
        self.shared.last_pointer(max_age_ms)
    }

    /// Start listening at `tap`, forwarding to the driver at `upstream`. Does nothing when already listening.
    pub async fn listen(&self, upstream: &str, tap: &str) -> Result<(), String> {
        let mut slot = self.running.lock().await;
        if slot.is_some() {
            return Ok(());
        }
        let cancel = CancellationToken::new();
        let task = Self::start(self.shared.clone(), upstream.to_string(), tap, cancel.clone())?;
        *self.address.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(tap.to_string());
        *slot = Some(Running { cancel, task, address: tap.to_string() });
        Ok(())
    }

    #[cfg(unix)]
    fn start(shared: Arc<TapShared>, upstream: String, tap: &str, cancel: CancellationToken) -> Result<tokio::task::JoinHandle<()>, String> {
        let listener = tokio::net::UnixListener::bind(tap).map_err(|e| e.to_string())?;
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(tap, std::fs::Permissions::from_mode(0o600));
        }
        Ok(tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    () = cancel.cancelled() => break,
                    accepted = listener.accept() => {
                        let Ok((client, _)) = accepted else { continue };
                        connections.spawn(serve(shared.clone(), client, upstream.clone(), cancel.child_token()));
                    }
                    Some(_) = connections.join_next(), if !connections.is_empty() => {}
                }
            }
            connections.abort_all();
            while connections.join_next().await.is_some() {}
        }))
    }

    /// Windows: a named pipe server with a fresh instance ready for the next client (cfg-gated; not compiled on macOS).
    #[cfg(windows)]
    fn start(shared: Arc<TapShared>, upstream: String, tap: &str, cancel: CancellationToken) -> Result<tokio::task::JoinHandle<()>, String> {
        use tokio::net::windows::named_pipe::ServerOptions;
        let name = tap.to_string();
        let mut server = ServerOptions::new().first_pipe_instance(true).create(&name).map_err(|e| e.to_string())?;
        Ok(tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    () = cancel.cancelled() => break,
                    connected = server.connect() => {
                        if connected.is_err() {
                            break;
                        }
                        let Ok(next) = ServerOptions::new().create(&name) else { break };
                        let client = std::mem::replace(&mut server, next);
                        connections.spawn(serve(shared.clone(), client, upstream.clone(), cancel.child_token()));
                    }
                    Some(_) = connections.join_next(), if !connections.is_empty() => {}
                }
            }
            connections.abort_all();
            while connections.join_next().await.is_some() {}
        }))
    }

    pub async fn close(&self) {
        let running = self.running.lock().await.take();
        *self.address.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        self.shared.reset();
        self.shared.emit(TapEvent::Action(None));
        self.shared.emit(TapEvent::Pointer(None));
        if let Some(running) = running {
            running.cancel.cancel();
            let _ = running.task.await;
            #[cfg(unix)]
            let _ = std::fs::remove_file(&running.address);
            #[cfg(not(unix))]
            let _ = &running.address;
        }
    }
}
