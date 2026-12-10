//! Port of src/backend/browser-cdp-input.ts (keys, shortcuts, typing, pointer path, clicks) plus
//! scroll and select helpers. All functions talk to one session through `Sess`.
use crate::{Res, cdp::Cdp, err};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone)]
pub struct Sess {
    pub cdp: Cdp,
    pub session: Option<String>,
}

impl Sess {
    pub async fn call(&self, method: &str, params: Value) -> Res<Value> {
        self.cdp.send(method, params, self.session.as_deref()).await
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

pub const SHIFT: u32 = 8;
const MAX_POINTER_PATH: f64 = 160.0;
const POINTER_PATH_STEPS: usize = 3;
const MAX_KEYED_TEXT: usize = 128;

/// Tiny xorshift so the crate needs no rand dependency. Humanised timing only, not security.
pub struct Jitter(u64);

/// Tests set a seed so the pointer path is the same on every run (0 = off: time-based seeds).
static TEST_SEED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Make every `Jitter::seeded()` after this call start from `seed` (tests only; the host never calls it).
pub fn set_test_seed(seed: u64) {
    TEST_SEED.store(seed, std::sync::atomic::Ordering::SeqCst);
}

impl Jitter {
    pub fn seeded() -> Self {
        let fixed = TEST_SEED.load(std::sync::atomic::Ordering::SeqCst);
        if fixed != 0 {
            return Self::fixed(fixed);
        }
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1);
        Self(t | 1)
    }
    pub fn fixed(seed: u64) -> Self {
        Self(seed | 1)
    }
    pub fn next_f64(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// `pointerPath` of the TS file: three bent steps ending at `to`.
pub fn pointer_path(from: Option<Point>, to: Point, rng: &mut Jitter) -> Vec<Point> {
    let (mut dx, mut dy) = from.map(|f| (f.x - to.x, f.y - to.y)).unwrap_or((0.0, 0.0));
    let distance = dx.hypot(dy);
    if distance < 2.0 {
        let angle = rng.next_f64() * 2.0 * std::f64::consts::PI;
        let length = 24.0 + rng.next_f64() * 24.0;
        dx = angle.cos() * length;
        dy = angle.sin() * length;
    } else if distance > MAX_POINTER_PATH {
        dx *= MAX_POINTER_PATH / distance;
        dy *= MAX_POINTER_PATH / distance;
    }
    let bend = (rng.next_f64() - 0.5) * 0.2;
    let mut pts = vec![];
    for step in 0..POINTER_PATH_STEPS {
        let rest = 1.0 - step as f64 / POINTER_PATH_STEPS as f64;
        let along = rest * rest;
        let curve = (std::f64::consts::PI * rest).sin() * bend;
        pts.push(Point {
            x: r2(to.x + dx * along - dy * curve).max(0.0),
            y: r2(to.y + dy * along + dx * curve).max(0.0),
        });
    }
    pts.push(to);
    pts
}

pub async fn pointer_move(
    s: &Sess,
    from: Option<Point>,
    to: Point,
    modifiers: u32,
    rng: &mut Jitter,
) -> Res<()> {
    let mut path = pointer_path(from, to, rng);
    let target = path.pop().unwrap_or(to);
    for p in path {
        let r = tokio::time::timeout(
            Duration::from_millis(100),
            s.call(
                "Input.dispatchMouseEvent",
                json!({"type":"mouseMoved","x":p.x,"y":p.y,"modifiers":modifiers}),
            ),
        )
        .await;
        if r.is_err() {
            break;
        }
    }
    s.call(
        "Input.dispatchMouseEvent",
        json!({"type":"mouseMoved","x":target.x,"y":target.y,"modifiers":modifiers}),
    )
    .await?;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Left,
    Middle,
    Right,
}
impl Button {
    pub fn name(self) -> &'static str {
        match self {
            Button::Left => "left",
            Button::Middle => "middle",
            Button::Right => "right",
        }
    }
    pub fn mask(self) -> u32 {
        match self {
            Button::Left => 1,
            Button::Right => 2,
            Button::Middle => 4,
        }
    }
}

/// Move along a path, then press and release `total_clicks` times. A press is always released.
pub async fn mouse_click(
    s: &Sess,
    at: Point,
    button: Button,
    total_clicks: u32,
    modifiers: u32,
    from: Option<Point>,
    rng: &mut Jitter,
) -> Res<()> {
    pointer_move(s, from, at, modifiers, rng).await?;
    for click_count in 1..=total_clicks {
        let ev = |t: &str| json!({"type":t,"x":at.x,"y":at.y,"button":button.name(),"clickCount":click_count,"modifiers":modifiers});
        let mut released = false;
        let res: Res<()> = async {
            s.call("Input.dispatchMouseEvent", ev("mousePressed"))
                .await?;
            tokio::time::sleep(Duration::from_millis(30 + (rng.next_f64() * 30.0) as u64)).await;
            s.call("Input.dispatchMouseEvent", ev("mouseReleased"))
                .await?;
            released = true;
            Ok(())
        }
        .await;
        if !released {
            let _ = s
                .call("Input.dispatchMouseEvent", ev("mouseReleased"))
                .await;
        }
        res?;
    }
    Ok(())
}

pub async fn wheel(s: &Sess, at: Point, dx: f64, dy: f64, modifiers: u32) -> Res<()> {
    s.call("Input.dispatchMouseEvent", json!({"type":"mouseWheel","x":at.x,"y":at.y,"deltaX":dx,"deltaY":dy,"modifiers":modifiers})).await?;
    Ok(())
}

// ---------- keys ----------

pub const US_SYMBOLS: &[(char, char, &str, u32)] = &[
    ('`', '~', "Backquote", 192),
    ('-', '_', "Minus", 189),
    ('=', '+', "Equal", 187),
    ('[', '{', "BracketLeft", 219),
    (']', '}', "BracketRight", 221),
    ('\\', '|', "Backslash", 220),
    (';', ':', "Semicolon", 186),
    ('\'', '"', "Quote", 222),
    (',', '<', "Comma", 188),
    ('.', '>', "Period", 190),
    ('/', '?', "Slash", 191),
    ('1', '!', "Digit1", 49),
    ('2', '@', "Digit2", 50),
    ('3', '#', "Digit3", 51),
    ('4', '$', "Digit4", 52),
    ('5', '%', "Digit5", 53),
    ('6', '^', "Digit6", 54),
    ('7', '&', "Digit7", 55),
    ('8', '*', "Digit8", 56),
    ('9', '(', "Digit9", 57),
    ('0', ')', "Digit0", 48),
];

#[derive(Clone, Debug, PartialEq)]
pub struct UsKey {
    pub code: String,
    pub key_code: u32,
    pub shift: bool,
}

pub fn us_key(c: char) -> Option<UsKey> {
    if c == ' ' {
        return Some(UsKey {
            code: "Space".into(),
            key_code: 32,
            shift: false,
        });
    }
    if c.is_ascii_alphabetic() {
        let up = c.to_ascii_uppercase();
        return Some(UsKey {
            code: format!("Key{up}"),
            key_code: up as u32,
            shift: c.is_ascii_uppercase(),
        });
    }
    US_SYMBOLS.iter().find_map(|&(p, sh, code, kc)| {
        if c == p {
            Some(UsKey {
                code: code.into(),
                key_code: kc,
                shift: false,
            })
        } else if c == sh {
            Some(UsKey {
                code: code.into(),
                key_code: kc,
                shift: true,
            })
        } else {
            None
        }
    })
}

fn physical_key_code(code: &str) -> Option<u32> {
    if let Some(d) = code.strip_prefix("Numpad") {
        if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() {
            return Some(96 + (d.as_bytes()[0] - b'0') as u32);
        }
        return match d {
            "Multiply" => Some(106),
            "Add" => Some(107),
            "Subtract" => Some(109),
            "Decimal" => Some(110),
            "Divide" => Some(111),
            _ => None,
        };
    }
    if code == "Space" {
        return Some(32);
    }
    if let Some(l) = code.strip_prefix("Key")
        && l.len() == 1
        && l.as_bytes()[0].is_ascii_uppercase()
    {
        return Some(l.as_bytes()[0] as u32);
    }
    US_SYMBOLS.iter().find(|s| s.2 == code).map(|s| s.3)
}

pub fn printable_key_code(key: &str, code: &str) -> Option<u32> {
    let mut it = key.chars();
    let c = it.next()?;
    if it.next().is_some() {
        return None;
    }
    let us = us_key(c);
    if c.is_ascii_alphabetic() {
        return us.map(|u| u.key_code);
    }
    physical_key_code(code).or_else(|| us.filter(|u| !u.shift).map(|u| u.key_code))
}

struct Alias(
    &'static str,
    &'static str,
    Option<u32>,
    Option<&'static str>,
);
fn alias(key: &str) -> Option<Alias> {
    Some(match key.to_lowercase().as_str() {
        "enter" => Alias("Enter", "Enter", Some(13), Some("\r")),
        "tab" => Alias("Tab", "Tab", Some(9), None),
        "escape" | "esc" => Alias("Escape", "Escape", Some(27), None),
        "backspace" => Alias("Backspace", "Backspace", Some(8), None),
        "delete" => Alias("Delete", "Delete", Some(46), None),
        "space" => Alias(" ", "Space", Some(32), Some(" ")),
        "arrowup" => Alias("ArrowUp", "ArrowUp", Some(38), None),
        "arrowdown" => Alias("ArrowDown", "ArrowDown", Some(40), None),
        "arrowleft" => Alias("ArrowLeft", "ArrowLeft", Some(37), None),
        "arrowright" => Alias("ArrowRight", "ArrowRight", Some(39), None),
        "home" => Alias("Home", "Home", Some(36), None),
        "end" => Alias("End", "End", Some(35), None),
        "pageup" => Alias("PageUp", "PageUp", Some(33), None),
        "pagedown" => Alias("PageDown", "PageDown", Some(34), None),
        _ => return None,
    })
}

/// `namedKey`: key codes (and Enter/Space text) for an exact special key name, nothing otherwise.
pub fn named_key(key: &str) -> Option<KeyInfo> {
    let a = alias(key).filter(|a| a.0 == key)?;
    Some(KeyInfo {
        key: a.0.into(),
        code: a.1.into(),
        vk: a.2,
        native: mac_native(a.0),
        text: a.3.map(Into::into),
    })
}

fn mac_native(key: &str) -> Option<u32> {
    if cfg!(target_os = "macos") {
        match key {
            "ArrowUp" => Some(126),
            "ArrowDown" => Some(125),
            "Home" => Some(115),
            _ => None,
        }
    } else {
        None
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct KeyInfo {
    pub key: String,
    pub code: String,
    pub vk: Option<u32>,
    pub native: Option<u32>,
    pub text: Option<String>,
}

impl KeyInfo {
    fn merge_into(&self, m: &mut serde_json::Map<String, Value>) {
        m.insert("key".into(), json!(self.key));
        m.insert("code".into(), json!(self.code));
        if let Some(v) = self.vk {
            m.insert("windowsVirtualKeyCode".into(), json!(v));
        }
        if let Some(v) = self.native {
            m.insert("nativeVirtualKeyCode".into(), json!(v));
        }
    }
}

fn key_charset_ok(key: &str) -> bool {
    let n = key.chars().count();
    (1..=20).contains(&n)
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || "-.,/;='[]`".contains(c))
}

/// `normalizeKey` of the TS file.
pub fn normalize_key(key: &str) -> Res<KeyInfo> {
    if let Some(a) = alias(key) {
        return Ok(KeyInfo {
            key: a.0.into(),
            code: a.1.into(),
            vk: a.2,
            native: mac_native(a.0),
            text: a.3.map(Into::into),
        });
    }
    if !key_charset_ok(key) {
        return err(format!("Unsupported browser key: {key}"));
    }
    let single = key.chars().count() == 1;
    let c = key.chars().next().unwrap_or(' ');
    let upper = if single {
        key.to_uppercase()
    } else {
        key.to_string()
    };
    let us = if single { us_key(c) } else { None };
    Ok(KeyInfo {
        key: key.into(),
        code: if single && c.is_ascii_alphabetic() {
            format!("Key{upper}")
        } else {
            upper
        },
        vk: us.map(|u| u.key_code),
        native: None,
        text: None,
    })
}

pub fn modifier_name(v: &str) -> Option<&'static str> {
    match v.to_lowercase().as_str() {
        "cmd" | "command" | "meta" => Some("Meta"),
        "ctrl" | "control" => Some("Control"),
        "alt" | "option" => Some("Alt"),
        "shift" => Some("Shift"),
        _ => None,
    }
}

pub fn modifier_mask<S: AsRef<str>>(values: &[S]) -> u32 {
    let mut r = 0;
    for v in values {
        let n = modifier_name(v.as_ref()).unwrap_or(v.as_ref());
        r |= match n {
            "Alt" => 1,
            "Control" => 2,
            "Meta" => 4,
            "Shift" => SHIFT,
            _ => 0,
        };
    }
    r
}

pub async fn shortcut(s: &Sess, spec: &str) -> Res<()> {
    let mut parts: Vec<&str> = spec
        .split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() || parts.len() > 5 {
        return err("Invalid browser shortcut.");
    }
    let key = parts.pop().unwrap_or("");
    let mut mods: Vec<&'static str> = vec![];
    for p in parts {
        match modifier_name(p) {
            Some(m) => mods.push(m),
            None => return err(format!("Invalid browser shortcut: {spec}")),
        }
    }
    let info = normalize_key(key)?;
    let modifiers = modifier_mask(&mods);
    let shift_only = modifiers == SHIFT;
    let single = key.chars().count() == 1;
    let shifted = |k: &str| -> Option<String> {
        let c = k.chars().next()?;
        c.is_ascii_alphabetic()
            .then(|| c.to_ascii_uppercase().to_string())
    };
    let character: Option<String> = info.text.clone().or_else(|| {
        if single {
            if shift_only {
                shifted(key)
            } else {
                Some(key.to_string())
            }
        } else {
            None
        }
    });
    let mut key_info = info.clone();
    if shift_only
        && info.text.is_none()
        && let Some(ch) = &character
    {
        key_info.key = ch.clone();
    }
    let ev = |kind: &str, mods_now: u32, extra: Option<&str>| {
        let mut m = serde_json::Map::new();
        m.insert("type".into(), json!(kind));
        key_info.merge_into(&mut m);
        m.insert("modifiers".into(), json!(mods_now));
        if let Some(t) = extra {
            m.insert("text".into(), json!(t));
        }
        Value::Object(m)
    };
    let mut pressed: Vec<&str> = vec![];
    let mut key_down = false;
    let res: Res<()> = async {
        for m in &mods {
            let mut with: Vec<&str> = pressed.clone();
            with.push(m);
            s.call("Input.dispatchKeyEvent", json!({"type":"rawKeyDown","key":m,"code":format!("{m}Left"),"modifiers":modifier_mask(&with)})).await?;
            pressed.push(m);
        }
        s.call("Input.dispatchKeyEvent", ev("rawKeyDown", modifiers, None)).await?;
        key_down = true;
        if let Some(ch) = &character
            && (modifiers == 0 || shift_only) {
                s.call("Input.dispatchKeyEvent", ev("char", modifiers, Some(ch))).await?;
            }
        s.call("Input.dispatchKeyEvent", ev("keyUp", modifiers, None)).await?;
        key_down = false;
        Ok(())
    }
    .await;
    if key_down {
        let _ = s
            .call("Input.dispatchKeyEvent", ev("keyUp", modifiers, None))
            .await;
    }
    for m in pressed.iter().rev() {
        let _ = s
            .call(
                "Input.dispatchKeyEvent",
                json!({"type":"keyUp","key":m,"code":format!("{m}Left"),"modifiers":0}),
            )
            .await;
    }
    res
}

fn needs_insert(text: &str) -> bool {
    text.is_empty()
        || text.chars().count() > MAX_KEYED_TEXT
        || text.chars().any(|c| "\n\r([{'\"`<".contains(c))
}

/// One US-layout key as rawKeyDown, char, keyUp.
pub async fn text_key(s: &Sess, ch: char) -> Res<()> {
    let us = us_key(ch);
    let mut base = json!({"key": ch.to_string(), "code": us.as_ref().map(|u| u.code.clone()).unwrap_or_else(|| "Unidentified".into())});
    if let Some(u) = &us {
        base["windowsVirtualKeyCode"] = json!(u.key_code);
        base["modifiers"] = json!(if u.shift { SHIFT } else { 0 });
    }
    let with = |t: &str, text: bool| {
        let mut v = base.clone();
        v["type"] = json!(t);
        if text {
            v["text"] = json!(ch.to_string());
            v["unmodifiedText"] = json!(ch.to_string());
        }
        v
    };
    let mut released = false;
    let r: Res<()> = async {
        s.call("Input.dispatchKeyEvent", with("rawKeyDown", true))
            .await?;
        s.call("Input.dispatchKeyEvent", with("char", true)).await?;
        s.call("Input.dispatchKeyEvent", with("keyUp", false))
            .await?;
        released = true;
        Ok(())
    }
    .await;
    if !released {
        let _ = s.call("Input.dispatchKeyEvent", with("keyUp", false)).await;
    }
    r
}

/// Short plain text goes in as keys (so pages see key events); anything else uses insertText.
pub async fn type_text(s: &Sess, text: &str) -> Res<()> {
    if needs_insert(text) {
        s.call("Input.insertText", json!({"text": text})).await?;
        return Ok(());
    }
    let mut pending = String::new();
    for ch in text.chars() {
        if us_key(ch).is_none() {
            pending.push(ch);
            continue;
        }
        if !pending.is_empty() {
            s.call(
                "Input.insertText",
                json!({"text": std::mem::take(&mut pending)}),
            )
            .await?;
        }
        text_key(s, ch).await?;
    }
    if !pending.is_empty() {
        s.call("Input.insertText", json!({"text": pending})).await?;
    }
    Ok(())
}

/// Press a named key or shortcut ("Enter", "Control+a").
pub async fn press(s: &Sess, spec: &str) -> Res<()> {
    shortcut(s, spec).await
}

// ---------- node actions ----------

/// Centre of the first content quad, after scrolling the node into view.
pub async fn node_center(s: &Sess, backend_node_id: i64) -> Res<Point> {
    let _ = s
        .call(
            "DOM.scrollIntoViewIfNeeded",
            json!({"backendNodeId": backend_node_id}),
        )
        .await;
    let q = s
        .call(
            "DOM.getContentQuads",
            json!({"backendNodeId": backend_node_id}),
        )
        .await?;
    let quad: Vec<f64> = q["quads"][0]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default();
    if quad.len() < 8 {
        return err("The element has no visible box.");
    }
    Ok(Point {
        x: (quad[0] + quad[2] + quad[4] + quad[6]) / 4.0,
        y: (quad[1] + quad[3] + quad[5] + quad[7]) / 4.0,
    })
}

pub async fn focus_node(s: &Sess, backend_node_id: i64) -> Res<()> {
    s.call("DOM.focus", json!({"backendNodeId": backend_node_id}))
        .await?;
    Ok(())
}

/// Focus a text target and place the selection like TS: whole content (replace) or caret at the end.
pub async fn prepare_text_target(s: &Sess, backend_node_id: i64, replace: bool) -> Res<()> {
    focus_node(s, backend_node_id).await?;
    let obj = s
        .call("DOM.resolveNode", json!({"backendNodeId": backend_node_id}))
        .await?;
    let oid = obj["object"]["objectId"].as_str().unwrap_or("").to_string();
    if oid.is_empty() {
        return err("The element is gone.");
    }
    let r = s
        .call(
            "Runtime.callFunctionOn",
            json!({"objectId": oid, "returnByValue": true, "arguments": [{"value": if replace { "replace" } else { "append" }}],
              "functionDeclaration": "function(mode) { if (!('value' in this) && !this.isContentEditable) throw new Error('Target does not accept text.'); if (mode === 'replace') { if ('select' in this && typeof this.select === 'function') this.select(); else { const selection = this.ownerDocument.getSelection(); const range = this.ownerDocument.createRange(); range.selectNodeContents(this); selection.removeAllRanges(); selection.addRange(range); } } else if ('value' in this && typeof this.setSelectionRange === 'function') { const tag = this.localName; const selectable = tag === 'textarea' || (tag === 'input' && ['text', 'search', 'tel', 'url', 'password'].includes(this.type)); if (!selectable) return true; const end = String(this.value).length; this.setSelectionRange(end, end); } else if (this.isContentEditable) { const selection = this.ownerDocument.getSelection(); const range = this.ownerDocument.createRange(); range.selectNodeContents(this); range.collapse(false); selection.removeAllRanges(); selection.addRange(range); } return false; }"}),
        )
        .await;
    let _ = s
        .call("Runtime.releaseObject", json!({"objectId": oid}))
        .await;
    let r = r?;
    if let Some(e) = r.get("exceptionDetails") {
        return err(e["exception"]["description"]
            .as_str()
            .unwrap_or("The element does not accept text.")
            .lines()
            .next()
            .unwrap_or("")
            .replace("Error: ", ""));
    }
    Ok(())
}

/// The option plan of `selectOption` (TS `BrowserCdp.selectOption`): which options are wanted, the typeahead cycle and the
/// select's place. The texts of the thrown errors are the TS ones.
const SELECT_PLAN: &str = "function(values) {
  if (this.localName !== 'select') throw new Error('Target is not a select element.');
  if (!this.multiple && values.length > 1) throw new Error('A single-select accepts only one requested value.');
  const desiredIndices = [];
  const enabledIndices = [];
  for (let index = 0; index < this.options.length; index++) {
    const option = this.options[index];
    const disabled = option.disabled || option.parentElement?.disabled === true;
    if (!disabled) enabledIndices.push(index);
  }
  for (const value of values) {
    const valueMatches = Array.from(this.options, (option, index) => option.value === value ? index : -1)
      .filter(index => index >= 0);
    const textMatches = valueMatches.length > 0 ? [] :
      Array.from(this.options, (option, index) => option.label === value || option.text === value ? index : -1)
        .filter(index => index >= 0);
    const matches = valueMatches.length > 0 ? valueMatches : textMatches;
    if (matches.length === 0) throw new Error('One or more requested options do not exist.');
    if (matches.length > 1) throw new Error('A requested option is ambiguous. Use a unique option value.');
    const option = this.options[matches[0]];
    if (option.disabled || option.parentElement?.disabled === true) {
      throw new Error('A requested option is disabled.');
    }
    desiredIndices.push(matches[0]);
  }
  const uniqueDesiredIndices = [...new Set(desiredIndices)];
  const desiredIndex = uniqueDesiredIndices[0];
  const desiredLabel = desiredIndex === undefined ? '' : this.options[desiredIndex].label || this.options[desiredIndex].text;
  const desiredInitial = Array.from(desiredLabel)[0]?.toLocaleLowerCase() || '';
  const typeaheadCycleIndices = desiredInitial === '' ? [] : enabledIndices.filter(index =>
    (this.options[index].label || this.options[index].text).toLocaleLowerCase().startsWith(desiredInitial));
  const box = this.getBoundingClientRect();
  return {
    multiple: this.multiple,
    desiredIndices: this.multiple ? uniqueDesiredIndices : uniqueDesiredIndices.slice(0, 1),
    desiredLabel,
    selectedIndex: this.selectedIndex,
    typeaheadCycleIndices,
    enabledIndices,
    labels: Array.from(this.options, option => option.label || option.text),
    center: { x: box.left + box.width / 2, y: box.top + box.height / 2 },
  };
}";

/// TS `#replacementSelectEffect`: the single-select that took the place of a select the page replaced while it was being
/// chosen (same option labels, under the old centre point). Runs on the select's document.
const SELECT_REPLACEMENT: &str = "function(labels, x, y) {
  const candidates = Array.from(this.querySelectorAll('select')).filter(select =>
    !select.multiple && select.options.length === labels.length &&
    Array.from(select.options).every((option, index) => (option.label || option.text) === labels[index]));
  return candidates.find(select => {
    const box = select.getBoundingClientRect();
    return x >= box.left && x <= box.right && y >= box.top && y <= box.bottom;
  }) ?? null;
}";

