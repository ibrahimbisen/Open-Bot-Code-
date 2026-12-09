//! The memory tools in the router (`search_memories`, `list_memories`, `set_memory_inclusion`, `remember`,
//! `forget_memory`): the checks that sit in front of `AgentMemories.handleTool` in `#handleCodeBotTool`.
//!
//! 1. `remember` in a channel that keeps its own memory ("isolated") saves a channel memory (this check comes first, so
//!    it works when the agent's own memory is off).
//! 2. A memory tool of an agent whose memory is off gets a fixed refusal.
//! 3. Everything else goes to [`AgentMemories::handle_tool`].

use super::router::{Ctx, Handler};
use super::{HandlerResult, ToolCall, tool_failure, tool_result};
use crate::memory::agent_memories::{AGENT_MEMORY_TOOLS, AgentMemories, MemoryHost};
use crate::memory::backend::MemoryBackend;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const MEMORY_OFF: &str = "CodeBot memory is off for you, so this tool does not work. Use a connected memory app instead, or tell the user that they can turn on CodeBot memory in your settings.";
const ISOLATED_MEMORY_ID: &str = "This channel is isolated, so a memory from it cannot change your own memories. Save the corrected fact without memoryId: it becomes a channel memory.";

/// The channel side of an isolated-channel `remember`.
pub trait ChannelMemory {
    /// The channel of this execution thread when it exists and is isolated.
    fn isolated_channel(&mut self, execution_thread_id: &str) -> Option<String>;
    /// `channels.tool(channelId, sender, turnId, callId, "channel_remember", { text })`; the error text when it fails.
    fn remember(
        &mut self,
        channel_id: &str,
        sender: &str,
        turn_id: &str,
        call_id: &str,
        text: &Value,
    ) -> Result<Value, String>;
}

/// The memory tools of the router. `memories` is shared with the memory review and the turn lifecycle (`finish_turn`).
pub struct MemoryTools<B: MemoryBackend, H: MemoryHost, C: ChannelMemory> {
    pub memories: Arc<Mutex<AgentMemories<B, H>>>,
    pub channels: C,
    /// `agentMemoryEnabled(agent)`.
    pub memory_enabled: Box<dyn Fn(&str) -> bool + Send>,
    /// `hooks.turnUnfinished(turnId)`: the turn still runs, so a change is staged until it ends.
    pub turn_unfinished: Box<dyn Fn(&str) -> bool + Send>,
}

impl<B: MemoryBackend + Send, H: MemoryHost + Send, C: ChannelMemory + Send> Handler
    for MemoryTools<B, H, C>
{
    fn tools(&self) -> Vec<String> {
        AGENT_MEMORY_TOOLS.iter().map(|t| t.to_string()).collect()
    }

    fn handle(&mut self, call: &ToolCall, ctx: &Ctx<'_>) -> HandlerResult {
        let sender = ctx.sender_agent_id;
        let mut memories = self.memories.lock().unwrap_or_else(|e| e.into_inner());
        if call.tool == "remember" {
            let execution_thread = memories.host().public_thread_id(sender, &call.thread_id);
            if let Some(channel) = self.channels.isolated_channel(&execution_thread) {
                let args = call.args().as_object().cloned().unwrap_or_default();
                if args.contains_key("memoryId") {
                    return Ok(Some(tool_failure(ISOLATED_MEMORY_ID)));
                }
                let text = args.get("text").cloned().unwrap_or(Value::Null);
                let result = self
                    .channels
                    .remember(&channel, sender, &call.turn_id, &call.call_id, &text)
                    .map_err(super::ToolError::Failed)?;
                let accepted = result.get("accepted").and_then(Value::as_bool) == Some(true);
                return Ok(Some(tool_result(&if accepted {
                    json!({
                        "status": "saved",
                        "savedAs": "channel memory",
                        "note": "This channel is isolated: the members of this channel see the memory here, and your other chats do not.",
                    })
                } else {
                    result
                })));
            }
        }
        if !(self.memory_enabled)(sender) {
            return Ok(Some(tool_failure(MEMORY_OFF)));
        }
        let running = (self.turn_unfinished)(&call.turn_id);
        Ok(memories.handle_tool(call, sender, ctx.redact_for_agent, running))
    }
}
