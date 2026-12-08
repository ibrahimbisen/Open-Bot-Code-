//! Port of src/backend/browser-screencast-pacing.ts: at most one frame per interval; newer frames
//! replace a held one, and the held frame is released when the interval ends.
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;

pub const MIN_INTERVAL: Duration = Duration::from_millis(33);

struct State<T> {
    last: Option<Instant>,
    held: Option<T>,
    timer: bool,
}

pub struct FramePacer<T: Send + 'static> {
    state: Arc<Mutex<State<T>>>,
    emit: Arc<dyn Fn(T) + Send + Sync>,
    interval: Duration,
    stopped: Arc<std::sync::atomic::AtomicBool>,
}

impl<T: Send + 'static> FramePacer<T> {
    pub fn new(interval: Duration, emit: impl Fn(T) + Send + Sync + 'static) -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                last: None,
                held: None,
                timer: false,
            })),
            emit: Arc::new(emit),
            interval,
            stopped: Arc::default(),
        }
    }

    /// Must run inside a tokio runtime (the timer is a task that ends by itself).
    pub fn offer(&self, frame: T) {
        if self.stopped.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let now = Instant::now();
        let mut st = self.state.lock().unwrap();
        let wait = st
            .last
            .map(|l| self.interval.saturating_sub(now - l))
            .unwrap_or(Duration::ZERO);
        if wait.is_zero() && !st.timer {
            st.last = Some(now);
            drop(st);
            (self.emit)(frame);
            return;
        }
        st.held = Some(frame);
        if !st.timer {
            st.timer = true;
            let (state, emit, stopped) =
                (self.state.clone(), self.emit.clone(), self.stopped.clone());
            tokio::spawn(async move {
                tokio::time::sleep(wait).await;
                let frame = {
                    let mut st = state.lock().unwrap();
                    st.timer = false;
                    let f = st.held.take();
                    if f.is_some() {
                        st.last = Some(Instant::now());
                    }
                    f
                };
                if let Some(f) = frame
                    && !stopped.load(std::sync::atomic::Ordering::Relaxed)
                {
                    emit(f);
                }
            });
        }
    }

    pub fn stop(&self) {
        self.stopped
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let mut st = self.state.lock().unwrap();
        st.held = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test(start_paused = true)]
    async fn holds_latest_and_emits_after_interval() {
        let seen = Arc::new(Mutex::new(vec![]));
        let s2 = seen.clone();
        let p = FramePacer::new(MIN_INTERVAL, move |f: u32| s2.lock().unwrap().push(f));
        p.offer(1); // immediate
        p.offer(2); // held
        p.offer(3); // replaces 2
        assert_eq!(*seen.lock().unwrap(), vec![1]);
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(*seen.lock().unwrap(), vec![1, 3]);
        tokio::time::sleep(Duration::from_millis(40)).await;
        p.offer(4); // interval passed: immediate
        assert_eq!(*seen.lock().unwrap(), vec![1, 3, 4]);
    }

    #[tokio::test(start_paused = true)]
    async fn stop_drops_held_frame() {
        let n = Arc::new(AtomicUsize::new(0));
        let n2 = n.clone();
        let p = FramePacer::new(MIN_INTERVAL, move |_: u32| {
            n2.fetch_add(1, Ordering::SeqCst);
        });
        p.offer(1);
        p.offer(2);
        p.stop();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(n.load(Ordering::SeqCst), 1);
    }
}
