//! The routing turn of `pump` (a task without an owner): the lead of the channel picks the members who answer.
use super::dispatch::Routed;
use super::dispatch_hooks::DispatchHooks;
use crate::error::AgentResult;
use crate::host::AgentHost;
use serde_json::Value;
use std::sync::Arc;

pub(super) async fn route(_host: &Arc<AgentHost>, _dispatch: &Arc<dyn DispatchHooks>, _channel: Value, _task: Value) -> AgentResult<Routed> {
    Ok(Routed::Next)
}
