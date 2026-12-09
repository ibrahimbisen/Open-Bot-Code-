//! `browser-tool-input.ts`: the repair of the arguments a model gives a browser tool, before the schema parse.
//! Wrapped calls (`{ name, arguments }`), snake_case keys, string and kind-less targets, refs copied with their
//! snapshot line, `css >> nth=` selectors, `type` with `replace`/`clear`, `wait_for` state aliases and conditions,
//! and `fill_fields` with `value` and without `revision`. The secret and vault tools are left as given.
//!
//! The regexes of the TypeScript are matched by hand, with JS `\s` and `trim` ([`is_js_space`]); a lookup with a
//! key the model chose reads `Object.prototype` the way a plain JS object does ([`property`]).

use super::js::{Js, JsObj};
use crate::js_text::{is_js_space, js_trim};

/// `WAIT_STATES`.
const WAIT_STATES: [(&str, &str); 7] = [
    ("networkidle", "dom-quiet"),
    ("networkidle0", "dom-quiet"),
    ("networkidle2", "dom-quiet"),
    ("idle", "dom-quiet"),
    ("quiet", "dom-quiet"),
    ("complete", "load"),
    ("interactive", "domcontentloaded"),
];

/// `TARGET_WAIT_STATES`.
const TARGET_WAIT_STATES: [&str; 2] = ["visible", "attached"];

/// `SECRET_TOOLS`: their arguments are not repaired.
const SECRET_TOOLS: [&str; 7] = [
    "submit_secret",
    "fill_card",
    "list_logins",
    "list_vault_items",
    "save_vault_item",
    "request_vault_item",
    "delete_vault_item",
];

/// `TARGET_TOOLS`: a `ref` without a `target` becomes the target.
const TARGET_TOOLS: [&str; 9] = [
    "click",
    "type",
    "press",
    "hover",
    "scroll",
    "select_option",
    "set_checked",
    "upload_files",
    "wait_for",
];

/// The methods of `Object.prototype` (V8 and JavaScriptCore have the same set).
const OBJECT_PROTOTYPE_METHODS: [&str; 11] = [
    "constructor",
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toString",
    "valueOf",
    "toLocaleString",
];

/// `object[key]` of a plain JS object: its own property, else what `Object.prototype` has under that key (a method,
/// or the prototype itself for `__proto__`), else `undefined`.
pub fn property(object: &JsObj, key: &str) -> Js {
    if let Some(value) = object.get(key) {
        return value.clone();
    }
    if key == "__proto__" {
        // `Object.prototype`: an object without own enumerable keys.
        return Js::Obj(JsObj::new());
    }
    if OBJECT_PROTOTYPE_METHODS.contains(&key) {
        return Js::Func;
    }
    Js::Undefined
}

/// A leading run of ASCII digits (`\d+`) and the rest.
fn split_digits(text: &str) -> Option<(&str, &str)> {
    let end = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    (end > 0).then(|| text.split_at(end))
}

/// `(\d+):[^:\s]+:` at the start of `text`: the first digits and what follows the second colon.
fn ref_head(text: &str) -> Option<(&str, &str)> {
    let (digits, rest) = split_digits(text)?;
    let rest = rest.strip_prefix(':')?;
    let end = rest
        .find(|c: char| c == ':' || is_js_space(c))
        .unwrap_or(rest.len());
    if end == 0 {
        return None;
    }
    Some((digits, rest[end..].strip_prefix(':')?))
}

/// `REF` (`/^(\d+):[^:\s]+:\d+$/u`): the first digits (the revision) of a whole ref.
pub fn ref_revision(text: &str) -> Option<&str> {
    let (digits, rest) = ref_head(text)?;
    let (_, tail) = split_digits(rest)?;
    tail.is_empty().then_some(digits)
}

/// `REF_LINE` (`/^(\d+:[^:\s]+:\d+)\s/u`): the ref at the start of a snapshot line.
fn ref_line(text: &str) -> Option<&str> {
    let (_, rest) = ref_head(text)?;
    let (_, tail) = split_digits(rest)?;
    tail.chars().next().filter(|c| is_js_space(*c))?;
    Some(&text[..text.len() - tail.len()])
}

/// `CSS_PREFIX` (`/^css:?\s+(.+)$/su`): the selector after `css`, `css:`.
fn css_prefix(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("css")?;
    let rest = rest.strip_prefix(':').unwrap_or(rest);
    let selector = rest.trim_start_matches(is_js_space);
    let spaces = &rest[..rest.len() - selector.len()];
    if spaces.is_empty() {
        return None;
    }
    if !selector.is_empty() {
        return Some(selector);
    }
    // `\s+` gives its last character back to `(.+)`.
    let last = spaces.chars().last()?;
    (spaces.chars().count() >= 2).then(|| &rest[rest.len() - last.len_utf8()..])
}

