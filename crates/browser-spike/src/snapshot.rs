//! Port of src/backend/browser-cdp-snapshot.ts (main frame + same-origin iframes, strict pass).
//! Not ported: cross-origin frame contexts, drawn-only fallback pass, card scrub, ref scheme.
use crate::{Res, cdp::Cdp};
use futures_util::future::join_all;
use serde_json::{Value, json};

const MAX_ELEMENTS: usize = 200;
const MAX_CANDIDATES: usize = 400;
const MAX_NODES: usize = 10_000;
const MAX_TEXT: usize = 20_000;
const ROLES: &[&str] = &[
    "button", "checkbox", "combobox", "link", "listbox", "menuitem", "menuitemcheckbox", "menuitemradio", "option",
    "radio", "searchbox", "slider", "spinbutton", "switch", "tab", "textbox", "treeitem",
];
const SVG_RES: &str = r#"["clipPath","defs","filter","linearGradient","marker","mask","pattern","radialGradient","symbol"]"#;

fn skip_hidden(strict: bool) -> String {
    r#"{ acceptNode: node => {
  if (node.nodeType !== 1) return NodeFilter.FILTER_ACCEPT;
  if (scanned >= __MAX__) return NodeFilter.FILTER_ACCEPT;
  let hidden = node.namespaceURI === 'http://www.w3.org/2000/svg' && __SVG__.includes(node.localName);
  hidden ||= Element.prototype.hasAttribute.call(node, 'hidden') || (true && Element.prototype.hasAttribute.call(node, 'inert')) || (__STRICT__ && String(node.getAttribute('aria-hidden')).toLowerCase() === 'true');
  if (!hidden) {
    const style = node.ownerDocument.defaultView?.getComputedStyle(node);
    hidden = !style || style.display === 'none' || style.visibility === 'hidden' || style.visibility === 'collapse' || style.contentVisibility === 'hidden' || (__STRICT__ && style.opacity === '0');
  }
  if (hidden) { scanned++; return NodeFilter.FILTER_REJECT; }
  return NodeFilter.FILTER_ACCEPT;
} }"#
        .replace("__MAX__", &MAX_NODES.to_string())
        .replace("__SVG__", SVG_RES)
        .replace("__STRICT__", &strict.to_string())
}

fn actionable_expr() -> String {
    r#"(() => {
    const roles = new Set(__ROLES__);
    const roots = [document];
    const seenRoots = new Set();
    const inView = [];
    const outside = [];
    let scanned = 0;
    const isInView = node => {
      const view = node.ownerDocument.defaultView;
      const width = view?.innerWidth ?? 0;
      const height = view?.innerHeight ?? 0;
      return [...node.getClientRects()].some(rect => rect.bottom > 0 && rect.right > 0 && rect.top < height && rect.left < width);
    };
    const isCandidate = node => {
      if (node.nodeType !== 1) return false;
      const explicitRole = (node.getAttribute('role') || '').trim().split(/\s+/)[0].toLowerCase();
      const tag = node.localName;
      const semantic = tag === 'button' || tag === 'summary' || (tag === 'a' && node.hasAttribute('href')) ||
        tag === 'select' || tag === 'textarea' || (tag === 'input' && node.type !== 'hidden') || node.isContentEditable;
      if (!semantic && !roles.has(explicitRole)) return false;
      return node.getClientRects().length > 0;
    };
    const limit = __LIMIT__;
    while (roots.length && scanned < __MAX__ && inView.length < limit) {
      const root = roots.shift();
      if (!root || seenRoots.has(root)) continue;
      seenRoots.add(root);
      const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT, __SKIP__);
      let node;
      while ((node = walker.nextNode()) && scanned < __MAX__ && inView.length < limit) {
        scanned++;
        if (node.shadowRoot) roots.push(node.shadowRoot);
        if (node.localName === 'iframe' || node.localName === 'frame') {
          try { if (node.contentDocument) roots.push(node.contentDocument); } catch {}
        }
        if (!isCandidate(node)) continue;
        if (isInView(node)) inView.push(node);
        else if (outside.length < limit) outside.push(node);
      }
    }
    return [...inView, ...outside].slice(0, limit);
  })()"#
        .replace("__ROLES__", &json!(ROLES).to_string())
        .replace("__LIMIT__", &MAX_CANDIDATES.to_string())
        .replace("__MAX__", &MAX_NODES.to_string())
        .replace("__SKIP__", &skip_hidden(true))
}

