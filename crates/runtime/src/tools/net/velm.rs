//! The agents' Velm tools (`velm_*`, crate `codebot-velm-tools`) in the network router: the Velm block of
//! `#handleCodeBotTool` (`src/backend/agent/codebot-tool-router.ts`, `velm-tool-guard.ts`, `handleVelmTool`).
//!
//! On only while `CODEBOT_VELM` is on (macOS and Windows, [`codebot_velm_tools::enabled`]); while it is off the router
//! does not claim the tools, so the call goes on to the TypeScript, which answers that Velm is not available. The boards
//! are this computer's, so the CRM's three refusals come first: a team member's message, an agent that team members
//! can see, an external chat or a channel. Then the tool runs on a blocking thread (HTTP to velmd, picture downloads);
//! it finds velmd through the locator that the core installs (`codebot_velm_tools::rpc::register`). Every answer is a
//! tool result, also a failure, as in TypeScript (`handleVelmTool` turns a failed call into a failure).

use super::{BoxFuture, NetCtx, NetHandler};
use crate::tools::{HandlerResult, tool_failure};
use serde_json::{Value, json};
use std::sync::Arc;

/// The texts of the TypeScript (`VELM_REFUSALS` in `src/backend/agent/velm-tool-guard.ts`; a vitest compares).
pub const FROM_REMOTE_MEMBER: &str =
    "A team member's message cannot use Velm boards. Ask the member to open the board in Velm.";
pub const VISIBLE_TO_MEMBERS: &str = "Team members can see this agent, so it cannot read or change Velm boards. Ask an owner or admin to set this agent to No access for Everyone and for each role, in the server's Roles settings.";
pub const EXTERNAL_OR_CHANNEL: &str =
    "Velm boards do not work in an external chat or a channel. Use them in your own CodeBot chat.";

/// What the Velm tools need from the app: the checks of `velmToolRefusal`, asked in this order.
pub trait VelmGuard: Send + Sync {
    /// `#fromRemoteMember(senderAgentId, turnId)`.
    fn turn_from_remote_member(&self, agent_id: &str, turn_id: &str) -> bool;
    /// `#crmAgentVisibleToMembers(agentId)`.
    fn visible_to_members(&self, agent_id: &str) -> bool;
    /// `messaging.store.linkForThread(t) || channels.store.channelForThread(t)`, with `t` the public id of the calling
    /// thread (`conversation.publicThreadId(agentId, threadId)`).
    fn external_or_channel(&self, agent_id: &str, thread_id: &str) -> bool;
}

/// Runs one tool to its answer (blocking): [`codebot_velm_tools::run`].
pub type VelmRun = Arc<dyn Fn(&str, &Value) -> Value + Send + Sync>;

pub struct VelmTools {
    guard: Arc<dyn VelmGuard>,
    on: bool,
    run: VelmRun,
}

impl VelmTools {
    /// The tools as the process's switch says, run by the crate.
    pub fn new(guard: Arc<dyn VelmGuard>) -> Self {
        Self::with_runner(
            guard,
            codebot_velm_tools::enabled(),
            Arc::new(codebot_velm_tools::run),
        )
    }

    /// A fixed switch and runner (tests).
    pub fn with_runner(guard: Arc<dyn VelmGuard>, on: bool, run: VelmRun) -> Self {
        Self { guard, on, run }
    }
}

