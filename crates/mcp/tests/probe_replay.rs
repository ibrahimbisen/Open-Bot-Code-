//! Replays `tests/fixtures/mcp-probe.json` (recorded by `tools/record-probe.ts` from the TypeScript probe and the MCP
//! SDK client) against the same local mock servers (`tools/mock-mcp-server.mjs`), so the Rust probe must give the
//! same tool counts, names, needs and texts. The mocks run on Node (`node` on the PATH); without it the test only
//! says so. Run: `$OBC/tools/heavy.sh cargo test -p codebot-mcp --test probe_replay`.

use codebot_mcp::probe::{CallOutcome, ProbeEnv, SignInPlace, call_mcp_server_tool, inspect_mcp_server};
use codebot_mcp::shapes::{McpToolRuntimes, Platform};
use codebot_runtime::tools::net::mcp::McpServerConfig;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

struct Mock(Child);

impl Drop for Mock {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn find_node() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let names: &[&str] = if cfg!(windows) { &["node.exe", "node.cmd"] } else { &["node"] };
    std::env::split_paths(&path)
        .flat_map(|folder| names.iter().map(move |name| folder.join(name)))
        .find(|file| file.is_file())
}

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn start_web_mock(node: &Path, script: &Path) -> (Mock, u16) {
    let mut child = Command::new(node)
        .arg(script)
        .arg("http")
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start the web mock");
    let stdout = child.stdout.take().expect("mock stdout");
    let mut line = String::new();
    BufReader::new(stdout).read_line(&mut line).expect("mock port");
    let port = line.trim().strip_prefix("PORT ").and_then(|port| port.parse().ok()).expect("PORT line");
    (Mock(child), port)
}

fn closed_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.local_addr().expect("address").port()
}

/// The fixture's placeholders: `PORT`, `CLOSED` and `"MOCK"` (the script path).
struct Places {
    port: String,
    closed: String,
    mock: String,
}

impl Places {
    fn live(&self, value: &Value) -> Value {
        let text = value
            .to_string()
            .replace("CLOSED", &self.closed)
            .replace("PORT", &self.port)
            .replace("\"MOCK\"", &serde_json::to_string(&self.mock).expect("json"));
        serde_json::from_str(&text).expect("json")
    }

    fn recorded(&self, value: &Value) -> Value {
        let text =
            value.to_string().replace(&self.port, "PORT").replace(&self.closed, "CLOSED").replace(&self.mock, "MOCK");
        serde_json::from_str(&text).expect("json")
    }
}

fn call_json(outcome: CallOutcome) -> Value {
    match outcome {
        CallOutcome::Result(result) => json!({ "result": result }),
        CallOutcome::Error { error, refused_scope: None } => json!({ "error": error }),
        CallOutcome::Error { error, refused_scope: Some(scope) } => json!({ "error": error, "refusedScope": scope }),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_probe_matches_electron() {
    let Some(node) = find_node() else {
        eprintln!("probe_replay: no `node` on the PATH, the mock servers cannot run; skipped");
        return;
    };
    let script = crate_dir().join("tools").join("mock-mcp-server.mjs");
    let fixture: Value = serde_json::from_str(
        &std::fs::read_to_string(crate_dir().join("tests/fixtures/mcp-probe.json")).expect("fixture"),
    )
    .expect("fixture json");
    let (_web, port) = start_web_mock(&node, &script);
    let places = Places {
        port: port.to_string(),
        closed: closed_port().to_string(),
        mock: script.to_string_lossy().into_owned(),
    };
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".to_owned());
    let path = std::env::var("PATH").ok();
    let env = ProbeEnv { fetch: codebot_mcp::fetch::global(), platform: Platform::fixed(&home, path) };
    let tools = McpToolRuntimes::none();
    let mut mismatches = Vec::new();
    let steps = fixture["steps"].as_array().expect("steps");
    // The mock of the stateless protocol imports `@modelcontextprotocol/server` from the repository's node_modules; the
    // Rust CI job installs no Node packages, so those steps cannot run there and are skipped (every other step runs).
    let has_modern_server = crate_dir().join("../../node_modules/@modelcontextprotocol/server").exists();
    for step in steps {
        let name = step["name"].as_str().unwrap_or_default();
        if !has_modern_server && step["config"]["url"].as_str().is_some_and(|url| url.contains("/modern")) {
            eprintln!("probe_replay: {name} skipped, @modelcontextprotocol/server is not installed");
            continue;
        }
        let config = McpServerConfig::from_json(&places.live(&step["config"])).expect("config");
        let outcome = if step["op"] == "call" {
            let args = step.get("args").cloned().unwrap_or_else(|| json!({}));
            let tool = step["tool"].as_str().unwrap_or_default();
            match call_mcp_server_tool(&config, tool, &args, &tools, None, &env).await {
                Ok(outcome) => call_json(outcome),
                Err(failure) => json!({ "thrown": failure.to_js_string() }),
            }
        } else {
            let timeout = step.get("timeoutMs").and_then(Value::as_u64).map(Duration::from_millis);
            let place = step.get("place").and_then(Value::as_str).and_then(SignInPlace::parse);
            match inspect_mcp_server(&config, timeout, &tools, None, place, &env).await {
                Ok(outcome) => outcome.to_json(),
                Err(failure) => json!({ "thrown": failure.to_js_string() }),
            }
        };
        let got = places.recorded(&outcome);
        if got != step["outcome"] {
            mismatches.push(format!("{name}:\n  want {}\n  got  {}", step["outcome"], got));
        }
    }
    assert!(mismatches.is_empty(), "{} of {} steps differ:\n{}", mismatches.len(), steps.len(), mismatches.join("\n"));
}
