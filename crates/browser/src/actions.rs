//! Port of the pointer-target pieces of browser-cdp.ts: hit-tested element point, the press guard
//! (browser-press-guard.ts), drag with intercepted drag data and file upload through the chooser.
//!
//! All functions work on one flattened session (`Sess`). Cleanup always runs, also when a step fails.
use crate::{
    Res,
    cdp::Event,
    err,
    input::{Button, Jitter, Point, Sess, mouse_click},
    snapshot,
};
use serde_json::{Value, json};
use std::{future::Future, time::Duration};
use tokio::time::Instant;

pub const CLICK_PRESS_ATTEMPTS: u32 = 3;
const CHOOSER_WAIT_MS: u64 = 5_000;
const DROP_FRAME_WAIT_MS: u64 = 1_500;
const DROP_FRAME_SCRIPT: &str =
    "new Promise((resolve) => requestAnimationFrame(() => setTimeout(resolve, 0)))";
const MAX_RESULT_BYTES: usize = 64 * 1024;

pub fn click_moved_message(element: &str) -> String {
    format!(
        "Nothing was clicked. The page moved the target when the pointer came near, and the press went to {element}. Take a fresh snapshot."
    )
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// `callOnNode`: run a function with the node as `this`; the object is always released.
pub async fn call_on_node(
    sess: &Sess,
    backend_node_id: i64,
    declaration: &str,
    args: Vec<Value>,
    context_id: Option<i64>,
) -> Res<Value> {
    let ctx = match context_id {
        Some(c) => c,
        None => snapshot::automation_context(&sess.cdp, sess.session.as_deref()).await?,
    };
    let r = sess
        .call(
            "DOM.resolveNode",
            json!({"backendNodeId": backend_node_id, "executionContextId": ctx}),
        )
        .await?;
    let oid = s(&r["object"]["objectId"]);
    if oid.is_empty() {
        return err("Element is no longer attached to the document.");
    }
    let result = sess
        .call(
            "Runtime.callFunctionOn",
            json!({"objectId": oid, "functionDeclaration": declaration,
                   "arguments": args.iter().map(|v| json!({"value": v})).collect::<Vec<_>>(),
                   "awaitPromise": true, "returnByValue": true, "userGesture": true}),
        )
        .await;
    let _ = sess
        .call("Runtime.releaseObject", json!({"objectId": oid}))
        .await;
    let r = result?;
    if let Some(ex) = r.get("exceptionDetails") {
        let d = s(&ex["exception"]["description"]);
        return err(if d.is_empty() { s(&ex["text"]) } else { d });
    }
    Ok(r["result"]["value"].clone())
}

/// `call_on_node` for an element found from the node: `through` runs on the node and returns another element, then
/// `declaration` runs on that element. Fails with "Authentication target changed." when `through` finds none.
pub async fn call_through_node(
    sess: &Sess,
    backend_node_id: i64,
    through: &str,
    declaration: &str,
    args: Vec<Value>,
    context_id: Option<i64>,
) -> Res<Value> {
    let ctx = match context_id {
        Some(c) => c,
        None => snapshot::automation_context(&sess.cdp, sess.session.as_deref()).await?,
    };
    let r = sess
        .call("DOM.resolveNode", json!({"backendNodeId": backend_node_id, "executionContextId": ctx}))
        .await?;
    let oid = s(&r["object"]["objectId"]);
    if oid.is_empty() {
        return err("Element is no longer attached to the document.");
    }
    let found = sess
        .call("Runtime.callFunctionOn", json!({"objectId": oid, "functionDeclaration": through, "returnByValue": false}))
        .await;
    let _ = sess.call("Runtime.releaseObject", json!({"objectId": oid})).await;
    let found = found?;
    let other = s(&found["result"]["objectId"]);
    if found.get("exceptionDetails").is_some() || other.is_empty() {
        return err("Authentication target changed.");
    }
    let result = sess
        .call(
            "Runtime.callFunctionOn",
            json!({"objectId": other, "functionDeclaration": declaration,
                   "arguments": args.iter().map(|v| json!({"value": v})).collect::<Vec<_>>(),
                   "awaitPromise": true, "returnByValue": true, "userGesture": true}),
        )
        .await;
    let _ = sess.call("Runtime.releaseObject", json!({"objectId": other})).await;
    let r = result?;
    if let Some(ex) = r.get("exceptionDetails") {
        let d = s(&ex["exception"]["description"]);
        return err(if d.is_empty() { s(&ex["text"]) } else { d });
    }
    Ok(r["result"]["value"].clone())
}

/// Context id of the automation world of the frame that owns the node (`nodeFrameContextId`).
pub async fn node_frame_context(sess: &Sess, backend_node_id: i64) -> Option<i64> {
    let tree = sess.call("Page.getFrameTree", json!({})).await.ok()?;
    for frame in snapshot::frame_ids(&tree) {
        let Ok(ctx) =
            snapshot::frame_automation_context(&sess.cdp, &frame, sess.session.as_deref()).await
        else {
            continue;
        };
        let own = call_on_node(
            sess,
            backend_node_id,
            "function() { return this.ownerDocument === document; }",
            vec![],
            Some(ctx),
        )
        .await;
        if matches!(own, Ok(v) if v == json!(true)) {
            return Some(ctx);
        }
    }
    None
}

fn unique_points(points: Vec<Point>) -> Vec<Point> {
    let mut seen = std::collections::HashSet::new();
    points
        .into_iter()
        .filter(|p| seen.insert((p.x.round() as i64, p.y.round() as i64)))
        .collect()
}

async fn hit_activates_target(sess: &Sess, candidate: i64, target: i64) -> bool {
    if candidate == target {
        return true;
    }
    let Ok(ctx) = snapshot::automation_context(&sess.cdp, sess.session.as_deref()).await else {
        return false;
    };
    let mut ids: Vec<String> = vec![];
    let mut answer = false;
    let mut ok = true;
    for id in [target, candidate] {
        match sess
            .call(
                "DOM.resolveNode",
                json!({"backendNodeId": id, "executionContextId": ctx}),
            )
            .await
        {
            Ok(r) if !s(&r["object"]["objectId"]).is_empty() => {
                ids.push(s(&r["object"]["objectId"]))
            }
            _ => {
                ok = false;
                break;
            }
        }
    }
    if ok {
        let r = sess
            .call(
                "Runtime.callFunctionOn",
                json!({"objectId": ids[0], "functionDeclaration": "function(candidate) {
          const start = candidate instanceof CSSPseudoElement ? candidate.element : candidate;
          for (let node = start; node; node = node.assignedSlot || node.parentNode || node.host) {
            if (node === this) return true;
            if (node.localName === 'label' && node.control === this) return true;
          }
          return false;
        }", "arguments": [{"objectId": ids[1]}], "returnByValue": true}),
            )
            .await;
        answer = matches!(r, Ok(v) if v["result"]["value"] == json!(true));
    }
    for id in ids {
        let _ = sess
            .call("Runtime.releaseObject", json!({"objectId": id}))
            .await;
    }
    answer
}

/// `elementPoint`: a point inside the visible part of the element. With `hit_test` the point must
/// really reach the element (or its label); otherwise the error names the covering element.
pub async fn element_point(
    sess: &Sess,
    backend_node_id: i64,
    hit_test: bool,
    scroll_into_view: bool,
) -> Res<Point> {
    if scroll_into_view {
        sess.call(
            "DOM.scrollIntoViewIfNeeded",
            json!({"backendNodeId": backend_node_id}),
        )
        .await?;
    }
    let bx = sess
        .call("DOM.getBoxModel", json!({"backendNodeId": backend_node_id}))
        .await?;
    let quad: Vec<f64> = bx["model"]["content"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default();
    if quad.len() < 8 {
        return err("Element has no visible clickable bounds.");
    }
    let m = sess.call("Page.getLayoutMetrics", json!({})).await?;
    let vp = &m["cssLayoutViewport"];
    let (vw, vh) = (
        vp["clientWidth"].as_f64().unwrap_or(0.0),
        vp["clientHeight"].as_f64().unwrap_or(0.0),
    );
    let xs: Vec<f64> = quad[..8].iter().step_by(2).copied().collect();
    let ys: Vec<f64> = quad[..8].iter().skip(1).step_by(2).copied().collect();
    let min = |v: &[f64]| v.iter().copied().fold(f64::INFINITY, f64::min);
    let max = |v: &[f64]| v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let (left, right) = (min(&xs).max(0.0), max(&xs).min(vw - 1.0));
    let (top, bottom) = (min(&ys).max(0.0), max(&ys).min(vh - 1.0));
    if vw <= 0.0 || vh <= 0.0 || right < left || bottom < top {
        return err("Element has no visible clickable bounds.");
    }
    let inset_x = ((right - left) / 4.0).clamp(0.0, 4.0);
    let inset_y = ((bottom - top) / 4.0).clamp(0.0, 4.0);
    let center = Point {
        x: (left + right) / 2.0,
        y: (top + bottom) / 2.0,
    };
    if !hit_test {
        return Ok(center);
    }
    let points = unique_points(vec![
        center,
        Point {
            x: left + inset_x,
            y: top + inset_y,
        },
        Point {
            x: right - inset_x,
            y: top + inset_y,
        },
        Point {
            x: left + inset_x,
            y: bottom - inset_y,
        },
        Point {
            x: right - inset_x,
            y: bottom - inset_y,
        },
    ]);
    let (page_x, page_y) = (
        vp["pageX"].as_f64().unwrap_or(0.0),
        vp["pageY"].as_f64().unwrap_or(0.0),
    );
    let mut blocker = 0i64;
    for p in points {
        let hit = sess
            .call(
                "DOM.getNodeForLocation",
                json!({"x": (p.x + page_x).round() as i64, "y": (p.y + page_y).round() as i64, "includeUserAgentShadowDOM": true}),
            )
            .await?;
        let hit_id = hit["backendNodeId"].as_i64().unwrap_or(0);
        if hit_id != 0 && hit_activates_target(sess, hit_id, backend_node_id).await {
            return Ok(p);
        }
        if blocker == 0 {
            blocker = hit_id;
        }
    }
    if blocker == 0 {
        return err("Element has no visible clickable point.");
    }
    let d = sess
        .call(
            "DOM.describeNode",
            json!({"backendNodeId": blocker, "depth": 0}),
        )
        .await?;
    let name = s(&d["node"]["nodeName"]).to_lowercase();
    let name = if name.is_empty() {
        "element".into()
    } else {
        name
    };
    err(format!(
        "Target is covered by {name} (backendNodeId {blocker}). Dismiss the covering layer or choose a visible point."
    ))
}

const INSTALL_PRESS_GUARD: &str = r#"function() {
  const target = this;
  let anchor = target;
  for (let node = target; ; ) {
    const root = node.getRootNode();
    if (root.nodeType !== Node.DOCUMENT_FRAGMENT_NODE || !root.host) break;
    if (root.mode === 'closed') anchor = root.host;
    node = root.host;
  }
  const view = target.ownerDocument.defaultView;
  const types = ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click', 'auxclick', 'dblclick', 'contextmenu'];
  let checked = false;
  let missed = null;
  const listener = (event) => {
    if (!event.isTrusted) return;
    if (!checked) {
      checked = true;
      if (!target.isConnected) return;
      const path = event.composedPath();
      const reached = path.includes(anchor) || path.some((node) => node.localName === 'label' && node.control === target);
      if (!reached) missed = String(path[0]?.localName || 'another element');
    }
    if (missed === null) return;
    event.preventDefault();
    event.stopImmediatePropagation();
  };
  for (const type of types) view.addEventListener(type, listener, { capture: true });
  return {
    stop() {
      for (const type of types) view.removeEventListener(type, listener, { capture: true });
      return missed;
    },
  };
}"#;

async fn install_guard(sess: &Sess, backend_node_id: i64, context_id: i64) -> Option<String> {
    let r = sess
        .call(
            "DOM.resolveNode",
            json!({"backendNodeId": backend_node_id, "executionContextId": context_id}),
        )
        .await
        .ok()?;
    let node = s(&r["object"]["objectId"]);
    if node.is_empty() {
        return None;
    }
    let installed = sess
        .call(
            "Runtime.callFunctionOn",
            json!({"objectId": node, "functionDeclaration": INSTALL_PRESS_GUARD, "returnByValue": false}),
        )
        .await;
    let _ = sess
        .call("Runtime.releaseObject", json!({"objectId": node}))
        .await;
    let installed = installed.ok()?;
    if installed.get("exceptionDetails").is_some() {
        return None;
    }
    Some(s(&installed["result"]["objectId"])).filter(|x| !x.is_empty())
}

/// Run `press` while a capturing listener checks that the first trusted event reaches the target.
/// Returns the tag of the element that got the press instead, or `None` when it hit the target.
/// Without a frame context (or when the guard cannot be installed) the press runs unguarded.
pub async fn guarded_press<F>(
    sess: &Sess,
    backend_node_id: i64,
    context_id: Option<i64>,
    press: F,
) -> Res<Option<String>>
where
    F: Future<Output = Res<()>>,
{
    let guard = match context_id {
        Some(c) => install_guard(sess, backend_node_id, c).await,
        None => None,
    };
    let Some(guard) = guard else {
        press.await?;
        return Ok(None);
    };
    let stop = || async {
        sess.call(
            "Runtime.callFunctionOn",
            json!({"objectId": guard, "functionDeclaration": "function() { return this.stop(); }", "returnByValue": true}),
        )
        .await
        .ok()
        .and_then(|r| r["result"]["value"].as_str().map(String::from))
        .filter(|v| !v.is_empty())
    };
    let pressed = press.await;
    let missed = stop().await;
    let _ = sess
        .call("Runtime.releaseObject", json!({"objectId": guard}))
        .await;
    pressed?;
    Ok(missed)
}

/// Wait for one animation frame (bounded). Used between drag-over and drop.
pub async fn wait_for_frame(sess: &Sess, wait_ms: Option<u64>) {
    let wait = wait_ms.map_or(DROP_FRAME_WAIT_MS, |w| w.min(DROP_FRAME_WAIT_MS));
    if wait == 0 {
        return;
    }
    let run = async {
        let ctx = snapshot::automation_context(&sess.cdp, sess.session.as_deref()).await?;
        sess.call(
            "Runtime.evaluate",
            json!({"expression": DROP_FRAME_SCRIPT, "contextId": ctx, "awaitPromise": true}),
        )
        .await
    };
    let _ = tokio::time::timeout(Duration::from_millis(wait), run).await;
}

async fn wait_event(
    rx: &mut tokio::sync::broadcast::Receiver<Event>,
    sess: &Sess,
    method: &str,
    until: Instant,
) -> Option<Value> {
    loop {
        match tokio::time::timeout_at(until, rx.recv()).await {
            Err(_) => return None,
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
            Ok(Err(_)) => return None,
            Ok(Ok(e)) if e.method == method && e.session_id == sess.session => {
                return Some(e.params);
            }
            Ok(Ok(_)) => {}
        }
    }
}

fn mouse(sess: &Sess, params: Value) -> impl Future<Output = Res<Value>> + '_ {
    sess.call("Input.dispatchMouseEvent", params)
}

/// Drag from one element to another. Chrome reports the drag data (`Input.dragIntercepted`); the
/// drop is then sent as drag events. Pages that use plain mouse events work through the moves.
pub async fn drag(
    sess: &Sess,
    from_node: i64,
    to_node: i64,
    frame_wait_ms: Option<u64>,
) -> Res<()> {
    // Same checks as TS: both ends are scrolled in and hit-tested first, then re-read without scrolling.
    element_point(sess, from_node, true, true).await?;
    element_point(sess, to_node, true, true).await?;
    let from = element_point(sess, from_node, true, false).await?;
    let to = element_point(sess, to_node, true, false).await?;
    drag_points(sess, from, to, frame_wait_ms).await
}

/// The pointer part of a drag between two viewport points of one session.
pub async fn drag_points(sess: &Sess, from: Point, to: Point, frame_wait_ms: Option<u64>) -> Res<()> {
    let mut rx = sess.cdp.subscribe();
    let intercept_until = Instant::now() + Duration::from_secs(2);
    let off = || async {
        let _ = sess
            .call("Input.setInterceptDrags", json!({"enabled": false}))
            .await;
    };
    let release = |at: Point| async move {
        let _ = mouse(
            sess,
            json!({"type":"mouseReleased","x":at.x,"y":at.y,"button":"left","clickCount":1}),
        )
        .await;
    };
    let mut press_sent = false;
    let started: Res<()> = async {
        sess.call("Input.setInterceptDrags", json!({"enabled": true}))
            .await?;
        mouse(sess, json!({"type":"mouseMoved","x":from.x,"y":from.y})).await?;
        press_sent = true;
        mouse(
            sess,
            json!({"type":"mousePressed","x":from.x,"y":from.y,"button":"left","clickCount":1}),
        )
        .await?;
        Ok(())
    }
    .await;
    if let Err(e) = started {
        off().await;
        if press_sent {
            release(from).await;
        }
        return Err(e);
    }
    let mut released = false;
    let moved: Res<()> = async {
        let ax = from.x + (to.x - from.x).signum() * 4.0 * f64::from((to.x != from.x) as u8);
        let ay = from.y + (to.y - from.y).signum() * 4.0 * f64::from((to.y != from.y) as u8);
        mouse(sess, json!({"type":"mouseMoved","x":ax,"y":ay,"button":"left","buttons":1})).await?;
        for step in 1..=8 {
            let f = f64::from(step) / 8.0;
            mouse(
                sess,
                json!({"type":"mouseMoved","x":ax + (to.x - ax) * f,"y":ay + (to.y - ay) * f,"button":"left","buttons":1}),
            )
            .await?;
        }
        if let Some(p) = wait_event(&mut rx, sess, "Input.dragIntercepted", intercept_until).await {
            let data = p["data"].clone();
            if !data.is_null() {
                for t in ["dragEnter", "dragOver"] {
                    sess.call(
                        "Input.dispatchDragEvent",
                        json!({"type": t, "x": to.x, "y": to.y, "data": data}),
                    )
                    .await?;
                }
                wait_for_frame(sess, frame_wait_ms).await;
                sess.call(
                    "Input.dispatchDragEvent",
                    json!({"type": "drop", "x": to.x, "y": to.y, "data": data}),
                )
                .await?;
            }
        }
        mouse(
            sess,
            json!({"type":"mouseReleased","x":to.x,"y":to.y,"button":"left","clickCount":1}),
        )
        .await?;
        released = true;
        Ok(())
    }
    .await;
    off().await;
    if !released {
        release(to).await;
    }
    moved
}

/// Files for an `<input type=file>` (directly) or for any element that opens a chooser when clicked.
pub async fn upload_files(sess: &Sess, backend_node_id: i64, paths: &[String]) -> Res<()> {
    if paths.is_empty() || paths.len() > 10 {
        return err("Upload requires between 1 and 10 files.");
    }
    if json!(paths).to_string().len() > MAX_RESULT_BYTES {
        return err("Upload path arguments exceed 64 KB.");
    }
    for p in paths {
        if !std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false) {
            return err(format!(
                "Upload file does not exist or is not a regular file: {p}"
            ));
        }
    }
    let is_input = call_on_node(
        sess,
        backend_node_id,
        "function() { return this.localName === 'input' && this.type === 'file'; }",
        vec![],
        None,
    )
    .await?;
    if is_input == json!(true) {
        clear_file_input(sess, backend_node_id).await;
        sess.call(
            "DOM.setFileInputFiles",
            json!({"backendNodeId": backend_node_id, "files": paths}),
        )
        .await?;
        return Ok(());
    }
    let point = element_point(sess, backend_node_id, true, true).await?;
    let mut rx = sess.cdp.subscribe();
    let until = Instant::now() + Duration::from_millis(CHOOSER_WAIT_MS);
    sess.call("Page.enable", json!({})).await?;
    sess.call(
        "Page.setInterceptFileChooserDialog",
        json!({"enabled": true}),
    )
    .await?;
    let run: Res<()> = async {
        mouse_click(sess, point, Button::Left, 1, 0, None, &mut Jitter::seeded()).await?;
        let Some(opened) = wait_event(&mut rx, sess, "Page.fileChooserOpened", until).await else {
            return err(
                "The target was clicked but did not open a file chooser. Take a fresh snapshot.",
            );
        };
        let node = opened["backendNodeId"].as_i64().unwrap_or(0);
        if node == 0 {
            return err("The file chooser has no file input.");
        }
        if opened["mode"] == json!("selectSingle") && paths.len() > 1 {
            return err("The file chooser accepts only one file.");
        }
        clear_file_input(sess, node).await;
        sess.call(
            "DOM.setFileInputFiles",
            json!({"backendNodeId": node, "files": paths}),
        )
        .await?;
        Ok(())
    }
    .await;
    let _ = sess
        .call(
            "Page.setInterceptFileChooserDialog",
            json!({"enabled": false}),
        )
        .await;
    run
}

async fn clear_file_input(sess: &Sess, backend_node_id: i64) {
    let _ = call_on_node(
        sess,
        backend_node_id,
        "function() { this.files = new DataTransfer().files; }",
        vec![],
        None,
    )
    .await;
}
