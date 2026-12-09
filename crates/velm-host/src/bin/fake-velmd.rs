//! A stand-in for velmd's sidecar mode, for the supervisor tests. Never staged or shipped.
//!
//! The host gives velmd a cleared environment, so the script comes from `<data-dir>/fake-velmd.json`:
//! `{"starts": ["<mode>", ...], "boards": [{"id","title"}]}`. Start number N (counted in `fake-velmd.count`) runs
//! `starts[N]` (the last entry repeats). Modes:
//!
//! - `normal`: like velmd: bind 127.0.0.1:<--port> (a taken port prints the `startup` error and exits 1), print the
//!   ready line, answer `/api/v1/health`, `GET`/`POST /api/v1/boards` and `POST /api/v1/shutdown` (token and Host
//!   checked), stop on stdin EOF.
//! - `exit:<code>`: exit at once. `error:<code>:<exit>`: print an error line, exit.
//! - `never-ready`: print nothing, wait for stdin EOF.
//! - `slow:<ms>`: wait, then `normal`.
//! - `crash-after:<ms>`: `normal`, then exit 3.
//! - `hang-after:<n>`: `normal`, but requests after the first n are read and never answered.
//! - `ignore-eof`: `normal`, but stdin EOF and the shutdown route are ignored (only a signal or a kill ends it).
//! - `bad-ready`, `old-api`, `wrong-token`: a ready line without port, with `api` 1, or a 401 for every token.
//!
//! Each start appends a line to `fake-velmd.log`: `{"start","args","env","pid","port"}`, and `{"stopped": reason}`
//! when it stops cleanly.
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let Some(dir) = flag("--data-dir").map(PathBuf::from) else {
        println!(
            "{}",
            json!({ "velmd": "error", "code": "usage", "message": "no --data-dir" })
        );
        std::process::exit(64);
    };
    let port: u16 = flag("--port").and_then(|p| p.parse().ok()).unwrap_or(0);
    let script: Value = std::fs::read_to_string(dir.join("fake-velmd.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}));
    let count_file = dir.join("fake-velmd.count");
    let start: usize = std::fs::read_to_string(&count_file)
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0);
    let _ = std::fs::write(&count_file, (start + 1).to_string());
    let starts: Vec<String> = script
        .get("starts")
        .and_then(Value::as_array)
        .map(|l| l.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default();
    let mode = starts
        .get(start)
        .or(starts.last())
        .cloned()
        .unwrap_or_else(|| "normal".to_owned());
    let env: BTreeMap<String, String> = std::env::vars().collect();
    let token = env.get("VELMD_TOKEN").cloned().unwrap_or_default();
    let log = dir.join("fake-velmd.log");
    let env_names: Vec<&String> = env.keys().collect();
    append(
        &log,
        &json!({ "start": start, "mode": mode, "args": args, "env": env_names, "pid": std::process::id(), "port": port }),
    );

    let (name, arg) = mode.split_once(':').map_or((mode.as_str(), ""), |(n, a)| (n, a));
    match name {
        "exit" => std::process::exit(arg.parse().unwrap_or(1)),
        "error" => {
            let (code, exit) = arg.split_once(':').unwrap_or((arg, "1"));
            println!(
                "{}",
                json!({ "velmd": "error", "code": code, "message": "fake failure" })
            );
            std::process::exit(exit.parse().unwrap_or(1));
        }
        "never-ready" => {
            wait_for_eof();
            stopped(&log, "stdin-eof");
        }
        "slow" => {
            std::thread::sleep(Duration::from_millis(arg.parse().unwrap_or(0)));
            serve(&dir, &log, port, &token, &script, Behaviour::default());
        }
        "crash-after" => serve(
            &dir,
            &log,
            port,
            &token,
            &script,
            Behaviour {
                crash_after: arg.parse().ok(),
                ..Behaviour::default()
            },
        ),
        "hang-after" => serve(
            &dir,
            &log,
            port,
            &token,
            &script,
            Behaviour {
                answer_limit: arg.parse().ok(),
                ..Behaviour::default()
            },
        ),
        "ignore-eof" => serve(
            &dir,
            &log,
            port,
            &token,
            &script,
            Behaviour {
                ignore_stop: true,
                ..Behaviour::default()
            },
        ),
        "bad-ready" => {
            println!("{}", json!({ "velmd": "ready" }));
            wait_for_eof();
        }
        "old-api" => serve(
            &dir,
            &log,
            port,
            &token,
            &script,
            Behaviour {
                api: 1,
                ..Behaviour::default()
            },
        ),
        "wrong-token" => serve(
            &dir,
            &log,
            port,
            &token,
            &script,
            Behaviour {
                refuse_token: true,
                ..Behaviour::default()
            },
        ),
        _ => serve(&dir, &log, port, &token, &script, Behaviour::default()),
    }
}

struct Behaviour {
    crash_after: Option<u64>,
    answer_limit: Option<usize>,
    ignore_stop: bool,
    api: u64,
    refuse_token: bool,
}

impl Default for Behaviour {
    fn default() -> Self {
        Self {
            crash_after: None,
            answer_limit: None,
            ignore_stop: false,
            api: 2,
            refuse_token: false,
        }
    }
}

fn serve(_dir: &Path, log: &Path, port: u16, token: &str, script: &Value, behaviour: Behaviour) {
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("fake-velmd: cannot bind 127.0.0.1:{port}: {error}");
            println!(
                "{}",
                json!({ "velmd": "error", "code": "startup", "message": format!("cannot listen on 127.0.0.1:{port}") })
            );
            std::process::exit(1);
        }
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
    eprintln!("fake-velmd: banner on stderr, token {token}");
    println!("not a machine line");
    println!(
        "{}",
        json!({ "velmd": "ready", "port": port, "pid": std::process::id(), "version": "0.0.0-fake", "sha": "fake", "url": format!("http://127.0.0.1:{port}"), "api": behaviour.api })
    );
    let _ = std::io::stdout().flush();

    let boards: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(
        script
            .get("boards")
            .and_then(Value::as_array)
            .map(|l| {
                l.iter()
                    .filter_map(|b| {
                        Some((
                            b.get("id")?.as_str()?.to_owned(),
                            b.get("title").and_then(Value::as_str).unwrap_or("").to_owned(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default(),
    ));
    if !behaviour.ignore_stop {
        let log = log.to_path_buf();
        std::thread::spawn(move || {
            wait_for_eof();
            stopped(&log, "stdin-eof");
        });
    }
    if let Some(ms) = behaviour.crash_after {
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            eprintln!("fake-velmd: crashing on purpose");
            std::process::exit(3);
        });
    }
    let answered = Arc::new(AtomicUsize::new(0));
    let behaviour = Arc::new(behaviour);
    for stream in listener.incoming().flatten() {
        let boards = Arc::clone(&boards);
        let answered = Arc::clone(&answered);
        let behaviour = Arc::clone(&behaviour);
        let token = token.to_owned();
        let log = log.to_path_buf();
        std::thread::spawn(move || handle(stream, port, &token, &boards, &answered, &behaviour, &log));
    }
}

fn handle(
    mut stream: TcpStream,
    port: u16,
    token: &str,
    boards: &Mutex<Vec<(String, String)>>,
    answered: &AtomicUsize,
    behaviour: &Behaviour,
    log: &Path,
) {
    let mut reader = BufReader::new(stream.try_clone().expect("clone"));
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.trim_end().split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    let length: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut body = vec![0u8; length];
    let _ = reader.read_exact(&mut body);
    if let Some(limit) = behaviour.answer_limit
        && answered.fetch_add(1, Ordering::SeqCst) >= limit
    {
        std::thread::sleep(Duration::from_secs(3600));
        return;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let path = parts.next().unwrap_or_default().to_owned();
    let reply = |stream: &mut TcpStream, status: u16, content_type: &str, body: &[u8]| {
        let head = format!(
            "HTTP/1.1 {status} X\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
    };
    if headers.get("host").map(String::as_str) != Some(format!("127.0.0.1:{port}").as_str()) {
        return reply(&mut stream, 403, "text/plain", b"bad host\n");
    }
    if path == "/api/v1/health" {
        let body = json!({ "velmd": "0.0.0-fake", "sha": "fake", "ok": true, "pid": std::process::id(), "mode": "sidecar", "api": behaviour.api });
        return reply(&mut stream, 200, "application/json", body.to_string().as_bytes());
    }
    let authorised = !behaviour.refuse_token
        && headers.get("authorization").map(String::as_str) == Some(format!("Bearer {token}").as_str());
    if !authorised {
        return reply(&mut stream, 401, "text/plain", b"sign in, or send a bearer token\n");
    }
    match (method.as_str(), path.as_str()) {
        ("GET", "/api/v1/boards") => {
            let rows: Vec<Value> = boards
                .lock()
                .unwrap()
                .iter()
                .map(|(id, title)| json!({ "id": id, "title": title, "items": 1, "modified": 1_700_000_000_000u64 }))
                .collect();
            reply(
                &mut stream,
                200,
                "application/json",
                Value::Array(rows).to_string().as_bytes(),
            );
        }
        ("POST", "/api/v1/boards") => {
            let name = String::from_utf8_lossy(&body).trim().to_owned();
            if name.is_empty() {
                return reply(&mut stream, 400, "text/plain", b"a board needs a name\n");
            }
            let stem: String = name
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() {
                        c.to_ascii_lowercase()
                    } else {
                        '-'
                    }
                })
                .collect();
            let mut list = boards.lock().unwrap();
            let mut id = stem.clone();
            let mut n = 2;
            while list.iter().any(|(existing, _)| *existing == id) {
                id = format!("{stem}-{n}");
                n += 1;
            }
            list.push((id.clone(), name.clone()));
            reply(
                &mut stream,
                200,
                "application/json",
                json!({ "id": id, "title": name }).to_string().as_bytes(),
            );
        }
        ("POST", "/api/v1/shutdown") => {
            reply(&mut stream, 204, "text/plain", b"");
            if !behaviour.ignore_stop {
                stopped(log, "shutdown-route");
            }
        }
        _ => reply(&mut stream, 404, "text/plain", b"not found\n"),
    }
}

fn wait_for_eof() {
    let mut sink = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut sink);
}

fn stopped(log: &Path, reason: &str) -> ! {
    println!("{}", json!({ "velmd": "stopped", "reason": reason }));
    append(log, &json!({ "stopped": reason }));
    std::process::exit(0);
}

fn append(path: &Path, value: &Value) {
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{value}");
    }
}
