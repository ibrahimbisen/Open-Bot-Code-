//! The five core operations: navigate, snapshot, click/type, screenshot, screencast.
use crate::{Res, cdp::Cdp, err, snapshot};
use base64::Engine;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Page {
    pub cdp: Cdp,
    pub target_id: String,
    pub session: String,
}

impl Page {
    pub async fn open(cdp: &Cdp, url: &str) -> Res<Page> {
        let t = cdp.send("Target.createTarget", json!({"url": url}), None).await?;
        let target_id = t["targetId"].as_str().unwrap_or("").to_string();
        Self::attach(cdp, &target_id).await
    }

    pub async fn attach(cdp: &Cdp, target_id: &str) -> Res<Page> {
        let a = cdp.send("Target.attachToTarget", json!({"targetId": target_id, "flatten": true}), None).await?;
        let session = a["sessionId"].as_str().unwrap_or("").to_string();
        let p = Page { cdp: cdp.clone(), target_id: target_id.into(), session };
        p.cdp.send("Page.enable", json!({}), Some(&p.session)).await?;
        p.cdp.send("Runtime.enable", json!({}), Some(&p.session)).await?;
        Ok(p)
    }

    async fn call(&self, m: &str, p: Value) -> Res<Value> {
        self.cdp.send(m, p, Some(&self.session)).await
    }

    pub async fn navigate(&self, url: &str) -> Res<Duration> {
        let mut ev = self.cdp.subscribe();
        let t0 = Instant::now();
        let r = self.call("Page.navigate", json!({"url": url})).await?;
        if let Some(e) = r.get("errorText") {
            return err(format!("navigate failed: {e}"));
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            match tokio::time::timeout_at(deadline, ev.recv()).await {
                Ok(Ok(e)) if e.method == "Page.loadEventFired" && e.session_id.as_deref() == Some(&self.session) => return Ok(t0.elapsed()),
                Ok(_) => {}
                Err(_) => return err("load timeout"),
            }
        }
    }

    pub async fn snapshot(&self) -> Res<snapshot::Snapshot> {
        snapshot::snapshot(&self.cdp, &self.session).await
    }

    pub async fn eval(&self, expr: &str) -> Res<Value> {
        let r = self.call("Runtime.evaluate", json!({"expression": expr, "returnByValue": true, "awaitPromise": true})).await?;
        if let Some(e) = r.get("exceptionDetails") {
            return err(format!("eval: {e}"));
        }
        Ok(r["result"]["value"].clone())
    }

    /// Click the centre of a node: scroll into view, quad centre, move/press/release.
    pub async fn click_node(&self, backend_node_id: i64) -> Res<()> {
        let _ = self.call("DOM.scrollIntoViewIfNeeded", json!({"backendNodeId": backend_node_id})).await;
        let q = self.call("DOM.getContentQuads", json!({"backendNodeId": backend_node_id})).await?;
        let quad: Vec<f64> = q["quads"][0].as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
        if quad.len() < 8 {
            return err("node has no box");
        }
        let (x, y) = ((quad[0] + quad[2] + quad[4] + quad[6]) / 4.0, (quad[1] + quad[3] + quad[5] + quad[7]) / 4.0);
        self.click_at(x, y).await
    }

    pub async fn click_at(&self, x: f64, y: f64) -> Res<()> {
        self.call("Input.dispatchMouseEvent", json!({"type":"mouseMoved","x":x,"y":y})).await?;
        self.call("Input.dispatchMouseEvent", json!({"type":"mousePressed","x":x,"y":y,"button":"left","clickCount":1})).await?;
        self.call("Input.dispatchMouseEvent", json!({"type":"mouseReleased","x":x,"y":y,"button":"left","clickCount":1})).await?;
        Ok(())
    }

    /// Type text as real key events (keyDown with text, keyUp).
    pub async fn type_text(&self, text: &str) -> Res<()> {
        for ch in text.chars() {
            let t = ch.to_string();
            self.call("Input.dispatchKeyEvent", json!({"type":"keyDown","text":t,"unmodifiedText":t,"key":t})).await?;
            self.call("Input.dispatchKeyEvent", json!({"type":"keyUp","key":t})).await?;
        }
        Ok(())
    }

    pub async fn screenshot(&self, jpeg: bool) -> Res<Vec<u8>> {
        let r = self
            .call("Page.captureScreenshot", if jpeg { json!({"format":"jpeg","quality":70}) } else { json!({"format":"png"}) })
            .await?;
        Ok(base64::engine::general_purpose::STANDARD.decode(r["data"].as_str().unwrap_or(""))?)
    }

    /// Start screencast; returns a receiver of (arrival Instant, jpeg bytes). Frames are acked here.
    pub async fn start_screencast(&self, quality: u32, max_w: u32, max_h: u32) -> Res<tokio::sync::mpsc::UnboundedReceiver<(Instant, usize)>> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut ev = self.cdp.subscribe();
        let (cdp, sess) = (self.cdp.clone(), self.session.clone());
        tokio::spawn(async move {
            loop {
                match ev.recv().await {
                    Ok(e) if e.method == "Page.screencastFrame" && e.session_id.as_deref() == Some(&sess) => {
                        let at = Instant::now();
                        let n = e.params["data"].as_str().map(|d| d.len() * 3 / 4).unwrap_or(0);
                        let sid = e.params["sessionId"].clone();
                        let (c, s2) = (cdp.clone(), sess.clone());
                        tokio::spawn(async move {
                            let _ = c.send("Page.screencastFrameAck", json!({"sessionId": sid}), Some(&s2)).await;
                        });
                        if tx.send((at, n)).is_err() {
                            break;
                        }
                    }
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(_) => break,
                }
            }
        });
        self.call("Page.startScreencast", json!({"format":"jpeg","quality":quality,"maxWidth":max_w,"maxHeight":max_h,"everyNthFrame":1})).await?;
        Ok(rx)
    }

    pub async fn stop_screencast(&self) -> Res<()> {
        self.call("Page.stopScreencast", json!({})).await.map(|_| ())
    }
}
