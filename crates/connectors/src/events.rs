use codebot_bridge::server::{Call, EventSink};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::{mpsc, oneshot};

enum Item {
    Event(String, Value),
    Flush(oneshot::Sender<()>),
}

pub type Emitter = Arc<dyn Fn(&str, Value) + Send + Sync>;

pub struct Events {
    emitter: Mutex<Option<Emitter>>,
    sink: Arc<Mutex<Option<EventSink>>>,
    queue: mpsc::UnboundedSender<Item>,
    receiver: Mutex<Option<mpsc::UnboundedReceiver<Item>>>,
    started: AtomicBool,
    sent: Mutex<Vec<(String, Value)>>,
    record: bool,
}

impl Default for Events {
    fn default() -> Self {
        let (queue, receiver) = mpsc::unbounded_channel();
        Self {
            emitter: Mutex::new(None),
            sink: Arc::default(),
            queue,
            receiver: Mutex::new(Some(receiver)),
            started: AtomicBool::new(false),
            sent: Mutex::default(),
            record: false,
        }
    }
}

impl Events {
    pub fn recording() -> Self {
        Self { record: true, ..Self::default() }
    }

    pub fn start(&self) {
        let Some(mut items) = self.receiver.lock().unwrap_or_else(PoisonError::into_inner).take() else {
            return;
        };
        let sink = Arc::clone(&self.sink);
        self.started.store(true, Ordering::SeqCst);
        tokio::spawn(async move {
            while let Some(item) = items.recv().await {
                match item {
                    Item::Event(name, payload) => {
                        let target = sink.lock().unwrap_or_else(PoisonError::into_inner).clone();
                        if let Some(target) = target {
                            target.emit(name, payload).await;
                        }
                    }
                    Item::Flush(done) => {
                        let _ = done.send(());
                    }
                }
            }
        });
    }

    pub fn remember(&self, call: &Call) {
        *self.sink.lock().unwrap_or_else(PoisonError::into_inner) = Some(call.events.clone());
    }

    pub fn set_emitter(&self, emitter: Emitter) {
        *self.emitter.lock().unwrap_or_else(PoisonError::into_inner) = Some(emitter);
    }

    pub fn send(&self, name: &str, payload: Value) {
        if self.record {
            self.sent.lock().unwrap_or_else(PoisonError::into_inner).push((name.to_owned(), payload.clone()));
        }
        let emitter = self.emitter.lock().unwrap_or_else(PoisonError::into_inner).clone();
        match emitter {
            Some(emit) => emit(name, payload),
            None => {
                let _ = self.queue.send(Item::Event(name.to_owned(), payload));
            }
        }
    }

    pub async fn flush(&self) {
        if !self.started.load(Ordering::SeqCst) {
            return;
        }
        let (done, sent) = oneshot::channel();
        if self.queue.send(Item::Flush(done)).is_ok() {
            let _ = sent.await;
        }
    }

    pub async fn emit(&self, name: &str, payload: Value) {
        self.send(name, payload);
        self.flush().await;
    }

    pub fn take_sent(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut *self.sent.lock().unwrap_or_else(PoisonError::into_inner))
    }
}
