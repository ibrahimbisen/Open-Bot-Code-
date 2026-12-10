//! The WhatsApp driver with the service's `is_current` (`DriverOptions`, `isCurrent` of `MessagingDriverOptions`):
//! like `LazyWhatsAppAdapter`, the adapter opens its connection on first use only while the service still runs that
//! connection; once open, it stays usable. The messaging service's own `is_current` (true while its live entry is
//! the adapter's) is tested in crates/messaging (`tests/service_loop.rs`). The dialer goes to a closed local port: no
//! WhatsApp server is involved.
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use codebot_messaging::types::{
    AdapterError, ConnectionState, DriverOptions, MessageBody, MessageTarget, MessagingDriver,
};
use codebot_whatsapp::app::driver::WhatsAppDriver;
use codebot_whatsapp::app::runtime::{RuntimeOptions, WhatsAppRuntime};
use codebot_whatsapp::session::Timings;
use codebot_whatsapp::store::{new_store_key, system_clock};
use codebot_whatsapp::ws::WsDialer;

fn runtime(root: &Path) -> Arc<WhatsAppRuntime> {
    WhatsAppRuntime::new(RuntimeOptions {
        root: root.to_path_buf(),
        // Nothing listens there: a session that dials reaches no server.
        dialer: Arc::new(WsDialer::local("127.0.0.1:9")),
        media: Default::default(),
        timings: Timings::default(),
        cert_root: [0; 32],
        fetch_version: None,
        clock: system_clock(),
    })
}

fn credentials(store_id: &str) -> HashMap<String, String> {
    HashMap::from([
        ("storeId".to_string(), store_id.to_string()),
        ("whatsappStoreKey".to_string(), B64.encode(new_store_key())),
    ])
}

fn options(current: &Arc<AtomicBool>) -> DriverOptions {
    let current = Arc::clone(current);
    DriverOptions {
        is_current: Arc::new(move || current.load(Ordering::SeqCst)),
        ..DriverOptions::new("C1")
    }
}

fn not_connected() -> AdapterError {
    AdapterError::Other("not_connected".into())
}

#[tokio::test]
async fn the_adapter_opens_its_connection_only_while_the_service_runs_it() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = runtime(dir.path());
    let driver = WhatsAppDriver::new(Arc::clone(&runtime));
    let current = Arc::new(AtomicBool::new(false));
    let adapter = driver
        .create_adapter(&credentials("store-1"), options(&current))
        .unwrap();
    let target = MessageTarget {
        platform_channel_id: "15550001111@s.whatsapp.net".into(),
        reply_thread_id: None,
    };

    // The service no longer runs the connection: the first uses fail as `not_connected`, and nothing opens.
    assert_eq!(adapter.identify().await.unwrap_err(), not_connected());
    assert_eq!(
        adapter.post(&target, &MessageBody::text("hi")).await.unwrap_err(),
        not_connected()
    );
    assert_eq!(adapter.places().await.unwrap_err(), not_connected());
    assert!(runtime.store_ids().is_empty());
    assert!(!runtime.store_path("store-1").exists());

    // It runs it: the first use opens the store (a new one has no linked number yet).
    current.store(true, Ordering::SeqCst);
    assert_eq!(
        adapter.identify().await.unwrap_err(),
        AdapterError::Connection(ConnectionState::InvalidToken)
    );
    assert_eq!(runtime.store_ids(), vec!["store-1".to_string()]);
    assert!(runtime.store_path("store-1").exists());

    // Open once, the adapter goes on after the service let go of it (its work that started goes on).
    current.store(false, Ordering::SeqCst);
    assert_eq!(
        adapter.identify().await.unwrap_err(),
        AdapterError::Connection(ConnectionState::InvalidToken)
    );
    runtime.shutdown().await;
}

#[tokio::test]
async fn options_without_a_service_leave_the_adapter_current() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = runtime(dir.path());
    let driver = WhatsAppDriver::new(Arc::clone(&runtime));
    let adapter = driver
        .create_adapter(&credentials("store-2"), DriverOptions::new("C2"))
        .unwrap();
    assert_eq!(
        adapter.identify().await.unwrap_err(),
        AdapterError::Connection(ConnectionState::InvalidToken)
    );
    assert_eq!(runtime.store_ids(), vec!["store-2".to_string()]);
    runtime.shutdown().await;
}

#[tokio::test]
async fn a_first_use_while_current_makes_the_adapter_and_later_uses_open_without_asking_again() {
    // As `LazyWhatsAppAdapter`: `#adapter` is made by the first use while the service runs the connection, also when
    // the open then fails; later uses open again, and `isCurrent` is not asked any more.
    let dir = tempfile::tempdir().unwrap();
    let runtime = runtime(dir.path());
    let driver = WhatsAppDriver::new(Arc::clone(&runtime));
    let current = Arc::new(AtomicBool::new(true));
    let mut values = credentials("store-3");
    // A key that does not open the store: the open fails before any file is made.
    values.insert("whatsappStoreKey".to_string(), String::new());
    let adapter = driver.create_adapter(&values, options(&current)).unwrap();
    let unreadable = AdapterError::Connection(ConnectionState::InvalidToken);
    assert_eq!(adapter.identify().await.unwrap_err(), unreadable);
    current.store(false, Ordering::SeqCst);
    assert_eq!(
        adapter.identify().await.unwrap_err(),
        unreadable,
        "opened again, not `not_connected`"
    );
    assert!(runtime.store_ids().is_empty());
    assert!(!runtime.store_path("store-3").exists());
    runtime.shutdown().await;
}
