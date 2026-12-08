//! Spike driver: `spike <fetch|check|diff|perf|soak> [args]`. Everything lives outside the repo
//! under CB_SPIKE_ROOT (default /Users/ibrahimbisen/CodeBot/browser-spike).
use codebot_browser_spike::{Res, cdp::Cdp, download, err, launch::*, ops::Page, proxy};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::atomic::Ordering, time::{Duration, Instant}};

fn root() -> PathBuf {
    std::env::var("CB_SPIKE_ROOT").map(Into::into).unwrap_or_else(|_| "/Users/ibrahimbisen/CodeBot/browser-spike".into())
}
fn manifest() -> PathBuf {
    env!("CARGO_MANIFEST_DIR").into()
}
fn fixture(name: &str) -> String {
    format!("file://{}/fixtures/{name}.html", manifest().display())
}
fn exe() -> Res<PathBuf> {
    download::ensure_chrome(&root().join("chrome"), false)
}
fn headless() -> bool {
    std::env::var("HEADFUL").is_err()
}
fn med(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    if v.is_empty() { 0.0 } else { v[v.len() / 2] }
}
fn pct(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    if v.is_empty() { 0.0 } else { v[((v.len() as f64 - 1.0) * p) as usize] }
}
async fn close(mut l: Launched, cdp: &Cdp) {
    let _ = cdp.send("Browser.close", json!({}), None).await;
    if tokio::time::timeout(Duration::from_secs(10), l.child.wait()).await.is_err() {
        let _ = l.child.kill().await;
    }
}
async fn start(name: &str, o: &LaunchOpts) -> Res<(Launched, Cdp)> {
    let l = launch(&exe()?, &root().join("profiles").join(name), o).await?;
    let cdp = Cdp::connect(&l.ws_url).await?;
    Ok((l, cdp))
}
fn opts(proxy: Option<String>) -> LaunchOpts {
    LaunchOpts { proxy, headless: headless(), extra: vec![] }
}

#[tokio::main]
async fn main() -> Res<()> {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("fetch") => {
            let t = Instant::now();
            let p = download::ensure_chrome(&root().join("chrome"), a.get(2).is_some_and(|x| x == "--record"))?;
            println!("chrome at {} ({:?}); install size {} MiB", p.display(), t.elapsed(), download::dir_size(&root().join("chrome")) / 1048576);
            Ok(())
        }
        Some("check") => check().await,
        Some("diff") => diff().await,
        Some("perf") => perf().await,
        Some("soak") => soak(a.get(2).and_then(|x| x.parse().ok()).unwrap_or(10.0)).await,
        _ => err("usage: spike <fetch|check|diff|perf|soak>"),
    }
}

async fn text_of(p: &Page, sel: &str) -> Res<String> {
    Ok(p.eval(&format!("document.querySelector({sel:?})?.textContent ?? null")).await?.as_str().unwrap_or("").to_string())
}