/// The first line of a thrown page error without the `Error: ` prefix.
fn page_error(details: &Value, fallback: &str) -> String {
    let text = details["exception"]["description"].as_str().or_else(|| details["text"].as_str()).unwrap_or(fallback);
    let line = text.lines().next().unwrap_or(fallback);
    line.strip_prefix("Error: ").unwrap_or(line).to_string()
}

/// `callOnNode`: a function on the node in its own world; the result by value, or the page's error.
async fn call_on_node(s: &Sess, backend_node_id: i64, function: &str, arguments: Value) -> Res<Value> {
    let obj = s.call("DOM.resolveNode", json!({"backendNodeId": backend_node_id})).await?;
    let Some(oid) = obj["object"]["objectId"].as_str().map(String::from) else {
        return err("The element is gone.");
    };
    let r = s
        .call("Runtime.callFunctionOn", json!({"objectId": oid, "returnByValue": true, "arguments": arguments, "functionDeclaration": function}))
        .await;
    let _ = s.call("Runtime.releaseObject", json!({"objectId": oid})).await;
    let r = r?;
    if let Some(e) = r.get("exceptionDetails") {
        return err(page_error(e, "The page call failed."));
    }
    Ok(r["result"]["value"].clone())
}

/// A function on the node that returns a node: its backend id (`None` for `null`).
async fn node_of(s: &Sess, backend_node_id: i64, function: &str, arguments: Value) -> Res<Option<i64>> {
    let obj = s.call("DOM.resolveNode", json!({"backendNodeId": backend_node_id})).await?;
    let Some(oid) = obj["object"]["objectId"].as_str().map(String::from) else {
        return Ok(None);
    };
    let r = s.call("Runtime.callFunctionOn", json!({"objectId": oid, "returnByValue": false, "arguments": arguments, "functionDeclaration": function})).await;
    let _ = s.call("Runtime.releaseObject", json!({"objectId": oid})).await;
    let r = r?;
    let Some(found) = r["result"]["objectId"].as_str().map(String::from) else {
        return Ok(None);
    };
    let described = s.call("DOM.describeNode", json!({"objectId": found, "depth": 0})).await;
    let _ = s.call("Runtime.releaseObject", json!({"objectId": found})).await;
    Ok(described?["node"]["backendNodeId"].as_i64().filter(|id| *id != 0))
}