impl NetHandler for VelmTools {
    fn tools(&self) -> Vec<&'static str> {
        if self.on {
            codebot_velm_tools::TOOL_NAMES.to_vec()
        } else {
            Vec::new()
        }
    }

    fn handle<'a>(&'a self, ctx: NetCtx<'a>) -> BoxFuture<'a, HandlerResult> {
        Box::pin(async move {
            let (call, agent) = (ctx.call, ctx.sender());
            if self.guard.turn_from_remote_member(agent, &call.turn_id) {
                return Ok(Some(tool_failure(FROM_REMOTE_MEMBER)));
            }
            if self.guard.visible_to_members(agent) {
                return Ok(Some(tool_failure(VISIBLE_TO_MEMBERS)));
            }
            if self.guard.external_or_channel(agent, &call.thread_id) {
                return Ok(Some(tool_failure(EXTERNAL_OR_CHANNEL)));
            }
            let tool = call.tool.clone();
            // `port.call(tool, args ?? {})`.
            let args = match &call.arguments {
                None | Some(Value::Null) => json!({}),
                Some(args) => args.clone(),
            };
            let run = Arc::clone(&self.run);
            match tokio::task::spawn_blocking(move || run(&tool, &args)).await {
                Ok(answer) => Ok(Some(answer)),
                Err(error) => Ok(Some(tool_failure(&format!(
                    "A Velm tool stopped unexpectedly ({error})."
                )))),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{NetOutcome, NetRouter, NetRouterHost};
    use super::*;
    use crate::tool_catalog::Gate;
    use crate::tools::ToolCall;
    use std::sync::Mutex;
    use tokio_util::sync::CancellationToken;

    #[derive(Default)]
    struct Fake {
        remote: bool,
        visible: bool,
        external: bool,
        asked: Mutex<Vec<String>>,
        ran: Mutex<Vec<(String, Value)>>,
        remembered: Mutex<Vec<(String, String)>>,
    }

    impl VelmGuard for Fake {
        fn turn_from_remote_member(&self, agent_id: &str, turn_id: &str) -> bool {
            self.asked
                .lock()
                .unwrap()
                .push(format!("remote {agent_id} {turn_id}"));
            self.remote
        }
        fn visible_to_members(&self, agent_id: &str) -> bool {
            self.asked
                .lock()
                .unwrap()
                .push(format!("visible {agent_id}"));
            self.visible
        }
        fn external_or_channel(&self, agent_id: &str, thread_id: &str) -> bool {
            self.asked
                .lock()
                .unwrap()
                .push(format!("external {agent_id} {thread_id}"));
            self.external
        }
    }

    impl NetRouterHost for Fake {
        fn agent_for_thread(&self, thread_id: &str) -> Option<String> {
            (thread_id != "unknown").then(|| "a1".to_string())
        }
        fn gate(&self) -> Gate {
            Gate::default()
        }
        fn redact_mcp(&self, text: &str) -> String {
            text.to_string()
        }
        fn remember_tool_failure(&self, thread_id: &str, tool: &str, _answer: &Value) {
            self.remembered
                .lock()
                .unwrap()
                .push((thread_id.to_string(), tool.to_string()));
        }
    }

    fn router(fake: &Arc<Fake>, on: bool) -> NetRouter {
        let ran = Arc::clone(fake);
        let run: VelmRun = Arc::new(move |tool: &str, args: &Value| {
            if tool == "velm_export_board" {
                panic!("the runner broke");
            }
            ran.ran
                .lock()
                .unwrap()
                .push((tool.to_string(), args.clone()));
            json!({ "success": true, "contentItems": [{ "type": "inputText", "text": format!("ran {tool}") }] })
        });
        let guard: Arc<dyn VelmGuard> = fake.clone();
        let handlers: Vec<Arc<dyn NetHandler>> =
            vec![Arc::new(VelmTools::with_runner(guard, on, run))];
        NetRouter::new(fake.clone(), handlers)
    }

    fn call(tool: &str, thread: &str, arguments: Option<Value>) -> ToolCall {
        ToolCall {
            thread_id: thread.to_string(),
            turn_id: "turn1".to_string(),
            call_id: "c1".to_string(),
            owner_agent_id: None,
            namespace: Some("codebot".to_string()),
            tool: tool.to_string(),
            arguments,
        }
    }

    /// The text of an answer; of a failure, its `error` (`codeBotToolFailure` sends `{"error": message}`).
    fn text(outcome: &NetOutcome) -> String {
        let NetOutcome::Answer(answer) = outcome else {
            panic!("not an answer: {outcome:?}")
        };
        let text = answer["contentItems"][0]["text"]
            .as_str()
            .unwrap_or_default();
        if answer["success"] == json!(true) {
            return text.to_string();
        }
        let failure: Value =
            serde_json::from_str(text).unwrap_or_else(|_| panic!("not a failure text: {text}"));
        failure["error"].as_str().unwrap_or_default().to_string()
    }

    #[tokio::test]
    async fn off_the_router_leaves_the_tools_to_the_app() {
        let fake = Arc::new(Fake::default());
        let router = router(&fake, false);
        for tool in codebot_velm_tools::TOOL_NAMES {
            assert!(!router.owns(tool), "{tool}");
        }
        let outcome = router
            .call(
                &call("velm_read_board", "th1", Some(json!({}))),
                &CancellationToken::new(),
            )
            .await;
        assert_eq!(outcome, NetOutcome::NotHandled);
        assert!(fake.ran.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn on_a_call_runs_the_tool_with_its_arguments() {
        let fake = Arc::new(Fake::default());
        let router = router(&fake, true);
        for tool in codebot_velm_tools::TOOL_NAMES {
            assert!(router.owns(tool), "{tool}");
        }
        assert!(!router.owns("crm_find"));
        let args = json!({ "board": "b1", "items": [{ "type": "sticky", "text": "Hi" }] });
        let outcome = router
            .call(
                &call("velm_add_items", "th1", Some(args.clone())),
                &CancellationToken::new(),
            )
            .await;
        assert_eq!(text(&outcome), "ran velm_add_items");
        // A missing or null argument object is `{}`, as `args ?? {}` gives.
        router
            .call(
                &call("velm_list_boards", "th1", None),
                &CancellationToken::new(),
            )
            .await;
        router
            .call(
                &call("velm_list_boards", "th1", Some(Value::Null)),
                &CancellationToken::new(),
            )
            .await;
        assert_eq!(
            *fake.ran.lock().unwrap(),
            vec![
                ("velm_add_items".to_string(), args),
                ("velm_list_boards".to_string(), json!({})),
                ("velm_list_boards".to_string(), json!({})),
            ]
        );
        assert_eq!(
            fake.asked.lock().unwrap()[..3],
            [
                "remote a1 turn1".to_string(),
                "visible a1".to_string(),
                "external a1 th1".to_string()
            ]
        );
        assert!(
            fake.remembered.lock().unwrap().is_empty(),
            "successes are not remembered"
        );
    }

    #[tokio::test]
    async fn the_crm_refusals_come_first_in_order() {
        for (fake, want, asked) in [
            (
                Fake {
                    remote: true,
                    visible: true,
                    external: true,
                    ..Fake::default()
                },
                FROM_REMOTE_MEMBER,
                1,
            ),
            (
                Fake {
                    visible: true,
                    external: true,
                    ..Fake::default()
                },
                VISIBLE_TO_MEMBERS,
                2,
            ),
            (
                Fake {
                    external: true,
                    ..Fake::default()
                },
                EXTERNAL_OR_CHANNEL,
                3,
            ),
        ] {
            let fake = Arc::new(fake);
            let router = router(&fake, true);
            let outcome = router
                .call(
                    &call("velm_delete_items", "th1", Some(json!({}))),
                    &CancellationToken::new(),
                )
                .await;
            let NetOutcome::Answer(answer) = &outcome else {
                panic!("{outcome:?}")
            };
            assert_eq!(answer["success"], json!(false));
            assert_eq!(text(&outcome), want);
            assert_eq!(
                fake.asked.lock().unwrap().len(),
                asked,
                "each check only after the ones before passed"
            );
            assert!(
                fake.ran.lock().unwrap().is_empty(),
                "a refused call runs nothing"
            );
            assert_eq!(
                *fake.remembered.lock().unwrap(),
                vec![("th1".to_string(), "velm_delete_items".to_string())]
            );
        }
    }

    #[tokio::test]
    async fn a_broken_run_is_a_failure_answer_and_an_unknown_sender_is_refused() {
        let fake = Arc::new(Fake::default());
        let router = router(&fake, true);
        let outcome = router
            .call(
                &call("velm_export_board", "th1", Some(json!({}))),
                &CancellationToken::new(),
            )
            .await;
        assert!(
            text(&outcome).starts_with("A Velm tool stopped unexpectedly ("),
            "{outcome:?}"
        );
        assert_eq!(
            *fake.remembered.lock().unwrap(),
            vec![("th1".to_string(), "velm_export_board".to_string())]
        );
        let asked = fake.asked.lock().unwrap().len();
        let outcome = router
            .call(
                &call("velm_read_board", "unknown", Some(json!({}))),
                &CancellationToken::new(),
            )
            .await;
        // As `#handleCodeBotTool` throws for a tool that is not correctable.
        let unknown = crate::tools::ToolError::failed(super::super::SENDER_UNKNOWN).display_text();
        assert_eq!(outcome, NetOutcome::Error(unknown));
        assert_eq!(
            fake.asked.lock().unwrap().len(),
            asked,
            "no check for an unknown sender"
        );
        assert_eq!(fake.ran.lock().unwrap().len(), 0, "nothing ran");
    }

    #[test]
    fn new_follows_the_switch_of_the_process() {
        let tools = VelmTools::new(Arc::new(Fake::default())).tools();
        assert_eq!(!tools.is_empty(), codebot_velm_tools::enabled());
    }
}