async fn check() -> Res<()> {
    let pr = root().join("profiles");
    let _ = std::fs::remove_dir_all(&pr);
    // 1. cold/warm start
    let mut t_ws = vec![];
    let mut t_load = vec![];
    for i in 0..5 {
        let t0 = Instant::now();
        let (l, cdp) = start(&format!("start{i}"), &opts(None)).await?;
        let ws = l.spawn_to_ws_ms as f64;
        let p = Page::open(&cdp, "about:blank").await?;
        p.navigate(&fixture("01-form")).await?;
        let total = t0.elapsed().as_millis() as f64;
        println!("start run {i}: spawn->devtools {ws} ms, spawn->fixture loaded {total} ms (run 0 is first launch after extract)");
        t_ws.push(ws);
        t_load.push(total);
        close(l, &cdp).await;
    }
    println!("start median: devtools {} ms, loaded {} ms", med(&mut t_ws), med(&mut t_load));
    // 2. persistence + 3. proxy per profile
    let pa = proxy::start("proxy-A", None).await;
    let pb = proxy::start("proxy-B", None).await;
    let pc = proxy::start("proxy-C-auth", Some("user:pw")).await;
    let url = "http://proxytest.test/";
    for (name, port) in [("profA", pa.port), ("profB", pb.port)] {
        let (l, cdp) = start(name, &opts(Some(format!("http://127.0.0.1:{port}")))).await?;
        let p = Page::open(&cdp, "about:blank").await?;
        p.navigate(url).await?;
        println!("proxy {name}: page says {:?}", text_of(&p, "#who").await?);
        close(l, &cdp).await;
    }
    // no proxy profile must not reach proxies
    let (l, cdp) = start("profDirect", &opts(None)).await?;
    let p = Page::open(&cdp, "about:blank").await?;
    let direct = p.navigate("http://proxytest.test/").await;
    println!("direct profile to proxytest.test: {:?} (expected failure, no proxy)", direct.as_ref().map(|_| "loaded").map_err(|e| e.to_string()));
    close(l, &cdp).await;
    println!("proxy hits: A={} B={}", pa.hits.load(Ordering::Relaxed), pb.hits.load(Ordering::Relaxed));
    // auth proxy
    {
        let (l, cdp) = start("profC", &opts(Some(format!("http://127.0.0.1:{}", pc.port)))).await?;
        let p = Page::open(&cdp, "about:blank").await?;
        let mut ev = cdp.subscribe();
        let (c2, s2) = (cdp.clone(), p.session.clone());
        tokio::spawn(async move {
            while let Ok(e) = ev.recv().await {
                if e.method == "Fetch.authRequired" {
                    let _ = c2.send("Fetch.continueWithAuth", json!({"requestId": e.params["requestId"], "authChallengeResponse": {"response":"ProvideCredentials","username":"user","password":"pw"}}), Some(&s2)).await;
                } else if e.method == "Fetch.requestPaused" {
                    let _ = c2.send("Fetch.continueRequest", json!({"requestId": e.params["requestId"]}), Some(&s2)).await;
                }
            }
        });
        cdp.send("Fetch.enable", json!({"handleAuthRequests": true}), Some(&p.session)).await?;
        p.navigate(url).await?;
        println!("proxy auth: page says {:?}, 407 challenges {}", text_of(&p, "#who").await?, pc.auth_challenges.load(Ordering::Relaxed));
        close(l, &cdp).await;
    }
    // persistence
    {
        let (l, cdp) = start("persist", &opts(Some(format!("http://127.0.0.1:{}", pa.port)))).await?;
        let p = Page::open(&cdp, "about:blank").await?;
        p.navigate(url).await?;
        p.eval("document.cookie='k=v1; max-age=86400; path=/'; localStorage.setItem('ls','L1'); 1").await?;
        close(l, &cdp).await;
        let (l, cdp) = start("persist", &opts(Some(format!("http://127.0.0.1:{}", pa.port)))).await?;
        let p = Page::open(&cdp, "about:blank").await?;
        p.navigate(url).await?;
        let got = p.eval("document.cookie + '|' + localStorage.getItem('ls')").await?;
        println!("persistence after restart: {got} (expected k=v1|L1)");
        close(l, &cdp).await;
    }
    // disk
    println!("disk: chrome install {} MiB; one used profile {} MiB; zip download 191 MiB", download::dir_size(&root().join("chrome")) / 1048576, download::dir_size(&pr.join("persist")) / 1048576);
    println!("leftover browser processes under profiles: {}", procs_for_profile(&pr).await);
    Ok(())
}

async fn diff() -> Res<()> {
    let out = root().join("out");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out)?;
    let (l, cdp) = start("diff", &opts(None)).await?;
    let mut total_diffs = 0;
    let names: Vec<String> = (1..=10)
        .map(|i| {
            std::fs::read_dir(manifest().join("fixtures")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string())
                .find(|n| n.starts_with(&format!("{i:02}-"))).unwrap().trim_end_matches(".html").to_string()
        })
        .collect();
    for n in &names {
        let p = Page::open(&cdp, "about:blank").await?;
        p.navigate(&fixture(n)).await?;
        let (mut rt, mut rust_ms) = (Duration::ZERO, 0);
        for _ in 0..1 {
            let t = Instant::now();
            let s = p.snapshot().await?;
            rt = t.elapsed();
            rust_ms = rt.as_millis();
            std::fs::write(out.join(format!("{n}.rust.json")), serde_json::to_string_pretty(&s.json)?)?;
        }
        let ts_file = out.join(format!("{n}.ts.json"));
        let t = Instant::now();
        let st = tokio::process::Command::new("bun")
            .args(["run", "--tsconfig-override", "crates/browser-spike/tools/tsconfig.json", "crates/browser-spike/tools/ts-snapshot.ts", &l.ws_url, &p.target_id, ts_file.to_str().unwrap()])
            .current_dir(manifest().join("../.."))
            .output()
            .await?;
        let ts_ms = t.elapsed().as_millis();
        if !st.status.success() {
            println!("{n}: TS reference FAILED: {}", String::from_utf8_lossy(&st.stderr).lines().take(5).collect::<Vec<_>>().join(" / "));
            total_diffs += 1;
            continue;
        }
        let r: Value = serde_json::from_slice(&std::fs::read(out.join(format!("{n}.rust.json")))?)?;
        let t_: Value = serde_json::from_slice(&std::fs::read(&ts_file)?)?;
        let mut d = vec![];
        if r["text"] != t_["text"] { d.push(format!("text differs: rust={:?} ts={:?}", r["text"], t_["text"])); }
        if r["truncated"] != t_["truncated"] { d.push(format!("truncated rust={} ts={}", r["truncated"], t_["truncated"])); }
        let (re, te) = (r["elements"].as_array().unwrap(), t_["elements"].as_array().unwrap());
        if re.len() != te.len() { d.push(format!("element count rust={} ts={}", re.len(), te.len())); }
        for (i, (x, y)) in re.iter().zip(te).enumerate() {
            if x != y { d.push(format!("element {i}: rust={x} ts={y}")); }
        }
        println!("{n}: {} elements rust / {} ts; rust {} ms (snapshot only), ts {} ms (incl. bun start); {} differences", re.len(), te.len(), rust_ms.max(rt.as_millis()), ts_ms, d.len());
        for x in &d { println!("    {x}"); }
        total_diffs += d.len();
        cdp.send("Target.closeTarget", json!({"targetId": p.target_id}), None).await?;
    }
    println!("total differences: {total_diffs}");
    close(l, &cdp).await;
    Ok(())
}

