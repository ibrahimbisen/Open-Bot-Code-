//! The agent thread: the one thread on which the state of the agent service changes, as the JavaScript event loop of
//! the Electron main process is for `AgentService`.
//!
//! Why: the TypeScript service is single-threaded. Its state (agents, snapshots, queues, attention), its database
//! calls (better-sqlite3, synchronous) and its events change in one order, and a handler runs alone until its next
//! `await`. The results, events and stored data of the Rust host keep that order only when they change on one thread
//! too. So:
//!
//! - An app channel handler runs its work with [`AgentThread::run`]: the work is a future on the agent thread. While it
//!   waits (an `.await`), other jobs run, as other handlers do in Electron.
//! - Synchronous work from another thread (a port call of an engine, a provider event) uses
//!   [`AgentThread::run_blocking`]: it waits for the agent thread. On the agent thread itself it runs at once.
//! - Database calls and other short synchronous work run on the agent thread (as better-sqlite3 does in Electron).
//!   Long waits (a provider request, a process, a large file) go to `tokio::task::spawn_blocking` and are awaited.
//!
//! Jobs start in the order they were sent.
use crate::error::{AgentError, AgentResult};
use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;
use std::thread::ThreadId;
use tokio::sync::{mpsc, oneshot};

type Job = Box<dyn FnOnce() -> Pin<Box<dyn Future<Output = ()>>> + Send>;

/// The agent thread of one host. The thread ends when the host is dropped.
pub struct AgentThread {
    jobs: mpsc::UnboundedSender<Job>,
    thread: OnceLock<ThreadId>,
    runtime: OnceLock<tokio::runtime::Handle>,
}

/// The error when the agent thread is gone (the app is quitting): `error.app.notReady`.
fn stopped() -> AgentError {
    AgentError::text("error.app.notReady")
}

