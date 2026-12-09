//! Replays `tests/fixtures/*.json` (recorded from the TypeScript code by `tests/ts/record-workflows.ts`) through
//! `codebot_workflows::dispatch::call`. Results compare as JSON values; errors compare by message.
use codebot_workflows::dispatch;
use serde_json::Value;
use std::path::PathBuf;

fn replay(file: &str, min: usize) -> Vec<String> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(file);
    let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("json");
    assert!(cases.len() >= min, "{file}: expected at least {min} cases, found {}", cases.len());
    let mut problems = Vec::new();
    for case in &cases {
        let name = case["name"].as_str().unwrap_or("?");
        let got = dispatch::call(case["method"].as_str().expect("method"), &case["params"]);
        match (&case["outcome"], got) {
            (outcome, Ok(value)) if outcome.get("result").is_some() => {
                if outcome["result"] != value {
                    problems.push(format!("{name}: expected {} got {value}", outcome["result"]));
                }
            }
            (outcome, Err(error)) if outcome.get("error").is_some() => {
                if outcome["error"]["message"].as_str() != Some(error.message.as_str()) {
                    problems.push(format!("{name}: expected error {} got {:?}", outcome["error"]["message"], error.message));
                }
            }
            (outcome, got) => problems.push(format!("{name}: expected {outcome}, got {got:?}")),
        }
    }
    problems
}

fn check(file: &str, min: usize) {
    let problems = replay(file, min);
    assert!(problems.is_empty(), "{} mismatches in {file}:\n{}", problems.len(), problems.iter().take(40).cloned().collect::<Vec<_>>().join("\n"));
}

#[test]
fn schedule_fixtures() {
    check("schedule.json", 1500);
}
#[test]
fn node_fixtures() {
    check("nodes.json", 600);
}
#[test]
fn webhook_fixtures() {
    check("webhook.json", 400);
}
#[test]
fn routine_fixtures() {
    check("routines.json", 700);
}
#[test]
fn walk_fixtures() {
    check("walk.json", 5000);
}
#[test]
fn runstore_fixtures() {
    check("runstore.json", 40);
}
#[test]
fn routes_fixtures() {
    check("routes.json", 40);
}
#[test]
fn events_fixtures() {
    check("events.json", 500);
}
#[test]
fn github_fixtures() {
    check("github.json", 700);
}
#[test]
fn projects_store_fixtures() {
    check("projects.json", 40);
}
#[test]
fn routines_db_fixtures() {
    check("routines-db.json", 700);
}
#[test]
fn answers_fixtures() {
    check("answers.json", 5000);
}
#[test]
fn project_fixtures() {
    check("project.json", 20);
}

#[test]
fn every_method_has_a_fixture() {
    let mut seen = std::collections::BTreeSet::new();
    for file in ["schedule.json", "nodes.json", "webhook.json", "project.json", "routines.json", "walk.json", "runstore.json", "routes.json", "events.json", "github.json", "projects.json", "routines-db.json", "answers.json"] {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(file);
        let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).expect("read")).expect("json");
        seen.extend(cases.iter().filter_map(|c| c["method"].as_str().map(str::to_owned)));
    }
    // planCopy, name and engine.plan have no TS counterpart (new logic / inline TS check): covered by unit tests
    // (tests/plan.rs replays the plan on an in-memory run store).
    let missing: Vec<_> = dispatch::METHODS
        .iter()
        .filter(|m| !seen.contains(**m) && !matches!(**m, "workflows:project.planCopy" | "workflows:project.name" | "workflows:engine.plan"
                    | "workflows:projectService.checkFolder"
                    | "workflows:projectService.planCreate"
                    | "workflows:projectService.planCreateAgent"
                    | "workflows:projectService.planUpdate"
                    | "workflows:projectService.planArchive"
                    | "workflows:projectService.planDelete"
                    | "workflows:projectService.planFolder"
                    | "workflows:projectService.planWorkspace"
                    | "workflows:projectService.planRemoveAgent"
                    | "workflows:projectService.planAddAgent"))
        .collect();
    assert!(missing.is_empty(), "no fixture for {missing:?}");
}
