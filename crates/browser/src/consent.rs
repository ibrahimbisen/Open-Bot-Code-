//! Cookie banner refusal. Port of `backend/browser-consent.ts`: the page script is the TS script byte for byte
//! (`consent_script.js`, test `script_is_the_ts_script` compares it with the script the real TS function sends),
//! and runs in its own isolated world (TS: world 1019; here a named world) so the page cannot see it.
//! The script watches the page for 15 s, clicks the first "reject" control that sits in a cookie banner, then stops.
//! Re-record the golden with `tools/ts-consent.ts` and copy the first sent script into `consent_script.js` if TS changes.

use crate::{Res, tab::Tab};
use serde_json::json;

pub const SCRIPT: &str = include_str!("consent_script.js");
pub const STOP_SCRIPT: &str = "globalThis.__codebotConsentStop?.()";
/// TS `CONSENT_WORLD` is the number 1019; CDP names worlds instead.
pub const WORLD_NAME: &str = "codebot-consent";

/// Only web pages (TS: `url.startsWith("https://") || "http://"`).
pub fn applies_to(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

async fn world(tab: &Tab) -> Res<i64> {
    let (cdp, sess) = (tab.cdp(), Some(tab.session()));
    let tree = cdp.send("Page.getFrameTree", json!({}), sess).await?;
    let frame = tree["frameTree"]["frame"]["id"].as_str().unwrap_or("").to_string();
    let world = cdp.send("Page.createIsolatedWorld", json!({"frameId": frame, "worldName": WORLD_NAME, "grantUniveralAccess": false}), sess).await?;
    Ok(world["executionContextId"].as_i64().unwrap_or(0))
}

async fn run(tab: &Tab, context: i64, expression: &str) -> Res<()> {
    let r = tab.cdp().send("Runtime.evaluate", json!({"expression": expression, "contextId": context, "returnByValue": true}), Some(tab.session())).await?;
    if r.get("exceptionDetails").is_some() {
        return crate::err("The cookie banner script stopped.");
    }
    Ok(())
}

/// `refuseCookieBanners`: start the watcher in the current document. Returns the world (execution context) the script
/// runs in, which `stop` needs, or `None` for pages it does not apply to.
pub async fn refuse(tab: &Tab) -> Res<Option<i64>> {
    if !applies_to(&tab.url().await?) {
        return Ok(None);
    }
    let context = world(tab).await?;
    run(tab, context, SCRIPT).await?;
    Ok(Some(context))
}

/// `stopCookieBanners` (a take-over starts, or the user takes control). `context` is what `refuse` returned.
pub async fn stop(tab: &Tab, context: Option<i64>) -> Res<()> {
    let context = match context {
        Some(c) => c,
        None => world(tab).await?,
    };
    run(tab, context, STOP_SCRIPT).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_is_the_ts_script() {
        let g: serde_json::Value = serde_json::from_str(include_str!("../tests/golden/consent.ts.json")).unwrap();
        let sent = g["sent"].as_array().unwrap();
        assert_eq!(sent[0]["code"].as_str().unwrap(), SCRIPT);
        assert_eq!(sent[1]["code"].as_str().unwrap(), SCRIPT);
        assert_eq!(sent.len(), 3, "file:// and about:blank send nothing, stop sends one script");
        assert_eq!(sent[2]["code"].as_str().unwrap(), STOP_SCRIPT);
        assert!(applies_to("https://a.test/") && applies_to("http://a.test/"));
        assert!(!applies_to("file:///x.html") && !applies_to("about:blank"));
    }
}
