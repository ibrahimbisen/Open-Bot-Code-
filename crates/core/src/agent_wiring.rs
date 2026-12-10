//! The app's values behind the agent host's thread options (`codebot_agent_host::engine_routes::thread_ports`,
//! AGENT-ENGINES), owner CORE3. Electron passes them to the agent service in `src/main/application-services.ts`:
//! `replyRule: () => replyRule.rule()`, `workingStyle: () => workingStyle.get().style` (PREFS's stores, `crate::prefs`).
//! RT-WIRE3's `channels::agent::host` calls [`connect`] once the host is made.
//!
//! Not set here yet (the host answers as an app without a value): `responseStyle` (the server personality store),
//! `skillLearning` (the skill learning store) and `computerUseInputRefused` (the Wayland computer-use driver) have no
//! Rust store; the other names of `OPTION_SOURCES` belong to other streams (AGENT-ATTN, CONN, AGENT-PROV, RT-WIRE3).
use std::sync::Arc;

use codebot_agent_host::AgentHost;
use codebot_agent_host::engine_routes::thread_ports::set_option_source;
use serde_json::Value;

use crate::channels::Context;
use crate::prefs::Prefs;
use crate::prefs::fail::Outcome;

/// Sets the option sources that come from the app's preference stores.
pub fn connect(host: &AgentHost, context: &Context) {
    let prefs = Prefs::shared(context);
    let reply = Arc::clone(&prefs);
    set_option_source(host, "replyRule", Arc::new(move |_| value(reply.reply_rule(), "replyRule")));
    set_option_source(host, "workingStyle", Arc::new(move |_| value(prefs.working_style(), "workingStyle")));
}

/// Electron's stores keep the loaded value in memory and never fail here; a store that cannot be read counts as no
/// value (the host's default), with a log line.
fn value(read: Outcome<Value>, name: &str) -> Value {
    read.unwrap_or_else(|failure| {
        tracing::warn!(name, error = %failure.message, "An agent option could not be read.");
        Value::Null
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channels::{App, Renderer};
    use crate::{Services, ServicesConfig};
    use codebot_agent_host::engine_routes::thread_ports::{DEFAULT_WORKING_STYLE, reply_rule, working_style};
    use codebot_db::endpoints::MainDb;

    /// `options.replyRule` and `options.workingStyle` of the thread lifecycle read the app's two preference files once
    /// connected, as Electron's `replyRule.rule()` and `workingStyle.get().style`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_host_reads_the_reply_rule_and_the_working_style_of_the_app() {
        let folder = tempfile::tempdir().unwrap();
        let data = folder.path().to_path_buf();
        std::fs::write(data.join("codebot-reply-rule-v1.json"), r#"{"version":1,"rule":"Reply in French."}"#).unwrap();
        std::fs::write(data.join("codebot-working-style-v1.json"), r#"{"version":1,"style":" Be brief. "}"#).unwrap();
        let services =
            Services::register_with(ServicesConfig::with_shared_folders(Vec::new()).with_user_data(data.clone()));
        let context = Context::new(
            App { user_data: data.clone(), ..App::default() },
            Arc::new(MainDb::new(Some(data))),
            services.background.app.clone().expect("the app's preference files"),
            services.background.clone(),
            Renderer::default(),
        );
        let host = crate::channels::agent::host(&context);
        assert_eq!(working_style(&host), DEFAULT_WORKING_STYLE, "no source: the default");

        connect(&host, &context);
        assert_eq!(working_style(&host), "Be brief.");
        assert_eq!(reply_rule(&host, "agent-1"), "Reply in French.");
        tokio::time::timeout(std::time::Duration::from_secs(10), services.background.shutdown()).await.unwrap();
    }
}