/// `ROLE_LINE` (`/^([a-z]+) "(.+)"$/u`): the role and the name of a snapshot line (`.` stops at a line break).
fn role_line(text: &str) -> Option<(&str, &str)> {
    let end = text
        .find(|c: char| !c.is_ascii_lowercase())
        .unwrap_or(text.len());
    if end == 0 {
        return None;
    }
    let name = text[end..].strip_prefix(" \"")?.strip_suffix('"')?;
    let breaks = |c: char| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}');
    (!name.is_empty() && !name.contains(breaks)).then(|| (&text[..end], name))
}

/// `CSS_NTH` (`/^(.+?)\s*>>\s*nth=(\d+)$/su`): the selector and the index of `selector >> nth=N`.
fn css_nth(text: &str) -> Option<(&str, &str)> {
    let start = text.len() - text.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let digits = &text[text.len() - start..];
    if digits.is_empty() {
        return None;
    }
    let before = text[..text.len() - digits.len()].strip_suffix("nth=")?;
    let before = before.trim_end_matches(is_js_space).strip_suffix(">>")?;
    // The lazy `(.+?)` ends where the spaces before `>>` begin, but takes at least one character.
    let selector = before.trim_end_matches(is_js_space);
    if !selector.is_empty() {
        return Some((selector, digits));
    }
    let first = before.chars().next()?;
    Some((&before[..first.len_utf8()], digits))
}

/// `Number(digits)` of a run of ASCII digits (a long run is `Infinity`).
fn digits_number(digits: &str) -> f64 {
    digits.parse::<f64>().unwrap_or(f64::NAN)
}

/// `refTarget(ref)`.
fn ref_target(reference: &str, revision: &str) -> Js {
    let mut target = JsObj::new();
    target.set("kind", Js::Str("ref".into()));
    target.set("ref", Js::Str(reference.into()));
    target.set("revision", Js::Num(digits_number(revision)));
    Js::Obj(target)
}

fn css_target(selector: &str) -> Js {
    let mut target = JsObj::new();
    target.set("kind", Js::Str("css".into()));
    target.set("selector", Js::Str(selector.into()));
    Js::Obj(target)
}

/// `targetForm(value)`.
fn target_form(value: &Js) -> Option<Js> {
    let target = match value {
        Js::Str(text) => {
            let text = js_trim(text);
            if let Some(revision) = ref_revision(text) {
                return Some(ref_target(text, revision));
            }
            if let Some(line) = ref_line(text) {
                return Some(ref_target(line, ref_revision(line).unwrap_or_default()));
            }
            if let Some(selector) = css_prefix(text) {
                return Some(css_target(selector));
            }
            if let Some((role, name)) = role_line(text) {
                let mut target = JsObj::new();
                target.set("kind", Js::Str("role".into()));
                target.set("role", Js::Str(role.into()));
                target.set("name", Js::Str(name.into()));
                return Some(Js::Obj(target));
            }
            return Some(css_target(text));
        }
        Js::Obj(object) => object,
        _ => return None,
    };
    let mut target = target.clone();
    if target.at("kind").is_undefined() {
        let selector = target.at("selector").clone();
        let css_or_selector = if selector.is_nullish() {
            target.at("css").clone()
        } else {
            selector
        };
        let kind = if matches!(target.at("ref"), Js::Str(_)) {
            Some("ref")
        } else if matches!(css_or_selector, Js::Str(_)) {
            target = target.without(&["css", "selector"]);
            target.set("kind", Js::Str("css".into()));
            target.set("selector", css_or_selector);
            None
        } else if matches!(target.at("role"), Js::Str(_)) {
            Some("role")
        } else if matches!(target.at("text"), Js::Str(_)) {
            Some("text")
        } else if matches!((target.at("x"), target.at("y")), (Js::Num(_), Js::Num(_))) {
            Some("point")
        } else {
            None
        };
        if let Some(kind) = kind {
            target.set("kind", Js::Str(kind.into()));
        }
    }
    if target.at("kind").as_str() == Some("ref")
        && let Js::Str(given) = target.at("ref").clone()
    {
        let trimmed = js_trim(&given);
        let reference = ref_line(trimmed).unwrap_or(trimmed);
        if let Some(revision) = ref_revision(reference) {
            let revision = match target.at("revision") {
                known if !known.is_nullish() => known.clone(),
                _ => Js::Num(digits_number(revision)),
            };
            target.set("ref", Js::Str(reference.into()));
            target.set("revision", revision);
        }
    }
    if target.at("kind").as_str() == Some("role")
        && let Js::Obj(record) = target.at("name").clone()
    {
        let exact = property(&record, "exact");
        target.set("name", property(&record, "name"));
        if !exact.is_undefined() {
            target.set("exact", exact);
        }
    }
    Some(Js::Obj(target))
}

