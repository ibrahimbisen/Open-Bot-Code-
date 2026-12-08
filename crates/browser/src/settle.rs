//! Port of src/backend/browser-settle.ts: wait until the page stops showing busy markers
//! (skeletons, `aria-busy`) or, on a young empty document, until it had time to render.
use crate::{Res, input::Sess, snapshot};
use serde_json::{Value, json};

const BUSY_SELECTOR: &str = r#"[aria-busy="true"], [class*="skeleton" i], [class*="shimmer" i]"#;
pub const SETTLE_BUSY_WAIT_MS: u64 = 2_000;
const SETTLE_EMPTY_WAIT_MS: u64 = 1_000;
pub const SETTLE_RESERVE_MS: u64 = 1_000;
const SETTLE_YOUNG_DOCUMENT_MS: u64 = 2_500;
const SETTLE_AFTER_LOAD_MS: u64 = 500;
const SETTLE_QUIET_MS: u64 = 150;

fn busy_function() -> String {
    format!(
        "() => [...document.querySelectorAll({})].some((element) => {{\n  const rect = element.getBoundingClientRect();\n  return rect.width > 0 && rect.height > 0;\n}})",
        json!(BUSY_SELECTOR)
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SettleProbe {
    pub busy: bool,
    pub empty_wait_ms: u64,
    /// `performance.timeOrigin`: identifies the document.
    pub document: f64,
}

async fn evaluate_main(s: &Sess, expression: &str, await_promise: bool) -> Res<Value> {
    let ctx = snapshot::automation_context(&s.cdp, s.session.as_deref()).await?;
    let r = s
        .call(
            "Runtime.evaluate",
            json!({"expression": expression, "contextId": ctx, "returnByValue": true, "awaitPromise": await_promise}),
        )
        .await?;
    Ok(r["result"]["value"].clone())
}

pub async fn probe_settle(s: &Sess) -> Option<SettleProbe> {
    let expr = format!(
        r#"(() => {{
  const now = performance.now();
  const loadEnd = performance.getEntriesByType("navigation")[0]?.loadEventEnd ?? 0;
  const emptyWaitMs = now >= {SETTLE_YOUNG_DOCUMENT_MS}
    ? 0
    : loadEnd > 0
      ? Math.max(0, {SETTLE_AFTER_LOAD_MS} - (now - loadEnd))
      : document.readyState === "complete"
        ? 0
        : {SETTLE_EMPTY_WAIT_MS};
  return {{ busy: ({busy})(), emptyWaitMs: Math.round(emptyWaitMs), document: performance.timeOrigin }};
}})()"#,
        busy = busy_function()
    );
    let v = evaluate_main(s, &expr, false).await.ok()?;
    Some(SettleProbe {
        busy: v["busy"].as_bool()?,
        empty_wait_ms: v["emptyWaitMs"].as_f64()?.max(0.0) as u64,
        document: v["document"].as_f64()?,
    })
}

/// True when the page went quiet (no busy markers, 150 ms without DOM changes) inside `timeout_ms`.
pub async fn wait_for_settle(s: &Sess, wait_for_change: bool, timeout_ms: u64) -> bool {
    let limit = timeout_ms.max(1);
    let expr = format!(
        r#"new Promise((resolve) => {{
  const busy = {busy};
  let quietTimer;
  let changed = false;
  const finish = (value) => {{
    observer.disconnect();
    clearTimeout(quietTimer);
    clearTimeout(limitTimer);
    resolve(value);
  }};
  const settle = () => {{
    clearTimeout(quietTimer);
    if (busy()) return;
    quietTimer = setTimeout(() => finish(true), {SETTLE_QUIET_MS});
  }};
  const observer = new MutationObserver(() => {{
    changed = true;
    settle();
  }});
  const limitTimer = setTimeout(() => finish({limit_value}), {limit});
  observer.observe(document, {{ subtree: true, childList: true, attributes: true, characterData: true }});
  if (!{wait_for_change}) settle();
}})"#,
        busy = busy_function(),
        limit_value = if wait_for_change {
            "changed && !busy()"
        } else {
            "!busy()"
        },
    );
    matches!(evaluate_main(s, &expr, true).await, Ok(Value::Bool(true)))
}
