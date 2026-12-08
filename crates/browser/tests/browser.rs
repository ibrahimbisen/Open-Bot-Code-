//! Browser tests on local fixtures. They need Chrome from the spike folder (CB_BROWSER_ROOT/chrome)
//! and skip with a message when it is missing. Run under the heavy lock: Chrome is heavy.
mod common;
use codebot_browser::{
    input::Button,
    launch,
    screencast::{Screencast, ScreencastOpts},
    tab::{ActionOutcome, BrowserEvent, DialogPolicy, ImageFormat, WaitUntil},
};
use common::*;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

const T: Duration = Duration::from_secs(20);

macro_rules! need_chrome {
    () => {
        if chrome().is_none() {
            eprintln!("SKIP: no Chrome install found (set CB_BROWSER_ROOT)");
            return;
        }
    };
}

fn find<'a>(snap: &'a codebot_browser::snapshot::Snapshot, name: &str) -> &'a str {
    snap.elements
        .iter()
        .find(|e| e["name"] == name)
        .and_then(|e| e["ref"].as_str())
        .unwrap_or_else(|| panic!("no element named {name}"))
}

/// One Chrome for the whole sequence: starting Chrome is the heavy part, so the cases share it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_sequence() {
    need_chrome!();
    let (port, server) = serve().await;
    let (b, root) = launch("seq", DialogPolicy::Manual).await;
    let profile = root.join("profile");

    // --- tab lifecycle and navigation waits ---
    let mut events = b.events();
    let tab = b.open_tab("about:blank").await.unwrap();
    let r = tab
        .navigate(&file_url("12-actions"), WaitUntil::Load, T)
        .await
        .unwrap();
    assert!(!r.same_document && !r.aborted);
    assert_eq!(tab.title().await.unwrap(), "12-actions");
    let r = tab
        .navigate(
            &format!("{}#frag", file_url("12-actions")),
            WaitUntil::Load,
            T,
        )
        .await
        .unwrap();
    assert!(r.same_document, "fragment navigation returns at once");
    let bad = tab
        .navigate("http://nonexistent.invalid/", WaitUntil::Load, T)
        .await;
    assert!(bad.is_err(), "DNS failure is an error");
    tab.navigate(
        &format!("http://127.0.0.1:{port}/11-iframe-http.html"),
        WaitUntil::NetworkIdle,
        T,
    )
    .await
    .unwrap();
    assert!(b.tabs().iter().any(|t| t.target_id == tab.target_id()));
    // history
    tab.navigate(&file_url("01-form"), WaitUntil::DomContentLoaded, T)
        .await
        .unwrap();
    assert!(tab.go_history(-1, WaitUntil::Load, T).await.unwrap());
    assert!(tab.url().await.unwrap().contains("11-iframe-http"));
    assert!(tab.go_history(1, WaitUntil::Load, T).await.unwrap());
    assert!(tab.url().await.unwrap().contains("01-form"));

    // --- http iframe: same-origin frame is read once ---
    tab.navigate(
        &format!("http://127.0.0.1:{port}/11-iframe-http.html"),
        WaitUntil::Load,
        T,
    )
    .await
    .unwrap();
    let s = tab.snapshot(true).await.unwrap();
    let names: Vec<_> = s
        .elements
        .iter()
        .map(|e| e["name"].as_str().unwrap_or("").to_string())
        .collect();
    assert_eq!(
        names.iter().filter(|n| *n == "Inner button").count(),
        1,
        "{names:?}"
    );

    // --- actions ---
    tab.navigate(&file_url("12-actions"), WaitUntil::Load, T)
        .await
        .unwrap();
    let s = tab.snapshot(true).await.unwrap();
    assert!(
        s.elements
            .iter()
            .all(|e| e["ref"].as_str().unwrap().contains(":main:"))
    );
    tab.click_ref(find(&s, "Count")).await.unwrap();
    assert_eq!(
        tab.eval("document.getElementById('n').textContent")
            .await
            .unwrap(),
        "1"
    );
    // stale ref after a newer snapshot
    let s2 = tab.snapshot(false).await.unwrap();
    assert!(
        tab.click_ref(find(&s, "Count")).await.is_err(),
        "ref from an older snapshot is refused"
    );
    // type
    tab.type_text(Some(find(&s2, "Name")), "Hello, World", false)
        .await
        .unwrap();
    assert_eq!(
        tab.eval("document.getElementById('v').textContent")
            .await
            .unwrap(),
        "Hello, World"
    );
    tab.type_text(Some(find(&s2, "Name")), "x", true)
        .await
        .unwrap();
    assert_eq!(
        tab.eval("document.getElementById('t').value")
            .await
            .unwrap(),
        "x"
    );
    // long/multiline text goes through insertText
    tab.type_text(Some(find(&s2, "Name")), "line1\nline2", true)
        .await
        .unwrap();
    assert_eq!(
        tab.eval("document.getElementById('t').value")
            .await
            .unwrap(),
        "line1 line2"
    );
    // press
    tab.click_ref(find(&s2, "Keys")).await.unwrap();
    tab.press("Enter").await.unwrap();
    tab.press("Shift+a").await.unwrap();
    tab.press("ArrowDown").await.unwrap();
    assert_eq!(
        tab.eval("document.getElementById('kl').textContent")
            .await
            .unwrap(),
        "Enter;Shift;A;ArrowDown;"
    );
    // select
    let chosen = tab
        .select(find(&s2, "Pick"), &["Beta".to_string()])
        .await
        .unwrap();
    assert_eq!(chosen, vec!["b"]);
    assert_eq!(
        tab.eval("document.getElementById('sv').textContent")
            .await
            .unwrap(),
        "b"
    );
    assert!(
        tab.select(find(&s2, "Pick"), &["Nope".to_string()])
            .await
            .is_err()
    );
    // scroll
    tab.scroll_by(0.0, 600.0, None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let y = tab
        .eval("Math.round(scrollY)")
        .await
        .unwrap()
        .as_f64()
        .unwrap();
    assert!(y >= 500.0, "scrolled {y}");
    let far = s2
        .elements
        .iter()
        .find(|e| e["name"] == "Far button")
        .expect("far button listed");
    tab.scroll_into_view(far["ref"].as_str().unwrap())
        .await
        .unwrap();

    // --- dialogs: the click returns early, the page continues after handling ---
    tab.navigate(&file_url("12-actions"), WaitUntil::Load, T)
        .await
        .unwrap();
    let s3 = tab.snapshot(true).await.unwrap();
    let out = tab.click_ref(find(&s3, "Alert")).await.unwrap();
    match out {
        ActionOutcome::DialogOpened(d) => {
            assert_eq!((d.kind.as_str(), d.message.as_str()), ("alert", "hi there"));
        }
        ActionOutcome::Done => panic!("expected a dialog"),
    }
    assert!(tab.pending_dialog().is_some());
    tab.handle_dialog(true, None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(tab.pending_dialog().is_none());
    assert_eq!(
        tab.eval("document.getElementById('after').textContent")
            .await
            .unwrap(),
        "after-alert"
    );
    let out = tab.click_ref(find(&s3, "Confirm")).await;
    assert!(matches!(out, Err(_) | Ok(ActionOutcome::DialogOpened(_))));
    tab.handle_dialog(false, None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        tab.eval("document.getElementById('cfv').textContent")
            .await
            .unwrap(),
        "false"
    );

    // --- downloads ---
    tab.navigate(&file_url("12-actions"), WaitUntil::Load, T)
        .await
        .unwrap();
    let s4 = tab.snapshot(true).await.unwrap();
    tab.click_ref(find(&s4, "Get file")).await.unwrap();
    let d = b.wait_download(Duration::from_secs(10)).await.unwrap();
    assert_eq!(d.state, "completed");
    assert_eq!(d.suggested_filename, "note.txt");
    assert_eq!(
        std::fs::read_to_string(d.path.unwrap()).unwrap(),
        "hello download"
    );

    // --- screenshots ---
    let png = tab.screenshot(ImageFormat::Png, false).await.unwrap();
    assert_eq!(&png[..4], b"\x89PNG");
    let jpg = tab.screenshot(ImageFormat::Jpeg(60), false).await.unwrap();
    assert_eq!(&jpg[..2], b"\xff\xd8");
    let full = tab.screenshot(ImageFormat::Png, true).await.unwrap();
    assert!(full.len() > 100);

    // --- screencast with pacing (about 30 fps cap) ---
    tab.navigate(&file_url("anim"), WaitUntil::Load, T)
        .await
        .unwrap();
    let frames = Arc::new(Mutex::new(Vec::<(std::time::Instant, u64)>::new()));
    let f2 = frames.clone();
    let cast = Screencast::start(&tab, ScreencastOpts::default(), move |f| {
        f2.lock()
            .unwrap()
            .push((std::time::Instant::now(), f.sequence))
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let raw = cast
        .frames_received
        .load(std::sync::atomic::Ordering::Relaxed);
    cast.stop().await;
    let got = frames.lock().unwrap().clone();
    assert!(got.len() >= 10, "got {} frames", got.len());
    assert!(
        got.windows(2).all(|w| w[1].1 == w[0].1 + 1),
        "sequence is gapless"
    );
    let fps = got.len() as f64 / 3.0;
    assert!(fps <= 31.0, "paced to about 30 fps, got {fps} (raw {raw})");
    let n = got.len();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(frames.lock().unwrap().len(), n, "no frames after stop");

    // --- popups and tab close ---
    tab.navigate(&file_url("12-actions"), WaitUntil::Load, T)
        .await
        .unwrap();
    let sp = tab.snapshot(true).await.unwrap();
    let before = b.tabs().len();
    tab.click_ref(find(&sp, "Popup link")).await.unwrap();
    let mut created = None;
    for _ in 0..50 {
        while let Ok(e) = events.try_recv() {
            if let BrowserEvent::TabCreated(t) = e
                && t.opener_id.is_some()
            {
                created = Some(t);
            }
        }
        if created.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let popup = created.expect("popup target announced");
    assert!(b.tabs().len() > before);
    let ptab = b.attach(&popup.target_id).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let ps = ptab.snapshot(true).await.unwrap();
    assert!(!ps.elements.is_empty());
    ptab.close().await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!ptab.is_alive());
    assert!(ptab.snapshot(false).await.is_err());

    // --- right click and double click dispatch ---
    tab.navigate(&file_url("12-actions"), WaitUntil::Load, T)
        .await
        .unwrap();
    let s5 = tab.snapshot(true).await.unwrap();
    tab.eval("window.dbl=0;document.getElementById('b').addEventListener('dblclick',()=>window.dbl++);window.ctx=0;document.getElementById('b').addEventListener('contextmenu',()=>window.ctx++);1").await.unwrap();
    let c = input_center(&tab, &s5, "Count").await;
    tab.click_at(c.0, c.1, Button::Left, 2, 0).await.unwrap();
    tab.click_at(c.0, c.1, Button::Right, 1, 0).await.unwrap();
    assert_eq!(tab.eval("window.dbl").await.unwrap(), 1);
    assert_eq!(tab.eval("window.ctx").await.unwrap(), 1);

    // --- close: no browser process left ---
    b.close().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        launch::procs_for_profile(&profile).await,
        0,
        "leftover browser processes"
    );
    server.abort();
    let _ = std::fs::remove_dir_all(root);
}

async fn input_center(
    tab: &codebot_browser::tab::Tab,
    snap: &codebot_browser::snapshot::Snapshot,
    name: &str,
) -> (f64, f64) {
    let id = snap.targets[find(snap, name)].backend_node_id;
    let p = codebot_browser::input::node_center(&tab.sess(), id)
        .await
        .unwrap();
    (p.x, p.y)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn drawn_only_fallback_and_dialog_policy() {
    need_chrome!();
    let (b, root) = launch("ghost", DialogPolicy::Accept).await;
    let tab = b.open_tab(&file_url("13-ghost")).await.unwrap();
    let s = tab.snapshot(true).await.unwrap();
    assert!(s.fallback, "strict pass is empty, drawn-only pass runs");
    assert_eq!(s.elements.len(), 1);
    assert_eq!(s.elements[0]["name"], "Ghost");
    // auto-accept policy: alert is closed without a call
    tab.navigate(
        &file_url("12-actions"),
        WaitUntil::Load,
        Duration::from_secs(20),
    )
    .await
    .unwrap();
    let s = tab.snapshot(true).await.unwrap();
    tab.click_ref(find(&s, "Alert")).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(tab.pending_dialog().is_none());
    assert_eq!(
        tab.eval("document.getElementById('after').textContent")
            .await
            .unwrap(),
        "after-alert"
    );
    b.close().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn crash_and_exit_are_reported() {
    need_chrome!();
    let (b, root) = launch("crash", DialogPolicy::Manual).await;
    let tab = b.open_tab("about:blank").await.unwrap();
    let mut ev = b.events();
    let _ = tab
        .cdp()
        .send_timeout(
            "Page.crash",
            serde_json::json!({}),
            Some(tab.session()),
            Duration::from_secs(2),
        )
        .await;
    let mut crashed = false;
    for _ in 0..50 {
        while let Ok(e) = ev.try_recv() {
            crashed |= matches!(e, BrowserEvent::TabCrashed { .. });
        }
        if crashed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(crashed, "crash event");
    assert!(tab.snapshot(false).await.is_err());
    b.close().await;
    let _ = std::fs::remove_dir_all(root);
}