fn numbers(v: &Value) -> Vec<i64> {
    v.as_array().map(|a| a.iter().filter_map(Value::as_i64).collect()).unwrap_or_default()
}

/// The order of the press keys: the typeahead initial, or Home then one ArrowDown per enabled option before the wanted
/// one (an option with no label).
#[derive(Debug, PartialEq)]
pub enum SelectKeys {
    /// Already selected.
    None,
    /// Type the initial until the wanted option is selected (at most once per option of the cycle).
    Typeahead { initial: char, presses: usize },
    /// `Home`, then `ArrowDown` this many times.
    Arrows(usize),
}

/// TS `selectOption` keyboard plan of a single-select.
pub fn select_keys(desired: i64, selected: i64, enabled: &[i64], cycle: &[i64], label: &str) -> Res<SelectKeys> {
    if desired == selected {
        return Ok(SelectKeys::None);
    }
    if !cycle.is_empty() {
        if !cycle.contains(&desired) {
            return err("Select target returned an invalid typeahead navigation plan.");
        }
        let Some(initial) = label.chars().next() else { return err("Select target returned an empty typeahead key.") };
        return Ok(SelectKeys::Typeahead { initial, presses: cycle.len() });
    }
    Ok(SelectKeys::Arrows(enabled.iter().position(|i| *i == desired).unwrap_or(0)))
}

