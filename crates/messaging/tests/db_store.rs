//! The SQL stores over a real `codebot-db` database in a temporary folder (feature `db`).
#![cfg(feature = "db")]

use codebot_db::store::CodeBotDb;
use codebot_messaging::db_store::{DbHistoryStore, DbMessagingStore, SharedDb};
use codebot_messaging::history::MessagingHistoryStore;
use codebot_messaging::store::{
    AllowedRole, ConnectionChanges, LinkInput, MessagingStore, PingInput, SenderKind,
};
use codebot_messaging::types::{ContextEntry, HistoryFilter, InboundFile, Platform};

fn stores() -> (tempfile::TempDir, DbMessagingStore, DbHistoryStore) {
    let dir = tempfile::tempdir().unwrap();
    let db = SharedDb::new(CodeBotDb::open(dir.path()).unwrap());
    (
        dir,
        DbMessagingStore::new(db.clone()),
        DbHistoryStore::new(db),
    )
}

#[test]
fn connections_roles_senders_and_pings_round_trip() {
    let (_dir, store, _) = stores();
    let connection = store
        .ensure_connection(Platform::Slack, "T1", "Acme")
        .unwrap();
    assert!(connection.connection_id.starts_with("messaging-") && !connection.enabled);
    assert_eq!(
        store
            .ensure_connection(Platform::Slack, "T1", "Other")
            .unwrap(),
        connection,
        "a second call finds the first"
    );
    assert_eq!(store.connections().len(), 1);
    let id = &connection.connection_id;

    store.update_connection(
        id,
        ConnectionChanges {
            enabled: Some(true),
            bot_user_id: Some(Some("UBOT".into())),
            orchestrator_agent_id: Some(Some("agent-1".into())),
            ..ConnectionChanges::default()
        },
    );
    let updated = store.connection(id).unwrap();
    assert!(updated.enabled);
    assert_eq!(
        (
            updated.bot_user_id.as_deref(),
            updated.orchestrator_agent_id.as_deref(),
            updated.app_id
        ),
        (Some("UBOT"), Some("agent-1"), None)
    );
    assert_eq!(
        store
            .connection_for_workspace(Platform::Slack, "T1")
            .unwrap()
            .connection_id,
        *id
    );
    assert!(
        store
            .connection_for_workspace(Platform::Discord, "T1")
            .is_none()
    );

    let role = |id: &str, name: &str| AllowedRole {
        id: id.into(),
        name: name.into(),
    };
    store.replace_allowed_roles(id, &[role("r1", "Mods"), role("r2", "Devs")]);
    store.replace_allowed_roles(id, &[role("r2", "Developers")]);
    assert_eq!(store.allowed_roles(id), vec![role("r2", "Developers")]);

    store.add_allowed_sender(id, "s1", SenderKind::Contact, "Ann");
    store.add_allowed_sender(id, "s2", SenderKind::Group, "Team");
    assert!(store.set_allowed_sender_read_only(id, "s1", true));
    assert!(!store.set_allowed_sender_read_only(id, "nobody", true));
    let senders = store.allowed_senders(id);
    assert_eq!(senders.len(), 2);
    assert!(senders.iter().find(|s| s.id == "s1").unwrap().read_only);
    store.remove_allowed_sender(id, "s2");
    assert_eq!(store.allowed_senders(id).len(), 1);

    store.save_pings(&PingInput {
        connection_id: id.clone(),
        platform_channel_id: "C1".into(),
        thread_key: "t1".into(),
        user_ids: vec!["U1".into(), "U2".into()],
        agent_id: "agent-1".into(),
        text: "hello".into(),
    });
    assert_eq!(store.pings(id, "C1", "t1").len(), 2);
    assert!(store.pings(id, "C1", "other").is_empty());
}

