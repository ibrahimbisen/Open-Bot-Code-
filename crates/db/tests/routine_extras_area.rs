//! `db:routineextras.*` (routine flow store, routine result store): catalogue statements, the compare-and-swap link
//! writes and the destination clear.

use codebot_db::endpoints::{Areas, MainDb};
use serde_json::{Value, json};

fn open() -> (tempfile::TempDir, MainDb) {
    let dir = tempfile::tempdir().unwrap();
    let main = MainDb::new(Some(dir.path().to_path_buf()));
    main.call("db:init", &json!({})).unwrap();
    (dir, main)
}

fn call(main: &MainDb, op: &str, input: Value) -> Value {
    main.call(&format!("db:routineextras.{op}"), &input)
        .unwrap_or_else(|e| panic!("{op} failed: {}", e.message))
}

fn q(main: &MainDb, op: &str, args: Value) -> Value {
    call(main, "q", json!({ "op": op, "args": args }))
}

const T0: &str = "2026-10-01T08:00:00.000Z";

fn exec(main: &MainDb, sql: &str) {
    main.with_db(|db| db.connection().execute_batch(sql).unwrap())
        .unwrap();
}

/// A routine `r1`, its runs and a messaging connection `c1` (foreign keys of the flow and result tables).
fn seed(main: &MainDb, runs: &[&str]) {
    exec(main, &format!("INSERT INTO projection_agent_routines (routine_id, agent_id, name, instruction, active, timezone, created_at, updated_at, last_event_sequence)
         VALUES ('r1', 'agent-1', 'Nightly', 'Do it', 1, 'UTC', '{T0}', '{T0}', 1);"));
    exec(main, &format!("INSERT INTO projection_messaging_connections (connection_id, platform, workspace_id, workspace_name, enabled, created_at, updated_at)
         VALUES ('c1', 'slack', 'ws', 'Work', 1, '{T0}', '{T0}');"));
    for run in runs {
        exec(main, &format!(
            "INSERT INTO projection_routine_runs (run_id, routine_id, agent_id, trigger_id, run_kind, scheduled_for, routine_name, instruction, delivery_id, status, error, created_at, updated_at, last_event_sequence)
             VALUES ('{run}', 'r1', 'agent-1', NULL, 'manual', '{T0}', 'Nightly', 'Do it', NULL, 'succeeded', NULL, '{T0}', '{T0}', 1);"
        ));
    }
}

fn link(id: &str, from: &str, to: &str) -> Value {
    json!({ "id": id, "routineId": "r1", "fromAgentId": from, "toAgentId": to, "instruction": "go", "createdAt": T0 })
}

#[test]
fn flow_links_use_expected_ids_as_a_guard() {
    let (_dir, main) = open();
    seed(&main, &[]);
    let ok = call(
        &main,
        "createLink",
        json!({ "routineId": "r1", "expectedLinkIds": [], "link": link("l1", "a", "b") }),
    );
    assert_eq!(ok, json!({ "conflict": false }));
    // A stale view: the caller still thinks there are no links.
    let stale = call(
        &main,
        "createLink",
        json!({ "routineId": "r1", "expectedLinkIds": [], "link": link("l2", "b", "c") }),
    );
    assert_eq!(stale, json!({ "conflict": true }));
    assert_eq!(
        call(
            &main,
            "createLink",
            json!({ "routineId": "r1", "expectedLinkIds": ["l1"], "link": link("l2", "b", "c") })
        ),
        json!({ "conflict": false })
    );
    let all = q(
        &main,
        "fLinksForRoutines",
        json!([json!(["r1", "r2"]).to_string()]),
    );
    assert_eq!(
        all.as_array()
            .unwrap()
            .iter()
            .map(|r| r["link_id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["l1", "l2"]
    );
    assert_eq!(q(&main, "fLinksForRoutines", json!(["[]"])), json!([]));
    assert_eq!(
        q(&main, "fRoutineIdsTouching", json!(["b", "b"])),
        json!([{ "routine_id": "r1" }])
    );
    assert_eq!(q(&main, "fUpdateLinkInstruction", json!(["new", "l1"])), 1);
    assert_eq!(q(&main, "fLink", json!(["l1"]))["instruction"], "new");

    // A duplicate id is a table error and leaves the links as they were.
    assert!(main.call("db:routineextras.createLink", &json!({ "routineId": "r1", "expectedLinkIds": ["l1", "l2"], "link": link("l1", "c", "d") })).is_err());
    assert_eq!(
        call(
            &main,
            "deleteLinks",
            json!({ "routineId": "r1", "expectedLinkIds": ["l1"], "removeIds": ["l1"] })
        ),
        json!({ "conflict": true })
    );
    assert_eq!(
        call(
            &main,
            "deleteLinks",
            json!({ "routineId": "r1", "expectedLinkIds": ["l1", "l2"], "removeIds": ["l1", "l2"] })
        ),
        json!({ "conflict": false })
    );
    assert_eq!(
        q(
            &main,
            "fLinksForRoutines",
            json!([json!(["r1"]).to_string()])
        ),
        json!([])
    );
}

#[test]
fn flow_positions_and_steps() {
    let (_dir, main) = open();
    seed(&main, &["run1"]);
    q(&main, "fSavePosition", json!(["canvas", "n2", 1.5, 2, T0]));
    q(&main, "fSavePosition", json!(["canvas", "n1", 3, 4, T0]));
    q(
        &main,
        "fSavePosition",
        json!(["canvas", "n2", 10, 20, "2026-10-02T00:00:00.000Z"]),
    );
    let positions = q(&main, "fPositions", json!(["canvas"]));
    assert_eq!(
        positions,
        json!([{ "node_key": "n1", "x": 3.0, "y": 4.0 }, { "node_key": "n2", "x": 10.0, "y": 20.0 }])
    );
    assert_eq!(q(&main, "fRemovePosition", json!(["canvas", "n1"])), 1);

    assert_eq!(
        q(
            &main,
            "fAddStep",
            json!([
                "s1", "run1", "agent-1", "do it", null, "running", null, T0, T0
            ])
        ),
        1
    );
    // Same step id: ignored.
    assert_eq!(
        q(
            &main,
            "fAddStep",
            json!([
                "s1", "run1", "agent-1", "again", null, "running", null, T0, T0
            ])
        ),
        0
    );
    assert_eq!(
        q(&main, "fRunningSteps", json!([]))
            .as_array()
            .unwrap()
            .len(),
        1
    );
    q(&main, "fAttachDelivery", json!(["delivery-1", T0, "s1"]));
    assert_eq!(
        q(&main, "fStepForDelivery", json!(["delivery-1"]))["step_id"],
        "s1"
    );
    assert_eq!(
        q(
            &main,
            "fSettleStep",
            json!(["succeeded", "answer", null, T0, "s1"])
        ),
        1
    );
    assert_eq!(
        q(
            &main,
            "fSettleStep",
            json!(["failed", null, "late", T0, "s1"])
        ),
        0
    );
    assert_eq!(
        q(&main, "fSteps", json!(["run1"]))[0]["status"],
        "succeeded"
    );
    assert_eq!(q(&main, "fRun", json!(["missing"])), Value::Null);
    assert_eq!(q(&main, "fEndedRuns", json!([T0])), json!([]));
    assert_eq!(q(&main, "fPendingHandoff", json!([T0])), json!([]));
    assert_eq!(
        q(&main, "routineOwner", json!(["r1"])),
        json!({ "agent_id": "agent-1" })
    );
    assert_eq!(q(&main, "routineOwner", json!(["none"])), Value::Null);
}

#[test]
fn result_destinations_and_deliveries() {
    let (_dir, main) = open();
    seed(&main, &["run1", "run2", "run3", "run4"]);
    let upsert = |connection: &str, place: &str, name: &str, now: &str| {
        q(
            &main,
            "rUpsertDestination",
            json!(["r1", connection, "slack", "Work", place, name, now]),
        );
    };
    upsert("c1", "p1", "General", T0);
    // Same place: only the names change and the time stays.
    upsert("c1", "p1", "General 2", "2026-10-02T00:00:00.000Z");
    let destination = q(&main, "rDestination", json!(["r1"]));
    assert_eq!(
        (
            destination["place_name"].clone(),
            destination["updated_at"].clone()
        ),
        (json!("General 2"), json!(T0))
    );
    upsert("c1", "p2", "Random", "2026-10-03T00:00:00.000Z");
    assert_eq!(
        q(&main, "rDestination", json!(["r1"]))["updated_at"],
        "2026-10-03T00:00:00.000Z"
    );

    let deliver = |run: &str, text: Value, status: &str, next: Value| {
        q(
            &main,
            "rCreateDelivery",
            json!([
                run,
                "r1",
                "agent-1",
                "c1",
                "slack",
                "Work",
                "p2",
                "Random",
                text,
                status,
                next,
                "2026-10-04T00:00:00.000Z",
                T0,
                T0
            ]),
        );
    };
    deliver("run1", json!("hello"), "pending", json!(T0));
    deliver("run1", json!("duplicate"), "pending", json!(T0));
    deliver(
        "run2",
        json!("second"),
        "pending",
        json!("2026-10-05T00:00:00.000Z"),
    );
    deliver("run3", Value::Null, "quiet", Value::Null);
    // `run3` is the quiet one: no text, never due, not listed.
    let due = q(&main, "rDue", json!(["2026-10-01T12:00:00.000Z"]));
    assert_eq!(due.as_array().unwrap().len(), 1);
    assert_eq!(due[0]["text"], "hello");
    assert_eq!(q(&main, "rNextAttemptAt", json!([])), json!({ "next": T0 }));
    assert_eq!(q(&main, "rClaim", json!([T0, "run1"])), 1);
    assert_eq!(q(&main, "rClaim", json!([T0, "run1"])), 0);
    assert_eq!(
        q(&main, "rSendingAgents", json!([])),
        json!([{ "agent_id": "agent-1" }])
    );
    assert_eq!(
        q(
            &main,
            "rRetryAt",
            json!(["2026-10-01T09:00:00.000Z", T0, "run1"])
        ),
        1
    );
    assert_eq!(q(&main, "rClaim", json!([T0, "run1"])), 1);
    assert_eq!(q(&main, "rMarkSent", json!([T0, T0, "run1"])), 1);
    assert_eq!(
        q(
            &main,
            "rResend",
            json!([T0, "2026-10-09T00:00:00.000Z", T0, "run1"])
        ),
        1
    );
    assert_eq!(q(&main, "rClaim", json!([T0, "run1"])), 1);
    assert_eq!(q(&main, "rInterruptSending", json!([T0])), 1);
    assert_eq!(
        q(&main, "rDeliveryOwner", json!(["run1"])),
        json!({ "agent_id": "agent-1" })
    );
    let shown = q(&main, "rDeliveries", json!(["r1", 50]));
    // The quiet row is not listed.
    assert_eq!(shown.as_array().unwrap().len(), 2);
    assert_eq!(
        q(
            &main,
            "rEnd",
            json!(["failed", "connection-gone", T0, "run2"])
        ),
        1
    );
    assert_eq!(
        q(
            &main,
            "rEnd",
            json!(["failed", "connection-gone", T0, "run1"])
        ),
        0
    );

    deliver(
        "run4",
        json!("pending one"),
        "pending",
        json!("2026-10-06T00:00:00.000Z"),
    );
    call(
        &main,
        "clearDestination",
        json!({ "routineId": "r1", "now": "2026-10-07T00:00:00.000Z" }),
    );
    assert_eq!(q(&main, "rDestination", json!(["r1"])), Value::Null);
    let rows = q(&main, "rDeliveries", json!(["r1", 50]));
    let stopped: Vec<&Value> = rows
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["reason"] == "stopped")
        .collect();
    assert_eq!(stopped.len(), 1);
    assert_eq!(stopped[0]["run_id"], "run4");
    assert_eq!(q(&main, "rRunsWithoutDelivery", json!([T0])), json!([]));
}

#[test]
fn the_area_is_off_without_its_switch() {
    let dir = tempfile::tempdir().unwrap();
    let main = MainDb::with_areas(
        Some(dir.path().to_path_buf()),
        Areas {
            memory: true,
            ..Areas::default()
        },
    );
    main.call("db:init", &json!({})).unwrap();
    assert!(
        main.call(
            "db:routineextras.q",
            &json!({ "op": "fRun", "args": ["x"] })
        )
        .unwrap_err()
        .message
        .contains("switch is not set")
    );
    assert!(
        Areas {
            routineextras: true,
            ..Areas::default()
        }
        .methods()
        .contains(&"db:routineextras.createLink")
    );
}
