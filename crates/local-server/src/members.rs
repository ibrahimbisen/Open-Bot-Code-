//! `LocalServerMembers`: the host of the child reads its account directory through the desktop app.
//!
//! `list()` asks once (`CODEBOT_LOCAL_SERVER_REQUEST members`) while no request is open; every caller meanwhile waits
//! for the same answer, each with its own 30 s limit. A caller whose limit ends gets "The desktop app did not read the
//! account directory." and, when its request is still the open one, closes it (the next `list()` asks again). A
//! `members` command answers the open request; with no open request the host applies the list itself (the desktop app
//! sends one when the account directory changed). `members-unavailable` fails the open request.
use crate::deferred::Deferred;
use crate::protocol::{MEMBERS_TIMEOUT, TEXT_MEMBERS_UNAVAILABLE};
use codebot_app_services::ServiceError;
use serde_json::Value;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

type Answer = Result<Vec<Value>, ServiceError>;

/// `membersUnavailable()`.
pub fn members_unavailable() -> ServiceError {
    ServiceError::new(TEXT_MEMBERS_UNAVAILABLE)
}

pub struct ChildMembers {
    request: Box<dyn Fn() + Send + Sync>,
    pending: Mutex<Option<Arc<Deferred<Answer>>>>,
    timeout: Duration,
}

/// The `ensuring` of `list()`: the open request is closed when this caller's wait ends in any way (also when the
/// caller stops waiting), if it is still the same request.
struct ClearOnExit<'a> {
    members: &'a ChildMembers,
    current: &'a Arc<Deferred<Answer>>,
}

impl Drop for ClearOnExit<'_> {
    fn drop(&mut self) {
        let mut pending = self.members.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if pending.as_ref().is_some_and(|open| Arc::ptr_eq(open, self.current)) {
            *pending = None;
        }
    }
}

impl ChildMembers {
    /// `new LocalServerMembers(request)`: `request` writes the members request line.
    pub fn new(request: impl Fn() + Send + Sync + 'static) -> Self {
        Self::with_timeout(request, MEMBERS_TIMEOUT)
    }

    /// The same with another time limit (tests).
    pub fn with_timeout(request: impl Fn() + Send + Sync + 'static, timeout: Duration) -> Self {
        Self { request: Box::new(request), pending: Mutex::new(None), timeout }
    }

    /// `list()`: `RemoteMemberRecord[]` from the desktop app.
    pub async fn list(&self) -> Answer {
        let (current, ask) = {
            let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            match pending.as_ref() {
                Some(open) => (Arc::clone(open), false),
                None => {
                    let open = Deferred::new();
                    *pending = Some(Arc::clone(&open));
                    (open, true)
                }
            }
        };
        let _clear = ClearOnExit { members: self, current: &current };
        if ask {
            (self.request)();
        }
        match tokio::time::timeout(self.timeout, current.wait()).await {
            Ok(answer) => answer,
            Err(_) => Err(members_unavailable()),
        }
    }

    /// `answer(members | null)`: false when no request is open.
    pub fn answer(&self, members: Option<Vec<Value>>) -> bool {
        let Some(open) = self.pending.lock().unwrap_or_else(PoisonError::into_inner).take() else { return false };
        open.done(members.ok_or_else(members_unavailable));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn counted(timeout: Duration) -> (Arc<ChildMembers>, Arc<AtomicUsize>) {
        let asked = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        let members = ChildMembers::with_timeout(move || _ = count.fetch_add(1, Ordering::SeqCst), timeout);
        (Arc::new(members), asked)
    }

    #[tokio::test]
    async fn callers_share_one_request_and_its_answer() {
        let (members, asked) = counted(Duration::from_secs(5));
        let first = tokio::spawn({
            let members = Arc::clone(&members);
            async move { members.list().await }
        });
        let second = tokio::spawn({
            let members = Arc::clone(&members);
            async move { members.list().await }
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert!(members.answer(Some(vec![json!({ "membershipId": "m" })])));
        assert_eq!(first.await.unwrap().unwrap().len(), 1);
        assert_eq!(second.await.unwrap().unwrap().len(), 1);
        assert!(!members.answer(Some(Vec::new())), "no open request after the answer");
    }

    #[tokio::test]
    async fn unavailable_and_time_limit() {
        let (members, asked) = counted(Duration::from_millis(50));
        let waiting = tokio::spawn({
            let members = Arc::clone(&members);
            async move { members.list().await }
        });
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert!(members.answer(None));
        assert_eq!(waiting.await.unwrap(), Err(members_unavailable()));
        assert_eq!(members.list().await, Err(members_unavailable()));
        assert_eq!(asked.load(Ordering::SeqCst), 2);
        assert!(!members.answer(None), "the timed-out request was closed");
        let again = tokio::spawn({
            let members = Arc::clone(&members);
            async move { members.list().await }
        });
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert_eq!(asked.load(Ordering::SeqCst), 3);
        assert!(members.answer(Some(Vec::new())));
        assert_eq!(again.await.unwrap(), Ok(Vec::new()));
    }

    #[tokio::test]
    async fn a_caller_that_stops_waiting_closes_its_request() {
        let (members, asked) = counted(Duration::from_secs(5));
        let waiting = tokio::spawn({
            let members = Arc::clone(&members);
            async move { members.list().await }
        });
        tokio::time::sleep(Duration::from_millis(10)).await;
        waiting.abort();
        let _ = waiting.await;
        assert!(!members.answer(Some(Vec::new())));
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }
}
