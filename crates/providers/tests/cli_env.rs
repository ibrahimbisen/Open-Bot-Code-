//! `configuredCliPath` and the home folder readers against the TypeScript code: `tests/ts/record-cli-env.ts` recorded
//! `tests/fixtures/cli-env.cases.json` (on macOS: the home folder results use `/`). The read of the process
//! environment runs in a child copy of this test binary that gets the variable at its start.

use codebot_providers::cli_env::{
    Env, cli_path_variable, codex_home_directory, configured_cli_path, configured_cli_path_of, kimi_code_home_directory,
    kimi_home_directory,
};
use serde_json::Value;

fn cases() -> Value {
    let path = format!("{}/tests/fixtures/cli-env.cases.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn cli_paths_and_home_folders_match_ts() {
    let cases = cases();
    let paths = cases["paths"].as_array().unwrap();
    assert!(paths.len() > 40, "too few recorded paths");
    for case in paths {
        let provider = case["provider"].as_str().unwrap();
        assert_eq!(cli_path_variable(provider), case["variable"].as_str().unwrap(), "{case}");
        assert_eq!(configured_cli_path_of(case["value"].as_str()).as_deref(), case["result"].as_str(), "{case}");
    }

    let homes = cases["homes"].as_array().unwrap();
    assert!(homes.len() > 100, "too few recorded home folders");
    if cases["platform"] != "win32" && cfg!(unix) {
        for case in homes {
            let variable = match case["reader"].as_str().unwrap() {
                "codex" => "CODEX_HOME",
                "kimi" => "KIMI_SHARE_DIR",
                _ => "KIMI_CODE_HOME",
            };
            let env: Env = case["value"].as_str().map(|value| (variable.to_string(), value.to_string())).into_iter().collect();
            let home = case["home"].as_str().unwrap();
            let got = match case["reader"].as_str().unwrap() {
                "codex" => codex_home_directory(&env, home),
                "kimi" => kimi_home_directory(&env, home),
                _ => kimi_code_home_directory(&env, home),
            };
            assert_eq!(got.to_string_lossy(), case["result"].as_str().unwrap(), "{case}");
        }
    }
}

const CHECK: &str = "cli-env-check";

#[test]
fn configured_cli_path_reads_the_process_environment() {
    let variable = cli_path_variable(CHECK);
    assert_eq!(variable, "CODEBOT_CLI-ENV-CHECK_PATH");
    if let Some(want) = std::env::var_os("CLI_ENV_WANT") {
        let want = want.to_string_lossy().into_owned();
        assert_eq!(configured_cli_path(CHECK), Some(want).filter(|want| !want.is_empty()));
        return;
    }
    assert_eq!(configured_cli_path(CHECK), None);
    for (value, want) in [(" \u{a0}/opt/cli-env/check\n", "/opt/cli-env/check"), ("\u{3000}", ""), ("/opt/x y", "/opt/x y")] {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["configured_cli_path_reads_the_process_environment", "--exact", "--quiet"])
            .env(&variable, value)
            .env("CLI_ENV_WANT", want)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "the child check failed for {value:?}");
    }
}