impl AgentThread {
    /// Starts the thread (`codebot-agents`).
    pub fn start() -> Self {
        let (jobs, mut queue) = mpsc::unbounded_channel::<Job>();
        let (thread, runtime) = (OnceLock::new(), OnceLock::new());
        let this = Self { jobs, thread, runtime };
        let (ready, started) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name("codebot-agents".into()).spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(runtime) => runtime,
                Err(error) => {
                    tracing::error!(%error, "The agent thread could not start its runtime.");
                    return;
                }
            };
            let _ = ready.send((std::thread::current().id(), runtime.handle().clone()));
            let local = tokio::task::LocalSet::new();
            local.block_on(&runtime, async move {
                while let Some(job) = queue.recv().await {
                    tokio::task::spawn_local(job());
                }
            });
            // The host is gone: let the started jobs end.
            runtime.block_on(local);
        });
        match spawned {
            Ok(_) => {
                if let Ok((id, handle)) = started.recv() {
                    let _ = this.thread.set(id);
                    let _ = this.runtime.set(handle);
                }
            }
            Err(error) => tracing::error!(%error, "The agent thread could not start."),
        }
        this
    }

    /// True on the agent thread.
    pub fn is_current(&self) -> bool {
        self.thread.get() == Some(&std::thread::current().id())
    }

    /// The tokio runtime of the agent thread, for the services whose `Send` tasks and timers run there (their state
    /// changes then stay on the agent thread, as in the TypeScript event loop). `None` when the thread did not start.
    pub fn runtime(&self) -> Option<&tokio::runtime::Handle> {
        self.runtime.get()
    }

    /// Runs `work` on the agent thread and gives its result. The future may wait; other jobs run meanwhile.
    pub async fn run<T, F, Fut>(&self, work: F) -> AgentResult<T>
    where
        T: Send + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = T> + 'static,
    {
        let (answer, result) = oneshot::channel();
        let job: Job = Box::new(move || {
            Box::pin(async move {
                let _ = answer.send(work().await);
            })
        });
        self.jobs.send(job).map_err(|_| stopped())?;
        result.await.map_err(|_| stopped())
    }

    /// Runs synchronous `work` on the agent thread and waits for it, from a thread that may block (an engine's port
    /// call, a provider reader). On the agent thread it runs at once. Never call it on an async worker thread.
    pub fn run_blocking<T, F>(&self, work: F) -> AgentResult<T>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        if self.is_current() {
            return Ok(work());
        }
        let (answer, result) = std::sync::mpsc::channel();
        let job: Job = Box::new(move || {
            Box::pin(async move {
                let _ = answer.send(work());
            })
        });
        self.jobs.send(job).map_err(|_| stopped())?;
        result.recv().map_err(|_| stopped())
    }

    /// Runs `work`, a future, on the agent thread and waits for its result, from a thread that may block (an engine's
    /// port call whose answer waits). Other jobs run on the agent thread while the future waits. On the agent thread it
    /// fails, because the thread cannot wait for its own job.
    pub fn run_wait<T, F, Fut>(&self, work: F) -> AgentResult<T>
    where
        T: Send + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = T> + 'static,
    {
        if self.is_current() {
            return Err(AgentError::new("The agent thread cannot wait for its own job."));
        }
        let (answer, result) = std::sync::mpsc::channel();
        let job: Job = Box::new(move || {
            Box::pin(async move {
                let _ = answer.send(work().await);
            })
        });
        self.jobs.send(job).map_err(|_| stopped())?;
        result.recv().map_err(|_| stopped())
    }

    /// Sends `work` to the agent thread and does not wait (an event that needs no answer).
    pub fn spawn<F, Fut>(&self, work: F) -> bool
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = ()> + 'static,
    {
        self.jobs.send(Box::new(move || Box::pin(work()))).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn jobs_run_on_one_thread_in_order_and_interleave_only_at_awaits() {
        let thread = Arc::new(AgentThread::start());
        let log = Arc::new(Mutex::new(Vec::new()));
        let (open, gate) = oneshot::channel::<()>();
        let first = {
            let (thread, log) = (thread.clone(), log.clone());
            tokio::spawn(async move {
                thread
                    .run(move || async move {
                        log.lock().unwrap().push("first starts");
                        let _ = gate.await;
                        log.lock().unwrap().push("first ends");
                        std::thread::current().id()
                    })
                    .await
            })
        };
        while log.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        let second_log = log.clone();
        let second = thread.run(move || async move {
            second_log.lock().unwrap().push("second runs while first waits");
            std::thread::current().id()
        });
        let second_id = second.await.unwrap();
        open.send(()).unwrap();
        let first_id = first.await.unwrap().unwrap();
        assert_eq!(first_id, second_id);
        assert_ne!(first_id, std::thread::current().id());
        assert_eq!(*log.lock().unwrap(), ["first starts", "second runs while first waits", "first ends"]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn blocking_work_from_another_thread_waits_for_the_agent_thread_and_runs_at_once_on_it() {
        let thread = Arc::new(AgentThread::start());
        let other = thread.clone();
        let answer = tokio::task::spawn_blocking(move || other.run_blocking(|| 41 + 1)).await.unwrap();
        assert_eq!(answer.unwrap(), 42);
        let inner = thread.clone();
        let nested = thread
            .run(move || async move {
                let local = Rc::new(RefCell::new(0));
                let seen = local.clone();
                let value = inner.run_blocking(move || 7).unwrap();
                *seen.borrow_mut() = value;
                (inner.is_current(), *local.borrow())
            })
            .await
            .unwrap();
        assert_eq!(nested, (true, 7));
        assert!(!thread.is_current());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_engine_waiting_on_the_agent_thread_can_be_answered_while_a_job_awaits_it() {
        // A handler awaits an engine (a blocking thread) whose port call needs the agent thread: no deadlock.
        let thread = Arc::new(AgentThread::start());
        let engine_side = thread.clone();
        let answer = thread
            .run(move || async move {
                tokio::task::spawn_blocking(move || engine_side.run_blocking(|| "port answer")).await.unwrap()
            })
            .await
            .unwrap();
        assert_eq!(answer.unwrap(), "port answer");
    }

    #[test]
    fn a_blocking_caller_waits_for_a_future_while_other_jobs_run() {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let thread = Arc::new(AgentThread::start());
        let (open, gate) = oneshot::channel::<&'static str>();
        let (started, waiting) = std::sync::mpsc::channel::<()>();
        let waiter = {
            let thread = thread.clone();
            std::thread::spawn(move || {
                thread.run_wait(move || async move {
                    let _ = started.send(());
                    gate.await.unwrap_or("closed")
                })
            })
        };
        waiting.recv().unwrap();
        let opener = thread.clone();
        runtime.block_on(async move {
            opener
                .run(move || async move {
                    let _ = open.send("opened by a later job");
                })
                .await
                .unwrap();
        });
        assert_eq!(waiter.join().unwrap().unwrap(), "opened by a later job");
        let inner = thread.clone();
        let refused = runtime.block_on(thread.run(move || async move { inner.run_wait(|| async { 1 }).map_err(|e| e.message) }));
        assert_eq!(refused.unwrap(), Err("The agent thread cannot wait for its own job.".to_string()));
    }
}