/// `selectOption` of TS (`BrowserCdp.selectOption`): the options are chosen as a person does, so the page sees the
/// keys and clicks. A single-select gets the focus and the typeahead initial of the wanted option (each press moves to
/// the next option with that initial; a select that the page replaces meanwhile is followed), or `Home` and arrow keys
/// for an option with no label; a multi-select gets a click on each wanted option (the next ones with Meta on macOS,
/// Control elsewhere). The result is checked. Returns the values of the selected options.
pub async fn select_options(s: &Sess, backend_node_id: i64, wanted: &[String]) -> Res<Vec<String>> {
    let deadline = crate::target::current_deadline();
    let plan = call_on_node(s, backend_node_id, SELECT_PLAN, json!([{"value": wanted}])).await?;
    let Some(multiple) = plan["multiple"].as_bool() else { return err("Select target returned an invalid option plan.") };
    let mut desired = numbers(&plan["desiredIndices"]);
    if multiple {
        desired.sort_unstable();
    }
    let enabled = numbers(&plan["enabledIndices"]);
    let Some(&first) = desired.first() else { return err("Select target returned an invalid option plan.") };
    if desired.iter().any(|i| !enabled.contains(i)) {
        return err("Select target returned an invalid option plan.");
    }
    crate::target::assert_before(deadline)?;
    focus_node(s, backend_node_id).await?;
    let mut select = backend_node_id;
    if !multiple {
        let (Some(label), Some(selected)) = (plan["desiredLabel"].as_str(), plan["selectedIndex"].as_i64()) else {
            return err("Select target returned an invalid keyboard navigation plan.");
        };
        match select_keys(first, selected, &enabled, &numbers(&plan["typeaheadCycleIndices"]), label)? {
            SelectKeys::None => {}
            SelectKeys::Typeahead { initial, presses: cycle } => {
                call_on_node(s, backend_node_id, "function() { this.blur(); }", json!([])).await?;
                focus_node(s, backend_node_id).await?;
                let document = node_of(s, backend_node_id, "function() { return this.ownerDocument; }", json!([])).await?;
                let labels = plan["labels"].clone();
                let (x, y) = (plan["center"]["x"].as_f64().unwrap_or(0.0), plan["center"]["y"].as_f64().unwrap_or(0.0));
                let mut presses = 0;
                for _ in 0..=2 * cycle + 1 {
                    let state = call_on_node(s, select, "function() { return { connected: this.isConnected, selectedIndex: this.selectedIndex }; }", json!([]))
                        .await
                        .unwrap_or(Value::Null);
                    if state["connected"] != json!(true) {
                        let Some(document) = document else { break };
                        let replacement = node_of(s, document, SELECT_REPLACEMENT, json!([{"value": labels}, {"value": x}, {"value": y}])).await?;
                        let Some(replacement) = replacement else { break };
                        select = replacement;
                        focus_node(s, select).await?;
                        continue;
                    }
                    if state["selectedIndex"].as_i64() == Some(first) || presses == cycle {
                        break;
                    }
                    crate::target::assert_before(deadline)?;
                    text_key(s, initial).await?;
                    presses += 1;
                }
            }
            SelectKeys::Arrows(rank) => {
                shortcut(s, "Home").await?;
                for _ in 0..rank {
                    shortcut(s, "ArrowDown").await?;
                }
            }
        }
    } else {
        let additive = if cfg!(target_os = "macos") { "Meta" } else { "Control" };
        for (n, index) in desired.iter().enumerate() {
            let found = node_of(s, backend_node_id, "function(index) { return this.options[index] ?? null; }", json!([{"value": index}])).await?;
            let Some(option) = found else { return err("Requested select option is no longer available.") };
            let at = option_point(s, option).await?;
            let modifiers = if n == 0 { 0 } else { modifier_mask(&[additive]) };
            for kind in ["mousePressed", "mouseReleased"] {
                s.call("Input.dispatchMouseEvent", json!({"type": kind, "x": at.x, "y": at.y, "button": "left", "clickCount": 1, "modifiers": modifiers}))
                    .await?;
            }
        }
    }
    let chosen = call_on_node(
        s,
        select,
        "function() { return { indices: Array.from(this.options, (option, index) => option.selected ? index : -1).filter(index => index >= 0), values: Array.from(this.selectedOptions, option => option.value) }; }",
        json!([]),
    )
    .await?;
    let indices = numbers(&chosen["indices"]);
    if indices != desired {
        let unreachable = if !multiple && plan["desiredLabel"] == json!("") {
            " An option with no label can only be reached by keyboard where a closed select honours arrow keys, which macOS does not."
        } else {
            ""
        };
        let join = |v: &[i64]| v.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        return err(format!(
            "Native select interaction did not produce the requested selection (expected {}, got {}).{unreachable}",
            join(&desired),
            join(&indices)
        ));
    }
    Ok(chosen["values"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default())
}

/// TS `#elementPointEffect` without the hit test: the centre of the node's box, clipped to the viewport.
async fn option_point(s: &Sess, backend_node_id: i64) -> Res<Point> {
    let _ = s.call("DOM.scrollIntoViewIfNeeded", json!({"backendNodeId": backend_node_id})).await;
    let model = s.call("DOM.getBoxModel", json!({"backendNodeId": backend_node_id})).await?;
    let quad: Vec<f64> = model["model"]["content"].as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
    if quad.len() < 8 {
        return err("Element has no visible clickable bounds.");
    }
    let metrics = s.call("Page.getLayoutMetrics", json!({})).await?;
    let width = metrics["cssLayoutViewport"]["clientWidth"].as_f64().unwrap_or(0.0);
    let height = metrics["cssLayoutViewport"]["clientHeight"].as_f64().unwrap_or(0.0);
    let xs = [quad[0], quad[2], quad[4], quad[6]];
    let ys = [quad[1], quad[3], quad[5], quad[7]];
    let left = xs.iter().copied().fold(f64::INFINITY, f64::min).max(0.0);
    let right = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max).min(width - 1.0);
    let top = ys.iter().copied().fold(f64::INFINITY, f64::min).max(0.0);
    let bottom = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max).min(height - 1.0);
    if width <= 0.0 || height <= 0.0 || right < left || bottom < top {
        return err("Element has no visible clickable bounds.");
    }
    Ok(Point { x: (left + right) / 2.0, y: (top + bottom) / 2.0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_match_ts_tables() {
        let a = normalize_key("Enter").unwrap();
        assert_eq!(
            (a.key.as_str(), a.vk, a.text.as_deref()),
            ("Enter", Some(13), Some("\r"))
        );
        assert_eq!(normalize_key("esc").unwrap().code, "Escape");
        let k = normalize_key("a").unwrap();
        assert_eq!((k.code.as_str(), k.vk), ("KeyA", Some(65)));
        assert!(normalize_key("bad key!").is_err());
        assert_eq!(printable_key_code("A", "KeyA"), Some(65));
        assert_eq!(printable_key_code("!", "Digit1"), Some(49));
        assert_eq!(printable_key_code("ab", ""), None);
        assert_eq!(
            us_key('?').unwrap(),
            UsKey {
                code: "Slash".into(),
                key_code: 191,
                shift: true
            }
        );
    }

    #[test]
    fn modifier_masks() {
        assert_eq!(modifier_mask(&["ctrl", "Shift"]), 2 | 8);
        assert_eq!(modifier_mask(&["cmd", "option"]), 4 | 1);
    }

    #[test]
    fn pointer_path_ends_at_target_and_has_four_points() {
        let mut j = Jitter::fixed(7);
        let p = pointer_path(
            Some(Point { x: 500.0, y: 500.0 }),
            Point { x: 100.0, y: 100.0 },
            &mut j,
        );
        assert_eq!(p.len(), 4);
        assert_eq!(*p.last().unwrap(), Point { x: 100.0, y: 100.0 });
        // first point is within MAX_POINTER_PATH of the target
        assert!((p[0].x - 100.0).hypot(p[0].y - 100.0) <= 160.0 + 20.0);
        let q = pointer_path(None, Point { x: 10.0, y: 10.0 }, &mut j);
        assert!(q.iter().all(|p| p.x >= 0.0 && p.y >= 0.0));
    }

    #[test]
    fn insert_rules() {
        assert!(needs_insert(""));
        assert!(needs_insert("a\nb"));
        assert!(needs_insert("f(x)"));
        assert!(!needs_insert("hello world"));
        assert!(needs_insert(&"a".repeat(129)));
    }
}