#[test]
fn links_are_created_once_touched_and_deleted_with_their_agent() {
    let (_dir, store, _) = stores();
    let connection = store
        .ensure_connection(Platform::Telegram, "-100", "Team")
        .unwrap();
    store.update_connection(
        &connection.connection_id,
        ConnectionChanges {
            orchestrator_agent_id: Some(Some("agent-1".into())),
            ..ConnectionChanges::default()
        },
    );
    let input = LinkInput {
        connection_id: connection.connection_id.clone(),
        agent_id: "agent-1".into(),
        platform_channel_id: "-100".into(),
        thread_key: "7".into(),
        is_direct: false,
        title: "Topic".into(),
    };
    let link = store.ensure_link(&input).unwrap();
    assert!(
        link.link_id.starts_with("messaging-link-")
            && link.thread_id.starts_with("codebot-thread-")
    );
    assert_eq!(
        store.ensure_link(&input).unwrap(),
        link,
        "the same key gives the same link"
    );
    assert_eq!(store.link(&link.link_id).unwrap().title, "Topic");
    assert_eq!(
        store.link_for_thread(&link.thread_id).unwrap().link_id,
        link.link_id
    );
    assert_eq!(store.links("agent-1").len(), 1);
    assert_eq!(
        store.execution_threads(),
        vec![("agent-1".to_string(), link.thread_id.clone())]
    );
    assert_eq!(
        store.thread_ids_for_agent("agent-1"),
        vec![link.thread_id.clone()]
    );

    store.touch(&link.link_id, Some("cursor-9"));
    assert_eq!(
        store.link(&link.link_id).unwrap().history_cursor.as_deref(),
        Some("cursor-9")
    );
    store.touch(&link.link_id, None);
    assert_eq!(
        store.link(&link.link_id).unwrap().history_cursor.as_deref(),
        Some("cursor-9"),
        "a plain touch keeps the cursor"
    );

    let orchestrated = store.delete_for_agent("agent-1").unwrap();
    assert_eq!(orchestrated, vec![connection.connection_id.clone()]);
    assert!(store.link(&link.link_id).is_none() && store.links("agent-1").is_empty());
    assert!(
        store
            .connection(&connection.connection_id)
            .unwrap()
            .orchestrator_agent_id
            .is_none()
    );
    store.restore_orchestrator("agent-2", &orchestrated);
    assert_eq!(
        store
            .connection(&connection.connection_id)
            .unwrap()
            .orchestrator_agent_id
            .as_deref(),
        Some("agent-2")
    );
}

fn entry(id: &str, at: &str, text: &str) -> ContextEntry {
    ContextEntry {
        id: id.into(),
        author_name: "Ann".into(),
        text: text.into(),
        sent_at: at.into(),
        files: None,
    }
}

#[test]
fn history_saves_reads_and_forgets() {
    let (_dir, store, history) = stores();
    let connection = store
        .ensure_connection(Platform::Slack, "T1", "Acme")
        .unwrap()
        .connection_id;
    let (c, ch) = (connection.as_str(), "chan");
    for (i, text) in ["one", "two", "three", "four"].iter().enumerate() {
        let id = (i + 1).to_string();
        assert!(history.save(
            c,
            ch,
            "t1",
            "u1",
            &entry(&id, &format!("2026-01-01T00:00:0{}.000Z", i + 1), text),
            "2026-01-02T00:00:00.000Z"
        ));
    }
    assert!(
        !history.save(
            c,
            ch,
            "t1",
            "u1",
            &entry("1", "2026-01-01T00:00:01.000Z", "again"),
            "x"
        ),
        "a second save changes nothing"
    );
    assert!(history.save(
        c,
        ch,
        "t2",
        "u1",
        &entry("9", "2026-01-01T00:00:09.000Z", "other thread"),
        "2026-01-02T00:00:00.000Z"
    ));

    let ids = |entries: Vec<ContextEntry>| entries.into_iter().map(|e| e.id).collect::<Vec<_>>();
    assert_eq!(
        ids(history.between(c, ch, "t1", Some("1"), "4")),
        vec!["2", "3"]
    );
    assert_eq!(
        ids(history.between(c, ch, "t1", None, "unknown")),
        vec!["1", "2", "3", "4"]
    );
    let latest = history.latest(c, ch, 2);
    assert_eq!(
        latest
            .iter()
            .map(|e| (e.entry.id.as_str(), e.thread_key.as_str()))
            .collect::<Vec<_>>(),
        vec![("4", "t1"), ("9", "t2")]
    );

    assert_eq!(
        ids(history.recent(c, ch, Some("t1"), 2, &HistoryFilter::default())),
        vec!["3", "4"]
    );
    let query = HistoryFilter {
        query: Some("TWO".into()),
        before: None,
    };
    assert_eq!(ids(history.recent(c, ch, None, 10, &query)), vec!["2"]);
    let before = HistoryFilter {
        query: None,
        before: Some("2026-01-01T00:00:03.000Z".into()),
    };
    assert_eq!(
        ids(history.recent(c, ch, Some("t1"), 10, &before)),
        vec!["1", "2"]
    );

    history.edit_message(c, ch, "2", "u1", "two, edited");
    history.edit_message(c, ch, "3", "someone else", "ignored");
    let all = history.recent(c, ch, Some("t1"), 10, &HistoryFilter::default());
    assert_eq!(
        all.iter().map(|e| e.text.as_str()).collect::<Vec<_>>(),
        vec!["one", "two, edited", "three", "four"]
    );
    assert!(history.forget_message(c, ch, "1", "u1").is_empty());
    assert_eq!(
        history
            .recent(c, ch, Some("t1"), 10, &HistoryFilter::default())
            .len(),
        3
    );
}