/// `repairTarget(value)`: [`target_form`], then `selector >> nth=N` split into `selector` and `nth`.
fn repair_target(value: &Js) -> Option<Js> {
    let target = target_form(value)?;
    let Js::Obj(object) = &target else {
        return Some(target);
    };
    let Js::Str(selector) = object.at("selector") else {
        return Some(target);
    };
    if object.at("kind").as_str() != Some("css") || !object.at("nth").is_undefined() {
        return Some(target);
    }
    let Some((selector, nth)) = css_nth(js_trim(selector)) else {
        return Some(target);
    };
    let mut out = object.clone();
    out.set("selector", Js::Str(selector.into()));
    out.set("nth", Js::Num(digits_number(nth)));
    Some(Js::Obj(out))
}

/// `key.replace(/_([a-z])/gu, (_, letter) => letter.toUpperCase())`.
fn camel_case(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    let mut chars = key.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '_'
            && let Some(next) = chars.peek().copied().filter(char::is_ascii_lowercase)
        {
            out.push(next.to_ascii_uppercase());
            chars.next();
            continue;
        }
        out.push(c);
    }
    out
}

/// `WAIT_STATES[state] ?? state`.
fn wait_state(state: &str) -> Js {
    if let Some((_, mapped)) = WAIT_STATES.iter().find(|(alias, _)| *alias == state) {
        return Js::Str((*mapped).into());
    }
    match property(&JsObj::new(), state) {
        Js::Undefined => Js::Str(state.into()),
        inherited => inherited,
    }
}

/// `repairFields(tool, fields)`.
fn repair_fields(tool: &str, fields: &JsObj) -> JsObj {
    let mut args = fields.clone();
    if TARGET_TOOLS.contains(&tool)
        && args.at("target").is_undefined()
        && matches!(args.at("ref"), Js::Str(_))
    {
        let reference = args.at("ref").clone();
        args = args.without(&["ref"]);
        args.set("target", reference);
    }
    for key in ["target", "source", "submitTarget"] {
        let value = args.at(key).clone();
        if !value.is_undefined() {
            args.set(key, repair_target(&value).unwrap_or(value));
        }
    }
    match args.at("targets").clone() {
        Js::Arr(items) => {
            let items = items
                .into_iter()
                .map(|value| repair_target(&value).unwrap_or(value))
                .collect();
            args.set("targets", Js::Arr(items));
        }
        Js::Obj(named) => {
            let mut out = JsObj::new();
            for (key, value) in named.entries() {
                out.set(key, repair_target(value).unwrap_or_else(|| value.clone()));
            }
            args.set("targets", Js::Obj(out));
        }
        _ => {}
    }
    if tool == "type" && args.at("mode").is_undefined() {
        let replace = args.at("replace").clone();
        let flag = if matches!(replace, Js::Bool(_)) {
            replace
        } else {
            args.at("clear").clone()
        };
        if let Js::Bool(flag) = flag {
            args = args.without(&["replace", "clear"]);
            args.set(
                "mode",
                Js::Str(if flag { "replace" } else { "append" }.into()),
            );
        }
    }
    if tool == "wait_for" {
        let state = args.at("state").clone();
        let condition = args.at("condition").clone();
        let mut rest = args.without(&["snapshot", "state", "condition"]);
        let redundant =
            matches!(&condition, Js::Str(name) if !property(&rest, name).is_undefined());
        if !redundant && !condition.is_undefined() {
            rest.set("condition", condition);
        }
        let mapped = match &state {
            Js::Str(state) => wait_state(state),
            other => other.clone(),
        };
        let target_state = !rest.at("target").is_undefined()
            && TARGET_WAIT_STATES.contains(&mapped.to_js_string().as_str());
        if !mapped.is_undefined() && !target_state {
            rest.set("state", mapped);
        }
        args = rest;
    }
    if tool == "fill_fields"
        && let Js::Arr(list) = args.at("fields").clone()
    {
        let list: Vec<Js> = list
            .into_iter()
            .map(|field| match &field {
                Js::Obj(object)
                    if object.at("text").is_undefined()
                        && matches!(object.at("value"), Js::Str(_)) =>
                {
                    let value = object.at("value").clone();
                    let mut rest = object.without(&["value"]);
                    rest.set("text", value);
                    Js::Obj(rest)
                }
                _ => field,
            })
            .collect();
        let mut revisions: Vec<Option<&str>> = Vec::new();
        for field in &list {
            let revision = match field {
                Js::Obj(object) => object.at("ref").as_str().and_then(ref_revision),
                _ => None,
            };
            if !revisions.contains(&revision) {
                revisions.push(revision);
            }
        }
        let only = match revisions.as_slice() {
            [Some(only)] => Some(digits_number(only)),
            _ => None,
        };
        args.set("fields", Js::Arr(list.clone()));
        if args.at("revision").is_undefined()
            && let Some(only) = only
        {
            args.set("revision", Js::Num(only));
        }
    }
    args
}