async fn perf() -> Res<()> {
    let (l, cdp) = start("perf", &opts(None)).await?;
    println!("mode: {}", if headless() { "headless=new" } else { "headful" });
    // screenshot
    let p = Page::open(&cdp, "about:blank").await?;
    p.navigate(&fixture("07-longlist")).await?;
    let mut jp = vec![]; let mut pn = vec![]; let (mut jb, mut pb) = (0, 0);
    for _ in 0..20 { let t = Instant::now(); jb = p.screenshot(true).await?.len(); jp.push(t.elapsed().as_secs_f64() * 1e3); }
    for _ in 0..20 { let t = Instant::now(); pb = p.screenshot(false).await?.len(); pn.push(t.elapsed().as_secs_f64() * 1e3); }
    println!("screenshot 1280x800: jpeg median {:.0} ms ({} KiB), png median {:.0} ms ({} KiB)", med(&mut jp), jb / 1024, med(&mut pn), pb / 1024);
    // snapshot timing on the 260-item page
    let mut st = vec![];
    for _ in 0..10 { let t = Instant::now(); p.snapshot().await?; st.push(t.elapsed().as_secs_f64() * 1e3); }
    println!("snapshot 260-item page: median {:.0} ms", med(&mut st));
    cdp.send("Target.closeTarget", json!({"targetId": p.target_id}), None).await?;
    // screencast fps on animated page
    let p = Page::open(&cdp, "about:blank").await?;
    p.navigate(&fixture("anim")).await?;
    for (q, w) in [(60u32, 1280u32), (60, 640)] {
        let mut rx = p.start_screencast(q, w, 800).await?;
        let t0 = Instant::now();
        let (mut stamps, mut bytes) = (vec![], 0usize);
        while t0.elapsed() < Duration::from_secs(10) {
            if let Ok(Some((at, n))) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await { stamps.push(at); bytes += n; }
        }
        p.stop_screencast().await?;
        let mut gaps: Vec<f64> = stamps.windows(2).map(|w| (w[1] - w[0]).as_secs_f64() * 1e3).collect();
        // simulate the app's 33 ms pacer
        let mut last = None; let mut paced = 0;
        for s in &stamps { if last.is_none_or(|l: Instant| (*s - l).as_millis() >= 33) { paced += 1; last = Some(*s); } }
        println!("screencast jpeg q{q} maxW {w}: {:.1} fps raw, {:.1} fps after 33 ms pacer, gap p50 {:.0} ms p95 {:.0} ms, {} KiB/frame, {:.1} Mbit/s", stamps.len() as f64 / 10.0, paced as f64 / 10.0, med(&mut gaps.clone()), pct(&mut gaps, 0.95), bytes / stamps.len().max(1) / 1024, bytes as f64 * 8.0 / 10.0 / 1e6);
        drop(rx);
    }
    // input latency on a static page
    p.navigate(&fixture("latency")).await?;
    let mut rx = p.start_screencast(60, 1280, 800).await?;
    tokio::time::sleep(Duration::from_millis(800)).await;
    while rx.try_recv().is_ok() {}
    p.eval("document.getElementById('i').focus(); 1").await?;
    tokio::time::sleep(Duration::from_millis(400)).await;
    while rx.try_recv().is_ok() {}
    let (mut ack, mut key_frame, mut click_frame, mut dispatch_all) = (vec![], vec![], vec![], vec![]);
    for i in 0..30 {
        while rx.try_recv().is_ok() {}
        let t = Instant::now();
        p.cdp.send("Input.dispatchKeyEvent", json!({"type":"keyDown","text":"a","key":"a"}), Some(&p.session)).await?;
        ack.push(t.elapsed().as_secs_f64() * 1e3);
        p.cdp.send("Input.dispatchKeyEvent", json!({"type":"keyUp","key":"a"}), Some(&p.session)).await?;
        dispatch_all.push(t.elapsed().as_secs_f64() * 1e3);
        if let Ok(Some((at, _))) = tokio::time::timeout(Duration::from_secs(1), rx.recv()).await { key_frame.push((at - t).as_secs_f64() * 1e3); }
        let _ = i;
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    let v = p.eval("document.getElementById('i').value.length").await?;
    // click latency
    let snap = p.snapshot().await?;
    let idx = snap.json["elements"].as_array().unwrap().iter().position(|e| e["name"] == "Click me").unwrap();
    for _ in 0..15 {
        p.eval("document.getElementById('o').textContent='.'; 1").await?;
        tokio::time::sleep(Duration::from_millis(250)).await;
        while rx.try_recv().is_ok() {}
        let t = Instant::now();
        p.click_node(snap.backend_ids[idx]).await?;
        if let Ok(Some((at, _))) = tokio::time::timeout(Duration::from_secs(1), rx.recv()).await { click_frame.push((at - t).as_secs_f64() * 1e3); }
    }
    println!("typed {v} chars. input: keyDown CDP ack median {:.1} ms, key down+up dispatch median {:.1} ms, key -> next screencast frame median {:.0} ms (p95 {:.0}, n={})", med(&mut ack), med(&mut dispatch_all), med(&mut key_frame.clone()), pct(&mut key_frame.clone(), 0.95), key_frame.len());
    println!("click (move+press+release) -> next screencast frame median {:.0} ms (p95 {:.0}, n={})", med(&mut click_frame.clone()), pct(&mut click_frame.clone(), 0.95), click_frame.len());
    p.stop_screencast().await?;
    println!("browser tree RSS idle-ish: {} MiB", tree_rss_kib(l.child.id().unwrap_or(0)).await / 1024);
    close(l, &cdp).await;
    Ok(())
}

async fn soak(minutes: f64) -> Res<()> {
    let prof = root().join("profiles").join("soak");
    let _ = std::fs::remove_dir_all(&prof);
    let (l, cdp) = start("soak", &opts(None)).await?;
    let pid = l.child.id().unwrap_or(0);
    let anim = Page::open(&cdp, "about:blank").await?;
    anim.navigate(&fixture("anim")).await?;
    let mut rx = anim.start_screencast(60, 1280, 800).await?;
    let frames = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let f2 = frames.clone();
    tokio::spawn(async move { while rx.recv().await.is_some() { f2.fetch_add(1, Ordering::Relaxed); } });
    let names = ["01-form", "02-links", "04-aria", "05-shadow", "06-iframe", "07-longlist", "09-dialogstates", "latency"];
    let start_t = Instant::now();
    let (mut iter, mut errors, mut last_sample) = (0usize, 0usize, Instant::now() - Duration::from_secs(60));
    println!("t_min,rss_mib,procs,frames_total,iterations,errors");
    let r0 = tree_rss_kib(pid).await / 1024;
    while start_t.elapsed().as_secs_f64() < minutes * 60.0 {
        let n = names[iter % names.len()];
        let r: Res<()> = async {
            let p = Page::open(&cdp, "about:blank").await?;
            p.navigate(&fixture(n)).await?;
            let s = p.snapshot().await?;
            if let Some(id) = s.backend_ids.first() { let _ = p.click_node(*id).await; }
            p.screenshot(true).await?;
            cdp.send("Target.closeTarget", json!({"targetId": p.target_id}), None).await?;
            Ok(())
        }.await;
        if let Err(e) = r { errors += 1; eprintln!("iteration {iter} {n}: {e}"); }
        iter += 1;
        if last_sample.elapsed() >= Duration::from_secs(30) {
            last_sample = Instant::now();
            println!("{:.1},{},{},{},{},{}", start_t.elapsed().as_secs_f64() / 60.0, tree_rss_kib(pid).await / 1024, procs_for_profile(&prof).await, frames.load(Ordering::Relaxed), iter, errors);
        }
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
    let r1 = tree_rss_kib(pid).await / 1024;
    println!("soak done: {iter} iterations, {errors} errors, RSS {r0} -> {r1} MiB, avg screencast {:.1} fps", frames.load(Ordering::Relaxed) as f64 / start_t.elapsed().as_secs_f64());
    close(l, &cdp).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    println!("processes left after close: {}", procs_for_profile(&prof).await);
    Ok(())
}