#[test]
fn history_tracks_saved_files() {
    let (_dir, store, history) = stores();
    let connection = store
        .ensure_connection(Platform::Slack, "T1", "Acme")
        .unwrap()
        .connection_id;
    let c = connection.as_str();
    let file = InboundFile {
        id: "f1".into(),
        name: "a.txt".into(),
        mime_type: "text/plain".into(),
        size: 10,
        url: "https://x/a".into(),
        path: None,
    };
    let with_file = ContextEntry {
        files: Some(vec![file]),
        ..entry("1", "2026-01-01T00:00:01.000Z", "has file")
    };
    history.save(c, "ch", "t", "u", &with_file, "2026-01-02T00:00:00.000Z");
    history.save(
        c,
        "ch",
        "t",
        "u",
        &entry("2", "2026-01-01T00:00:02.000Z", "no file"),
        "2026-01-03T00:00:00.000Z",
    );
    assert!(
        !history.save_file_path(c, "ch", "1", "other", "/tmp/x", 5),
        "an unknown file id"
    );
    assert!(history.save_file_path(c, "ch", "1", "f1", "/tmp/a.txt", 700));
    assert_eq!(
        history.saved_file(c, "ch", "1", "f1").as_deref(),
        Some("/tmp/a.txt")
    );
    assert_eq!(history.saved_file(c, "ch", "2", "f1"), None);
    let found = history.recent(c, "ch", None, 10, &HistoryFilter::default());
    let saved = found[0].files.as_ref().unwrap()[0].clone();
    assert_eq!(
        (saved.path.as_deref(), saved.size),
        (Some("/tmp/a.txt"), 700)
    );

    assert_eq!(history.trim_files(c, 1_000), Vec::<String>::new(), "fits");
    assert_eq!(history.trim_files(c, 100), vec!["/tmp/a.txt".to_string()]);
    assert_eq!(
        history.saved_file(c, "ch", "1", "f1"),
        None,
        "the path is dropped, the message stays"
    );

    history.save_file_path(c, "ch", "1", "f1", "/tmp/b.txt", 5);
    assert_eq!(
        history.prune("2026-01-02T12:00:00.000Z"),
        vec!["/tmp/b.txt".to_string()]
    );
    assert_eq!(
        history
            .recent(c, "ch", None, 10, &HistoryFilter::default())
            .len(),
        1
    );
    assert!(history.forget(c).is_empty());
    assert!(
        history
            .recent(c, "ch", None, 10, &HistoryFilter::default())
            .is_empty()
    );
}
