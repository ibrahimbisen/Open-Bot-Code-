//! The 10 probe scenarios. They mirror crates/claude/golden/recorder/record.mjs option for option.
use crate::{
    client::*,
    mcp::{SdkMcpServer, ToolDef, ToolHandler},
    sessions,
    trace::TraceSink,
};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::{path::{Path, PathBuf}, sync::Arc, time::Duration};

pub const SCENARIOS: &[&str] =
    &["plain", "tool_allow", "tool_deny", "hook_block", "interrupt", "resume", "image", "mcp", "usage", "session_list", "set_model", "set_permission_mode", "compaction", "elicitation"];

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/q842iQAAAABJRU5ErkJggg==";

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Allow,
    Deny,
    HookBlock,
}

struct ProbeHandler(Mode);

#[async_trait]
impl Handler for ProbeHandler {
    async fn can_use_tool(&self, _req: CanUseToolRequest) -> PermissionDecision {
        match self.0 {
            Mode::Deny => PermissionDecision::Deny { message: "Denied by probe.".into(), interrupt: false },
            _ => PermissionDecision::Allow { updated_input: None },
        }
    }
    async fn elicitation(&self, _request: Value) -> Value {
        json!({"action": "accept", "content": {"answer": "mango"}})
    }
    async fn hook(&self, _id: &str, _input: Value) -> Value {
        if self.0 == Mode::HookBlock { json!({"decision":"block","reason":"Blocked by probe hook."}) } else { json!({}) }
    }
}

struct AddTool;
#[async_trait]
impl ToolHandler for AddTool {
    async fn call(&self, _tool: &str, a: Value) -> Result<Value, String> {
        let s = a["a"].as_f64().unwrap_or(0.0) + a["b"].as_f64().unwrap_or(0.0);
        Ok(json!({"content":[{"type":"text","text": format!("{}", s as i64)}]}))
    }
}

pub struct Env {
    pub executable: PathBuf,
    pub work_root: PathBuf,
    pub out_dir: PathBuf,
    pub env: Vec<(String, String)>,
    /// Extra environment per spawn index (used by the fake CLI to pick the trace segment).
    pub segment_env: Option<String>,
}

fn base(env: &Env, name: &str) -> std::io::Result<LaunchOptions> {
    let dir = env.work_root.join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("hello.txt"), "kiwi-42\n")?;
    Ok(LaunchOptions {
        executable: Some(env.executable.clone()),
        cwd: dir,
        model: Some("haiku".into()),
        session_id: Some(uuid::Uuid::new_v4().to_string()),
        permission_mode: Some("default".into()),
        max_turns: Some(6),
        include_partial_messages: true,
        persist_session: true,
        strict_mcp_config: true,
        env: env.env.clone(),
        ..Default::default()
    })
}

/// Runs a turn to its `result` message. `on_message` can react to each message (e.g. interrupt).
async fn run_turn<F>(s: &mut ClaudeSession, mut on_message: F) -> Result<Value, String>
where
    F: AsyncFnMut(&ClaudeSession, &Value),
{
    loop {
        match tokio::time::timeout(Duration::from_secs(120), s.next_event()).await {
            Err(_) => return Err("timeout waiting for the CLI".into()),
            Ok(None) | Ok(Some(Event::Exited(_))) => return Err("CLI exited before a result".into()),
            Ok(Some(Event::ProtocolError(e))) => return Err(format!("protocol error: {e}")),
            Ok(Some(Event::VersionUnverified(_) | Event::Control(_) | Event::ControlCancelled(_))) => {}
            Ok(Some(Event::Message(m))) => {
                on_message(s, &m).await;
                if m["type"] == "result" {
                    return Ok(m);
                }
            }
        }
    }
}

async fn simple(
    env: &Env,
    name: &str,
    seg: usize,
    tweak: impl FnOnce(&mut LaunchOptions),
    handler: Mode,
    content: Value,
) -> Result<(), String> {
    let mut o = base(env, name).map_err(|e| e.to_string())?;
    tweak(&mut o);
    run_one(env, name, seg, o, handler, content, false).await.map(|_| ())
}

