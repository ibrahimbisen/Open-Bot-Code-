use crate::{dispatch, password};
use codebot_bridge::protocol::RpcError;
use codebot_bridge::server::{Call, Registry};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

pub const OP_RUN: &str = "catalog:password.opRun";
pub const PROTON_RUN: &str = "catalog:password.protonRun";
pub const OUTPUT_EVENT: &str = "catalog:password.output";
pub const ASYNC_METHODS: &[&str] = &[OP_RUN, PROTON_RUN];

pub fn methods() -> Vec<&'static str> {
    dispatch::METHODS.iter().chain(ASYNC_METHODS.iter()).copied().collect()
}

pub fn register(registry: &mut Registry) {
    for method in dispatch::METHODS {
        registry.register(method, |call: Call| async move {
            let (method, params) = (call.method, call.params);
            tokio::task::spawn_blocking(move || dispatch::call(&method, &params))
                .await
                .map_err(|e| RpcError::internal(format!("The catalog task failed: {e}")))?
                .map_err(|e| RpcError::new(e.code, e.message))
        });
    }
    registry.register(OP_RUN, op_run);
    registry.register(PROTON_RUN, proton_run);
}

fn params<T: for<'de> Deserialize<'de>>(value: Value) -> Result<T, RpcError> {
    serde_json::from_value(value).map_err(|e| RpcError::invalid_params(format!("Invalid parameters: {e}")))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpRunParams {
    executable: String,
    args: Vec<String>,
    env: Option<BTreeMap<String, String>>,
    timeout_ms: Option<u64>,
}

async fn op_run(call: Call) -> Result<Value, RpcError> {
    let p: OpRunParams = params(call.params)?;
    let timeout = p.timeout_ms.map_or(password::OP_CLI_TIMEOUT, Duration::from_millis);
    let parent = p.env.unwrap_or_else(password::process_env);
    let keep = |text: &str| text.to_owned();
    match password::run_op_cli(&PathBuf::from(&p.executable), &p.args, &parent, timeout, &call.cancel, &keep).await {
        Ok(stdout) => Ok(json!({ "stdout": stdout })),
        Err(password::OpFailure::AppUnreachable { stderr }) => Ok(json!({ "failure": { "kind": "appUnreachable", "stderr": stderr } })),
        Err(password::OpFailure::Cli { detail, forbidden }) => Ok(json!({ "failure": { "kind": "cli", "detail": detail, "forbidden": forbidden } })),
        Err(password::OpFailure::Cancelled) => Err(RpcError::new(codebot_bridge::protocol::code::CANCELLED, "The request was cancelled.")),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProtonRunParams {
    executable: String,
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    parent_env: Option<BTreeMap<String, String>>,
    timeout_ms: u64,
    stream: Option<String>,
}

async fn proton_run(call: Call) -> Result<Value, RpcError> {
    let p: ProtonRunParams = params(call.params)?;
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<(password::StreamKind, String)>();
    let forwarder = p.stream.clone().map(|stream| {
        let events = call.events.clone();
        tokio::spawn(async move {
            while let Some((kind, text)) = receiver.recv().await {
                events.emit(OUTPUT_EVENT, json!({ "stream": stream, "kind": kind, "text": text })).await;
            }
        })
    });
    let forward = forwarder.as_ref().map(|_| sender);
    let parent = p.parent_env.unwrap_or_else(password::process_env);
    let result = password::run_proton_pass_cli_streaming(&PathBuf::from(&p.executable), &p.args, &parent, &p.env, Duration::from_millis(p.timeout_ms), &call.cancel, forward).await;
    if let Some(task) = forwarder {
        let _ = task.await;
    }
    match result {
        Ok(output) => Ok(json!({ "code": output.code, "stdout": output.stdout, "stderr": output.stderr })),
        Err(password::CliRunError::Cancelled) => Err(RpcError::new(codebot_bridge::protocol::code::CANCELLED, "The request was cancelled.")),
        Err(password::CliRunError::Spawn(_)) => Err(RpcError::new(crate::FAILED, "Could not connect Proton Pass. Connect again.")),
    }
}
