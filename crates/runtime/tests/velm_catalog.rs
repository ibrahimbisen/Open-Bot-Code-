//! The agents' Velm tools in the Rust tool catalog: there exactly while `CODEBOT_VELM` is on (macOS and Windows), at the
//! place the TypeScript catalog gives them (after the CRM tools), deferred (found by `tool_search`) and described with
//! the schemas the TypeScript advertises. The catalog reads the switch once per process, so each switch position runs in
//! a child process of this test binary.
use codebot_runtime::tool_catalog::{self, Gate};
use serde_json::{Value, json};

const INNER: &str = "the_catalog_of_this_process";

#[test]
fn the_velm_tools_follow_the_switch() {
    let velm_runs_here = cfg!(any(target_os = "macos", target_os = "windows"));
    for (value, on) in [("1", velm_runs_here), ("0", false), ("", false)] {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", INNER, "--ignored", "--test-threads=1"])
            .env("CODEBOT_VELM", value)
            .env("VELM_CATALOG_EXPECT", if on { "on" } else { "off" })
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "CODEBOT_VELM={value:?}:\n{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
        assert!(stdout.contains("1 passed"), "the inner test ran: {stdout}");
    }
}

#[test]
#[ignore = "run by the_velm_tools_follow_the_switch in a child process"]
fn the_catalog_of_this_process() {
    let on = std::env::var("VELM_CATALOG_EXPECT").as_deref() == Ok("on");
    assert_eq!(codebot_velm_tools::enabled(), on);
    let catalog = |name: &str, params: Value| tool_catalog::call(name, &params).unwrap().unwrap();
    let names = tool_catalog::tool_catalog_names("codex", &Gate::default());
    for tool in codebot_velm_tools::TOOL_NAMES {
        assert_eq!(names.contains(tool), on, "{tool} in {names}");
    }
    if on {
        let list = format!("crm_propose, {}, list_mcp_servers", codebot_velm_tools::TOOL_NAMES.join(", "));
        assert!(names.contains(&list), "after the CRM tools: {names}");
    }
    // Deferred: never among the tools a provider gets directly, but named in `tool_search`'s catalog line.
    let direct = catalog("visibleDynamicTools", json!({ "provider": "claude", "gate": {} }));
    let tools: Vec<&Value> = direct.as_array().unwrap().iter().flat_map(|ns| ns["tools"].as_array().unwrap()).collect();
    assert!(tools.iter().all(|t| !t["name"].as_str().unwrap().starts_with("velm_")), "{direct}");
    let search_tool = tools.iter().find(|t| t["name"] == json!("tool_search")).unwrap();
    assert_eq!(search_tool["description"].as_str().unwrap().contains("velm_read_board"), on, "{search_tool}");
    // `tool_search` finds them; `tool_describe` gives the advertised schema.
    let search = json!({ "params": { "threadId": "t", "turnId": "t", "callId": "c", "namespace": "codebot",
        "tool": "tool_search", "arguments": { "query": "velm board" } }, "provider": "claude", "gate": {} });
    let found = catalog("discoverTools", search).to_string();
    assert_eq!(found.contains("codebot.velm_read_board"), on, "{found}");
    let describe = json!({ "params": { "threadId": "t", "turnId": "t", "callId": "c", "namespace": "codebot",
        "tool": "tool_describe", "arguments": { "name": "codebot.velm_read_board" } }, "provider": "claude", "gate": {} });
    let described = catalog("discoverTools", describe);
    if on {
        let text = described.to_string();
        assert!(text.contains("\"board\"") && !text.contains("\"minimum\""), "the advertised schema: {text}");
    } else {
        assert!(described.get("error").is_some(), "an unknown tool while off: {described}");
    }
}