async fn run_one(
    env: &Env,
    name: &str,
    seg: usize,
    mut o: LaunchOptions,
    handler: Mode,
    content: Value,
    after_usage: bool,
) -> Result<LaunchOptions, String> {
    let _ = seg;
    let trace_path = env.out_dir.join(format!("{name}.jsonl"));
    let trace = Arc::new(if seg == 0 { TraceSink::create(&trace_path) } else { TraceSink::append(&trace_path) }.map_err(|e| e.to_string())?);
    if let Some(k) = &env.segment_env {
        o.env.push((k.clone(), seg.to_string()));
    }
    let mut s = ClaudeSession::start(o.clone(), Arc::new(ProbeHandler(handler)), Some(trace)).await.map_err(|e| e.to_string())?;
    s.send_user(content).await.map_err(|e| e.to_string())?;
    let mut interrupted = false;
    let is_interrupt = name == "interrupt";
    let result = run_turn(&mut s, async |sess: &ClaudeSession, m: &Value| {
        if is_interrupt && !interrupted && m["type"] == "assistant" && m["message"]["content"].to_string().contains("\"tool_use\"") {
            interrupted = true;
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let _ = sess.interrupt().await;
        }
    })
    .await;
    if result.is_ok() && after_usage {
        let _ = s.get_context_usage().await;
    }
    s.close().await;
    result.map(|_| o)
}

pub async fn run(env: &Env, name: &str) -> Result<(), String> {
    let text = |t: &str| json!(t);
    match name {
        "plain" => simple(env, name, 0, |o| o.tools = Some(vec![]), Mode::Allow, text("Reply with exactly: pong")).await,
        "tool_allow" => {
            simple(env, name, 0, |o| { o.tools = Some(vec!["Write".into()]); o.permission_prompts = true; }, Mode::Allow,
                text("Use the Write tool to create out.txt in the current directory containing the word hi, then reply: done.")).await
        }
        "tool_deny" => {
            simple(env, name, 0, |o| { o.tools = Some(vec!["Write".into()]); o.permission_prompts = true; }, Mode::Deny,
                text("Use the Write tool to create out.txt in the current directory containing the word hi. If denied, reply: denied.")).await
        }
        "hook_block" => {
            simple(env, name, 0, |o| {
                o.tools = Some(vec!["Read".into()]);
                o.permission_prompts = true;
                o.hooks = vec![HookRegistration { event: "PreToolUse".into(), matcher: None, callback_id: "hook_0".into() }];
            }, Mode::HookBlock, text("Use the Read tool to read hello.txt in the current directory. If blocked, reply: blocked.")).await
        }
        "interrupt" => {
            simple(env, name, 0, |o| { o.tools = Some(vec!["Bash".into()]); o.permission_prompts = true; }, Mode::Allow,
                text("Run exactly this Bash command: node -e \"setTimeout(()=>{},30000)\" and then reply done.")).await
        }
        "resume" => {
            let mut o = base(env, name).map_err(|e| e.to_string())?;
            o.tools = Some(vec![]);
            let first = run_one(env, name, 0, o, Mode::Allow, text("Remember the secret word: kiwi. Reply with: ok"), false).await?;
            let mut o2 = first.clone();
            o2.session_id = None;
            o2.max_turns = Some(3);
            o2.resume = first.session_id.clone();
            run_one(env, name, 1, o2, Mode::Allow, text("What was the secret word? Reply with the word only."), false).await.map(|_| ())
        }
        "image" => {
            simple(env, name, 0, |o| o.tools = Some(vec![]), Mode::Allow, json!([
                {"type":"image","source":{"type":"base64","media_type":"image/png","data":PNG}},
                {"type":"text","text":"What single color is this 1x1 image? One word."}])).await
        }
        "mcp" => {
            let mut o = base(env, name).map_err(|e| e.to_string())?;
            o.tools = Some(vec![]);
            o.permission_prompts = true;
            o.sdk_mcp_servers = vec![SdkMcpServer {
                name: "probe".into(),
                version: "1.0.0".into(),
                tools: vec![ToolDef {
                    name: "add".into(),
                    description: "Add two integers".into(),
                    input_schema: json!({"$schema":"http://json-schema.org/draft-07/schema#","type":"object",
                        "properties":{"a":{"type":"number"},"b":{"type":"number"}},"required":["a","b"]}),
                }],
                handler: Arc::new(AddTool),
            }];
            run_one(env, name, 0, o, Mode::Allow, text("Call the add tool of the probe MCP server with a=2 and b=3, then reply with the sum only."), false)
                .await
                .map(|_| ())
        }
        "usage" => {
            let mut o = base(env, name).map_err(|e| e.to_string())?;
            o.tools = Some(vec![]);
            run_one(env, name, 0, o, Mode::Allow, text("Reply with exactly: ok"), true).await.map(|_| ())
        }
        "set_model" | "set_permission_mode" | "compaction" => two_turns(env, name).await,
        "elicitation" => {
            let mut o = base(env, name).map_err(|e| e.to_string())?;
            o.tools = Some(vec![]);
            o.permission_prompts = true;
            let server = Path::new(env!("CARGO_MANIFEST_DIR")).join("golden/recorder/elicit-server.mjs");
            let cfg = o.cwd.join("mcp.json");
            let body = json!({"mcpServers": {"elicit": {"type": "stdio", "command": "node", "args": [server]}}});
            std::fs::write(&cfg, body.to_string()).map_err(|e| e.to_string())?;
            o.mcp_config_file = Some(cfg);
            run_one(env, name, 0, o, Mode::Allow, text("Call the ask tool of the elicit MCP server, then reply with the answer it returns."), false)
                .await
                .map(|_| ())
        }
        "session_list" => {
            let dir = env.work_root.join("plain");
            let list = sessions::list_sessions(&sessions::SessionPlace::from_env(), &dir.to_string_lossy(), 0, 0);
            let v: Vec<Value> = list
                .iter()
                .map(|s| json!({"sessionId": s.session_id, "summary": s.summary, "firstPrompt": s.first_prompt,
                    "cwd": s.cwd, "gitBranch": s.git_branch, "fileSize": s.file_size, "createdAt": s.created_at}))
                .collect();
            std::fs::write(env.out_dir.join("session_list.json"), serde_json::to_string_pretty(&v).unwrap_or_default())
                .map_err(|e| e.to_string())
        }
        other => Err(format!("unknown scenario {other}")),
    }
}

