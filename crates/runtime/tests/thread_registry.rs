//! Replays `tests/fixtures/thread-registry.json`: 200 random sequences on the thread binding tables of the real
//! `ConversationRuntime`; after every step the answers of all query methods must equal the TypeScript ones.
use codebot_runtime::thread_registry::ThreadRegistry;
use serde_json::{Value, json};

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

#[test]
fn registry_matches_ts() {
    let path = format!("{}/tests/fixtures/thread-registry.json", env!("CARGO_MANIFEST_DIR"));
    let sequences: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    for (n, seq) in sequences.iter().enumerate() {
        let mut reg = ThreadRegistry::default();
        for (i, step) in seq["steps"].as_array().unwrap().iter().enumerate() {
            let (e, a, c) = (s(&step["e"]), s(&step["a"]), s(&step["c"]));
            let p = step["p"].as_str();
            match s(&step["op"]) {
                "bind" => reg.bind_thread(e, a, p),
                "unbind" => reg.unbind_thread(e),
                "load" => reg.mark_thread_loaded(e, c),
                "unload" => reg.unload_thread(e),
                "unloadClient" => reg.unload_client_threads(c),
                "unloadAgent" => reg.unload_agent_threads(a),
                "clear" => reg.clear_loaded_threads(),
                "routineRegister" => reg.register_routine_session(a, e),
                "routineForget" => reg.forget_routine_session(e),
                "forgetSessions" => reg.forget_agent_routine_sessions(a),
                _ => {}
            }
            let after = &step["after"];
            let at = format!("sequence {n} step {i} {}", step["op"]);
            assert_eq!(json!(reg.agent_for_thread(e)), after["agentFor"], "{at} agentFor");
            assert_eq!(reg.history_scope(e, c).map_or(Value::Null, |(agent, thread)| json!({ "agentId": agent, "threadId": thread })), after["history"], "{at} history");
            assert_eq!(json!(reg.loaded_client_for(e)), after["loadedFor"], "{at} loaded");
            assert_eq!(json!(reg.open_client_for(e)), after["openFor"], "{at} open");
            assert_eq!(json!(reg.client_threads(c)), after["clientThreads"], "{at} clientThreads");
            assert_eq!(json!(reg.open_agent_threads(a).iter().map(|(t, cl)| json!([t, cl])).collect::<Vec<_>>()), after["openAgent"], "{at} openAgent");
            assert_eq!(json!(reg.has_routine_session(a)), after["hasRoutine"], "{at} hasRoutine");
            assert_eq!(json!(reg.is_routine_session(e)), after["isRoutine"], "{at} isRoutine");
            assert_eq!(json!(reg.routine_session(a, s(&step["q"]))), after["routineSession"], "{at} routineSession");
        }
    }
}
