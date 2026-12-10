use super::*;
use crate::acp_config::current_model_from_session_setup;
use crate::acp_flavor::stale_session;

pub(super) struct Resend {
    pub(super) prompt: Value,
    pub(super) params: TurnParams,
}

impl AcpFacade {
    fn stale_prompt(&self, result: &Result<Value, ClientError>) -> bool {
        let Err(error) = result else { return false };
        request_error(error).is_some_and(|request| stale_session(self.inner.flavor, &FlavorError::Request(&request)))
    }

    pub(super) fn reopens_stale_session(&self, result: &Result<Value, ClientError>, session: &str, turn: &str) -> bool {
        self.stale_prompt(result) && self.closes_sessions() && self.supports_session_resume() && self.turn_runs(session, turn)
    }

    fn turn_runs(&self, session: &str, turn: &str) -> bool {
        self.thread(session)
            .is_some_and(|thread| thread.lock().unwrap().mapper.as_ref().is_some_and(|mapper| mapper.turn_id() == turn && !mapper.is_stopped()))
    }

    pub(super) async fn send_after_stale_session(&self, session: &str, turn: &str, resend: &Resend) -> Result<Value, ClientError> {
        let timeout = self.inner.options.request_timeout;
        let _ = self.inner.client.request_with_timeout("session/close", json!({"sessionId": session}), timeout).await;
        let reopened = tokio::time::timeout(timeout, self.resume_with_turn_settings(session, &resend.params)).await;
        if !self.turn_runs(session, turn) {
            return Ok(json!({"stopReason": "cancelled"}));
        }
        if matches!(reopened, Ok(Ok(()))) {
            let label = self.inner.label.clone();
            let sent = match self.inner.client.send_request("session/prompt", resend.prompt.clone()) {
                Ok(reply) => await_reply(reply, &label, "session/prompt", self.inner.prompt_timeout).await,
                Err(error) => Err(error),
            };
            if !self.stale_prompt(&sent) {
                return sent;
            }
        }
        Err(message_error(text::with_provider(text::ACP_SESSION_STALE, &self.inner.label)))
    }

    async fn resume_with_turn_settings(&self, session: &str, params: &TurnParams) -> Result<(), ClientError> {
        let thread = self.thread(session).ok_or_else(|| message_error(format!("Unknown ACP session: {session}")))?;
        let (open, model) = {
            let guard = thread.lock().unwrap();
            (guard.open.clone(), guard.current_model.clone())
        };
        let restored = self.restore(session, &open).await?;
        {
            let mut guard = thread.lock().unwrap();
            if let Some(options) = restored.get("configOptions").and_then(Value::as_array) {
                guard.config_options = options.clone();
            }
            if let Some(current) = current_model_from_session_setup(&restored) {
                guard.current_model = Some(current);
            }
        }
        self.apply_config(&thread, session, model.as_deref(), None, false).await?;
        self.apply_turn_settings(&thread, session, params, false).await?;
        let mut settings = self.settings_snapshot(&thread);
        settings["threadId"] = json!(session);
        self.emit(FacadeEvent::Notification(Notification { method: "codebot/sessionSettings/updated".into(), params: settings }));
        Ok(())
    }
}