/// Two user turns on one session with a control request in between (set_model, set_permission_mode) or a
/// `/compact` second turn. Mirrors `runTwo` in golden/recorder/record.mjs.
async fn two_turns(env: &Env, name: &str) -> Result<(), String> {
    let mut o = base(env, name).map_err(|e| e.to_string())?;
    let (first, second) = match name {
        "set_model" => ("Reply with exactly: one", "Reply with exactly: two"),
        "set_permission_mode" => (
            "Reply with exactly: one",
            "Use the Write tool to create out.txt in the current directory containing the word hi, then reply: done.",
        ),
        _ => ("Remember the secret word: kiwi. Reply with: ok", "/compact"),
    };
    o.tools = Some(if name == "set_permission_mode" { vec!["Write".into()] } else { vec![] });
    o.permission_prompts = name == "set_permission_mode";
    let trace_path = env.out_dir.join(format!("{name}.jsonl"));
    let trace = Arc::new(TraceSink::create(&trace_path).map_err(|e| e.to_string())?);
    if let Some(k) = &env.segment_env {
        o.env.push((k.clone(), "0".into()));
    }
    let mut s = ClaudeSession::start(o, Arc::new(ProbeHandler(Mode::Allow)), Some(trace)).await.map_err(|e| e.to_string())?;
    s.send_user(json!(first)).await.map_err(|e| e.to_string())?;
    run_turn(&mut s, async |_: &ClaudeSession, _: &Value| {}).await?;
    match name {
        "set_model" => {
            s.set_model(Some("haiku")).await.map_err(|e| e.to_string())?;
        }
        "set_permission_mode" => {
            s.set_permission_mode("acceptEdits").await.map_err(|e| e.to_string())?;
        }
        _ => {}
    }
    s.send_user(json!(second)).await.map_err(|e| e.to_string())?;
    let r = run_turn(&mut s, async |_: &ClaudeSession, _: &Value| {}).await;
    s.close().await;
    r.map(|_| ())
}

pub fn work_root_default() -> PathBuf {
    std::env::temp_dir().join("wp4-work-rs")
}

#[allow(dead_code)]
fn _unused(_: &Path) {}