/// `repairBrowserToolInput(tool, value).value`.
pub fn repair_browser_tool_input(tool: &str, value: &Js) -> Js {
    let Js::Obj(object) = value else {
        return value.clone();
    };
    if SECRET_TOOLS.contains(&tool) {
        return value.clone();
    }
    let mut args = object.clone();
    let unwrapped = match (args.at("arguments"), args.at("name")) {
        (Js::Obj(wrapped), Js::Str(name))
            if (name == tool || name.ends_with(&format!(".{tool}")))
                && args
                    .keys()
                    .iter()
                    .all(|key| matches!(*key, "name" | "tool" | "arguments")) =>
        {
            Some(wrapped.clone())
        }
        _ => None,
    };
    if let Some(wrapped) = unwrapped {
        args = wrapped;
    }
    if args.keys().iter().any(|key| key.contains('_')) {
        let mut out = JsObj::new();
        for (key, value) in args.entries() {
            let camel = camel_case(key);
            let name = if camel != key && property(&args, &camel).is_undefined() {
                camel
            } else {
                key.to_string()
            };
            out.set(name, value.clone());
        }
        args = out;
    }
    if tool == "open" && !args.at("tabId").is_undefined() {
        args = args.without(&["tabId"]);
    }
    Js::Obj(repair_fields(tool, &args))
}

/// `repairBrowserStep(step)`.
pub fn repair_browser_step(step: &JsObj) -> JsObj {
    match step.at("action") {
        Js::Str(action) => repair_fields(action, step),
        _ => step.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ref_patterns() {
        assert_eq!(ref_revision("12:main:3"), Some("12"));
        assert_eq!(ref_revision("12:main:3 x"), None);
        assert_eq!(ref_revision("1::5"), None);
        assert_eq!(ref_revision("1:a b:5"), None);
        assert_eq!(ref_line("12:main:3 button \"Go\""), Some("12:main:3"));
        assert_eq!(ref_line("12:main:3"), None);
        assert_eq!(ref_line("12:main:3x y"), None);
    }

    #[test]
    fn css_patterns() {
        assert_eq!(css_prefix("css: .a .b"), Some(".a .b"));
        assert_eq!(css_prefix("css .item"), Some(".item"));
        assert_eq!(css_prefix("css:x"), None);
        assert_eq!(css_prefix("cssx y"), None);
        assert_eq!(css_prefix("css:  "), Some(" "));
        assert_eq!(css_nth("button >> nth=2"), Some(("button", "2")));
        assert_eq!(css_nth("a >> b >> nth=12"), Some(("a >> b", "12")));
        assert_eq!(css_nth("a>>> nth=1"), Some(("a>", "1")));
        assert_eq!(css_nth(">> nth=1"), None);
        assert_eq!(css_nth("  >> nth=1"), Some((" ", "1")));
        assert_eq!(css_nth("a >> nth="), None);
        assert_eq!(css_nth("a >> nth=1x"), None);
    }

    #[test]
    fn role_lines() {
        assert_eq!(role_line("button \"Save\""), Some(("button", "Save")));
        assert_eq!(role_line("link \"\""), None);
        assert_eq!(role_line("link \"a\"b\""), Some(("link", "a\"b")));
        assert_eq!(role_line("link \"a\nb\""), None);
        assert_eq!(role_line("Link \"a\""), None);
    }

    #[test]
    fn snake_case_keys() {
        assert_eq!(camel_case("tab_id"), "tabId");
        assert_eq!(camel_case("a__b"), "a_B");
        assert_eq!(camel_case("_x"), "X");
        assert_eq!(camel_case("x_"), "x_");
        assert_eq!(camel_case("x_Y"), "x_Y");
        assert_eq!(camel_case("time_out_ms"), "timeOutMs");
    }
}
