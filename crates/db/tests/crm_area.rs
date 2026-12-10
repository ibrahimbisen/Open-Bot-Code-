//! `db:crm.*` (CRM store reads, `setState`, the agent view's search): catalogue statements, names with parts, `find`,
//! and the switch. The equality with the TypeScript statements is checked by `src/main/rust-bridge/db-crm-routing.test.ts`.

use codebot_db::endpoints::{Areas, MainDb};
use serde_json::{Value, json};

const TODAY: &str = "2026-06-15";
const T0: &str = "2026-06-01T08:00:00.000Z";

fn id(n: u32) -> String {
    format!("{n:032x}")
}

fn open() -> (tempfile::TempDir, MainDb) {
    let dir = tempfile::tempdir().unwrap();
    let main = MainDb::new(Some(dir.path().to_path_buf()));
    main.call("db:init", &json!({})).unwrap();
    main.with_db(|db| {
        db.connection()
            .execute_batch(&format!(
                "INSERT INTO crm_tags VALUES ('{t}', 'VIP', '{T0}');
                 INSERT INTO crm_customers (customer_id, number, name, status_id, currency, contact_email, search_text, created_at, updated_at)
                   VALUES ('{a}', 1, 'Acme', 'lead', 'EUR', 'ada@acme.example', '{{\"name\":\"acme\",\"contactEmail\":\"ada@acme.example\"}}', '{T0}', '{T0}'),
                          ('{b}', 2, 'Beta', 'customer', 'USD', '', '{{\"name\":\"beta\"}}', '{T0}', '{T0}');
                 INSERT INTO crm_customer_tags VALUES ('{a}', '{t}');
                 INSERT INTO crm_payments (payment_id, number, customer_id, label, amount_minor, due_on, paid_at, created_at, updated_at)
                   VALUES ('{p1}', 1, '{a}', 'Late', 100, '2026-06-01', NULL, '{T0}', '{T0}'),
                          ('{p2}', 2, '{b}', 'Later', 200, '2026-07-01', NULL, '{T0}', '{T0}'),
                          ('{p3}', 3, '{b}', 'Paid', 300, '2026-05-01', '2026-05-02T00:00:00Z', '{T0}', '{T0}');
                 INSERT INTO crm_sources (source_id, kind, test_mode, key_hint, state, connected_at)
                   VALUES ('{s}', 'stripe', 1, '1234', 'syncing', '{T0}');",
                t = id(9),
                a = id(1),
                b = id(2),
                p1 = id(11),
                p2 = id(12),
                p3 = id(13),
                s = id(21),
            ))
            .unwrap();
    })
    .unwrap();
    (dir, main)
}

fn q(main: &MainDb, op: &str, args: Value) -> Value {
    main.call("db:crm.q", &json!({ "op": op, "args": args })).unwrap_or_else(|e| panic!("{op} failed: {}", e.message))
}

fn find(main: &MainDb, input: Value) -> Vec<i64> {
    let rows = main.call("db:crm.find", &input).unwrap_or_else(|e| panic!("find failed: {}", e.message));
    rows.as_array().unwrap().iter().map(|row| row["number"].as_i64().unwrap()).collect()
}

#[test]
fn the_reads_answer_like_the_typescript_statements() {
    let (_dir, main) = open();
    let acme = q(&main, "customer", json!([TODAY, id(1)]));
    assert_eq!(acme["name"], "Acme");
    assert_eq!(acme["late_minor"], 100);
    assert_eq!(acme["tag_ids"], json!(format!("[\"{}\"]", id(9))));
    assert_eq!(q(&main, "customerRecord", json!(["nobody"])), Value::Null);
    assert_eq!(q(&main, "statuses", json!([])).as_array().unwrap().len(), 3);
    assert_eq!(q(&main, "customersPage", json!([TODAY, 1, 501])).as_array().unwrap().len(), 1);
    let open = q(&main, "paymentsPage:open:-:-", json!([501]));
    assert_eq!(open.as_array().unwrap().iter().map(|p| p["number"].as_i64().unwrap()).collect::<Vec<_>>(), vec![1, 2]);
    let after = q(&main, "paymentsPage:open:c:a", json!([id(2), "2026-06-01", 1, 501]));
    assert_eq!(after.as_array().unwrap().len(), 1);
    assert_eq!(q(&main, "paymentsPage:paid:-:-", json!([501]))[0]["customer_name"], "Beta");
    assert_eq!(q(&main, "agentPayments:l:-:-:dates", json!([TODAY, 51])).as_array().unwrap().len(), 1);
    assert_eq!(q(&main, "agentPayments:-:c:n:plain", json!([id(2), 1, 51])).as_array().unwrap().len(), 1);
    assert_eq!(q(&main, "customerPayments:paid:dates", json!([id(2), 5]))[0]["label"], "Paid");
    assert_eq!(q(&main, "activityPage:-", json!([id(1), 101])), json!([]));
    assert!(main.call("db:crm.q", &json!({ "op": "paymentsPage:open", "args": [] })).is_err());
}

#[test]
fn find_filters_like_the_agent_view() {
    let (_dir, main) = open();
    let fields = json!(["name", "contactEmail"]).to_string();
    assert_eq!(find(&main, json!({ "today": TODAY, "limit": 50 })), vec![1, 2]);
    assert_eq!(find(&main, json!({ "today": TODAY, "query": true, "text": { "fields": fields, "pattern": "%acme%" }, "limit": 50 })), vec![1]);
    assert_eq!(find(&main, json!({ "today": TODAY, "query": true, "number": 2, "limit": 50 })), vec![2]);
    assert_eq!(find(&main, json!({ "today": TODAY, "query": true, "limit": 50 })), Vec::<i64>::new());
    assert_eq!(find(&main, json!({ "today": TODAY, "payment": "late", "limit": 50 })), vec![1]);
    assert_eq!(find(&main, json!({ "today": TODAY, "payment": "paid-up", "limit": 50 })), vec![2]);
    assert_eq!(find(&main, json!({ "today": TODAY, "payment": "open", "after": 1, "limit": 50 })), vec![2]);
    assert_eq!(find(&main, json!({ "today": TODAY, "tagId": id(9), "statusId": "lead", "limit": 50 })), vec![1]);
    assert_eq!(find(&main, json!({ "today": TODAY, "limit": 1 })), vec![1, 2], "one row more than the limit");
}

#[test]
fn set_state_writes_the_parts_it_gets() {
    let (_dir, main) = open();
    assert_eq!(q(&main, "sourceState:s:k", json!(["ok", null, T0, "{\"currency\":1}", id(21)])), 1);
    let source = q(&main, "source", json!([id(21)]));
    assert_eq!((source["state"].clone(), source["synced_at"].clone()), (json!("ok"), json!(T0)));
    assert_eq!(source["skipped_json"], "{\"currency\":1}");
    assert_eq!(q(&main, "sourceState:-:-", json!(["error", "network", "nobody"])), 0);
    assert_eq!(q(&main, "openRefs", json!([id(21), TODAY])), json!([]));
}

#[test]
fn the_area_is_off_without_its_switch() {
    let dir = tempfile::tempdir().unwrap();
    let main = MainDb::with_areas(Some(dir.path().to_path_buf()), Areas { memory: true, ..Areas::default() });
    main.call("db:init", &json!({})).unwrap();
    assert!(main.call("db:crm.q", &json!({ "op": "tags", "args": [] })).unwrap_err().message.contains("switch is not set"));
    assert!(Areas { crm: true, ..Areas::default() }.methods().contains(&"db:crm.find"));
}