fn summary_expr(max_text: usize) -> String {
    r#"(() => {
        const maxNodes = __MAX__;
        const maxText = __MAXTEXT__;
        const roots = [document];
        const seen = new Set();
        const inView = { parts: [], chars: 0 };
        const outside = { parts: [], chars: 0 };
        let truncated = false;
        let scanned = 0;
        let hasVisualSurface = false;
        let hasFrame = false;
        const visibleRects = node => {
          const range = node.ownerDocument.createRange();
          range.selectNodeContents(node);
          const rects = [...range.getClientRects()];
          return rects.length > 0 ? rects : null;
        };
        while (roots.length && scanned < maxNodes) {
          const root = roots.shift();
          if (!root || seen.has(root)) continue;
          seen.add(root);
          const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, __SKIP__);
          let node;
          while ((node = walker.nextNode()) && scanned < maxNodes) {
            scanned++;
            if (node.nodeType === Node.TEXT_NODE) {
              if (inView.chars >= maxText) { truncated = true; continue; }
              const parentTag = node.parentElement?.localName;
              if (parentTag === 'script' || parentTag === 'style' || parentTag === 'noscript' || parentTag === 'template') continue;
              const value = String(node.nodeValue || '').replace(/\s+/g, ' ').trim();
              if (!value) continue;
              const rects = visibleRects(node);
              if (!rects) continue;
              const view = node.ownerDocument.defaultView;
              const width = view?.innerWidth ?? 0;
              const height = view?.innerHeight ?? 0;
              const target = rects.some(rect => rect.bottom > 0 && rect.right > 0 && rect.top < height && rect.left < width) ? inView : outside;
              if (target.chars >= maxText) { truncated = true; continue; }
              const part = value.slice(0, maxText - target.chars);
              if (part.length < value.length) truncated = true;
              target.parts.push(part);
              target.chars += part.length + 1;
              continue;
            }
            if (node.nodeType !== 1) continue;
            const tag = node.localName;
            if (tag === 'canvas' || tag === 'video') hasVisualSurface = true;
            if (tag === 'iframe' || tag === 'frame') {
              hasFrame = true;
              try { if (node.contentDocument) roots.push(node.contentDocument); } catch {}
            }
            if (node.shadowRoot) roots.push(node.shadowRoot);
          }
        }
        if (scanned >= maxNodes) truncated = true;
        const text = [...inView.parts, ...outside.parts].join(' ');
        if (text.length > maxText) truncated = true;
        return { text: text.slice(0, maxText), truncated, hasVisualSurface, hasFrame, hasRoot: document.documentElement !== null };
      })()"#
        .replace("__MAX__", &MAX_NODES.to_string())
        .replace("__MAXTEXT__", &max_text.to_string())
        .replace("__SKIP__", &skip_hidden(true))
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}
fn ax_value(v: &Value) -> String {
    match v.get("value") {
        Some(Value::String(x)) => x.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}
fn slice(x: String, n: usize) -> String {
    x.chars().take(n).collect()
}

fn attrs(node: &Value) -> std::collections::HashMap<String, String> {
    let raw: Vec<&str> = node["attributes"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    raw.chunks_exact(2).map(|c| (c[0].to_lowercase(), c[1].to_string())).collect()
}

fn fallback_role(node: &Value) -> String {
    let tag = { let t = s(&node["localName"]); if t.is_empty() { s(&node["nodeName"]) } else { t } }.to_lowercase();
    let a = attrs(node);
    let role = a.get("role").map(|r| r.trim().split_whitespace().next().unwrap_or("").to_lowercase()).unwrap_or_default();
    if !role.is_empty() && role != "none" && role != "presentation" {
        return role;
    }
    let ty = a.get("type").map(String::as_str).unwrap_or("");
    match tag.as_str() {
        "button" | "summary" => "button".into(),
        "a" => "link".into(),
        "select" => if a.contains_key("multiple") { "listbox" } else { "combobox" }.into(),
        "textarea" => "textbox".into(),
        _ if a.contains_key("contenteditable") => "textbox".into(),
        "input" => match ty {
            "checkbox" => "checkbox",
            "radio" => "radio",
            "range" => "slider",
            "number" => "spinbutton",
            "button" | "submit" | "reset" | "image" => "button",
            _ => "textbox",
        }
        .into(),
        _ => String::new(),
    }
}

fn control_identity(node: &Value, ax: Option<&Value>, visible: &str) -> (String, String) {
    if let Some(ax) = ax.filter(|a| a["ignored"] != json!(true)) {
        let r = ax_value(&ax["role"]).to_lowercase();
        return (if r.is_empty() { fallback_role(node) } else { r }, slice(ax_value(&ax["name"]), 500));
    }
    let a = attrs(node);
    let role = fallback_role(node);
    let value = if s(&node["localName"]) == "input" && role == "button" {
        a.get("value").filter(|v| !v.is_empty()).or(a.get("alt")).cloned().unwrap_or_default()
    } else {
        String::new()
    };
    let name = [a.get("aria-label").cloned().unwrap_or_default(), visible.to_string(), value, a.get("placeholder").cloned().unwrap_or_default(), a.get("title").cloned().unwrap_or_default()]
        .into_iter()
        .find(|x| !x.is_empty())
        .unwrap_or_default();
    (role, slice(name, 500))
}

pub struct Snapshot {
    pub json: Value,
    /// backendNodeId per element, same order as json.elements (used for click).
    pub backend_ids: Vec<i64>,
}

pub async fn snapshot(cdp: &Cdp, sess: &str) -> Res<Snapshot> {
    let sess = Some(sess);
    let tree = cdp.send("Page.getFrameTree", json!({}), sess).await?;
    let frame_id = s(&tree["frameTree"]["frame"]["id"]);
    let ctx = cdp
        .send("Page.createIsolatedWorld", json!({"frameId": frame_id, "worldName": "codebot-browser-automation", "grantUniveralAccess": false}), sess)
        .await?["executionContextId"]
        .as_i64()
        .unwrap_or(0);
    // page summary text
    let summ = cdp
        .send("Runtime.evaluate", json!({"expression": summary_expr(MAX_TEXT), "contextId": ctx, "returnByValue": true}), sess)
        .await?;
    let sv = &summ["result"]["value"];
    let text = s(&sv["text"]).split_whitespace().collect::<Vec<_>>().join(" ");
    cdp.send("DOM.enable", json!({}), sess).await?;
    cdp.send("Accessibility.enable", json!({}), sess).await?;
    let coll = cdp
        .send("Runtime.evaluate", json!({"expression": actionable_expr(), "contextId": ctx, "returnByValue": false}), sess)
        .await?;
    if coll.get("exceptionDetails").is_some() {
        return crate::err(format!("snapshot exception: {}", coll["exceptionDetails"]));
    }
    let coll_id = s(&coll["result"]["objectId"]);
    let props = cdp.send("Runtime.getProperties", json!({"objectId": coll_id, "ownProperties": true}), sess).await?;
    let mut items: Vec<(u64, String)> = props["result"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| Some((s(&d["name"]).parse().ok()?, s(&d["value"]["objectId"]))))
        .filter(|(_, id)| !id.is_empty())
        .collect();
    items.sort();
    items.truncate(MAX_CANDIDATES);
    let futs = items.iter().map(|(_, oid)| async move {
        let (d, a, t) = tokio::join!(
            cdp.send("DOM.describeNode", json!({"objectId": oid, "depth": 0}), sess),
            cdp.send("Accessibility.getPartialAXTree", json!({"objectId": oid, "fetchRelatives": false}), sess),
            cdp.send(
                "Runtime.callFunctionOn",
                json!({"objectId": oid, "returnByValue": true,
                  "functionDeclaration": "function() { return String(this.innerText ?? this.textContent ?? '').replace(/\\s+/g, ' ').trim().slice(0, 500); }"}),
                sess
            )
        );
        (d, a, t)
    });
    let resolved = join_all(futs).await;
    let mut elements = vec![];
    let mut ids = vec![];
    for (d, a, t) in resolved {
        let (Ok(d), Ok(a), Ok(t)) = (d, a, t) else { continue };
        let node = &d["node"];
        let bid = node["backendNodeId"].as_i64().unwrap_or(0);
        if bid == 0 {
            continue;
        }
        let ax_nodes = a["nodes"].as_array().cloned().unwrap_or_default();
        let ax = ax_nodes.iter().find(|n| n["backendDOMNodeId"].as_i64() == Some(bid)).or(ax_nodes.first());
        if ax.is_none_or(|x| x["ignored"] == json!(true)) {
            continue;
        }
        let visible = s(&t["result"]["value"]);
        let (role, name) = control_identity(node, ax, &visible);
        if !ROLES.contains(&role.as_str()) {
            continue;
        }
        let ax = ax.unwrap();
        let states: Vec<String> = ax["properties"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| ["checked", "disabled", "expanded", "focused", "pressed", "readonly", "required", "selected"].contains(&s(&p["name"]).as_str()))
            .map(|p| format!("{}:{}", s(&p["name"]), ax_value(&p["value"])))
            .collect();
        let tag = { let t = s(&node["localName"]); if t.is_empty() { s(&node["nodeName"]) } else { t } }.to_lowercase();
        let value = slice(ax_value(&ax["value"]), 2000);
        elements.push(json!({
            "role": role, "name": name, "description": slice(ax_value(&ax["description"]), 500), "tag": tag,
            "value": if value.is_empty() { Value::Null } else { json!(value) },
            "disabled": states.iter().any(|x| x == "disabled:true"), "states": states,
        }));
        ids.push(bid);
        if elements.len() >= MAX_ELEMENTS {
            break;
        }
    }
    let release: Vec<_> = items.iter().map(|(_, o)| o.clone()).chain([coll_id]).collect();
    join_all(release.iter().map(|o| cdp.send("Runtime.releaseObject", json!({"objectId": o}), sess))).await;
    let truncated = sv["truncated"] == json!(true) || text.len() > MAX_TEXT || elements.len() >= MAX_ELEMENTS;
    Ok(Snapshot { json: json!({"text": slice(text, MAX_TEXT), "truncated": truncated, "elements": elements}), backend_ids: ids })
}
