//! A stop that is told once and heard by everyone, also by those who listen later.
use std::sync::{Arc, Mutex, PoisonError, Weak};
use tokio::sync::watch;

/// Clones share it. Cancelling it cancels its children; a child never cancels its parent.
#[derive(Clone, Debug, Default)]
pub struct CancellationToken(Arc<State>);

#[derive(Debug)]
struct State {
    cancelled: watch::Sender<bool>,
    children: Mutex<Vec<Weak<State>>>,
    /// Keeps the way down open to a child of a child that was itself dropped.
    _parent: Option<Arc<State>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            cancelled: watch::Sender::new(false),
            children: Mutex::default(),
            _parent: None,
        }
    }
}

impl State {
    fn cancel(&self) {
        // Held to the end: whoever cancels second returns only when the children know.
        let mut children = self.children.lock().unwrap_or_else(PoisonError::into_inner);
        for child in children.drain(..).filter_map(|child| child.upgrade()) {
            child.cancel();
        }
        self.cancelled.send_replace(true);
    }
}

impl CancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        *self.0.cancelled.borrow()
    }

    pub fn child_token(&self) -> Self {
        let child = Arc::new(State {
            _parent: Some(self.0.clone()),
            ..State::default()
        });
        let mut children = self
            .0
            .children
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.is_cancelled() {
            child.cancelled.send_replace(true);
        } else {
            children.retain(|child| child.strong_count() > 0);
            children.push(Arc::downgrade(&child));
        }
        Self(child)
    }

    pub async fn cancelled(&self) {
        // `wait_for` looks at the value first, so a cancel before this wait is not lost. It fails
        // only without a sender, and `self` holds it.
        // A stop must be ready even when the task has spent its cooperative budget.
        let mut receiver = self.0.cancelled.subscribe();
        let _ = tokio::task::coop::unconstrained(receiver.wait_for(|done| *done)).await;
    }

    pub async fn cancelled_owned(self) {
        self.cancelled().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::time::timeout;

    #[tokio::test]
    async fn a_stop_is_ready_even_after_the_task_spends_its_budget() {
        let token = CancellationToken::new();
        let waiting = token.cancelled();
        tokio::pin!(waiting);
        assert!(futures_util::poll!(&mut waiting).is_pending());
        token.cancel();
        while tokio::task::coop::has_budget_remaining() {
            tokio::task::consume_budget().await;
        }
        assert!(futures_util::poll!(waiting).is_ready());
    }

    #[test]
    fn waking_an_owner_finds_its_turn_already_cancelled() {
        use std::task::{Context, Wake, Waker};

        struct Owner(CancellationToken);
        impl Wake for Owner {
            fn wake(self: Arc<Self>) {
                assert!(self.0.is_cancelled());
            }
        }

        let token = CancellationToken::new();
        let waker = Waker::from(Arc::new(Owner(token.child_token())));
        let mut waiting = std::pin::pin!(token.cancelled());
        assert!(
            waiting
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        token.cancel();
    }

    async fn hears(token: CancellationToken) {
        timeout(Duration::from_secs(5), token.cancelled_owned())
            .await
            .expect("the cancel is heard");
    }

    #[tokio::test]
    async fn a_cancel_reaches_every_clone_and_child_but_never_a_parent() {
        let token = CancellationToken::default();
        let (clone, child) = (token.clone(), token.child_token());
        let (grandchild, other) = (child.child_token(), token.child_token());
        assert!(!clone.is_cancelled() && !grandchild.is_cancelled());
        assert!(
            timeout(Duration::from_millis(20), grandchild.cancelled())
                .await
                .is_err()
        );

        other.cancel();
        assert!(other.is_cancelled() && !token.is_cancelled() && !child.is_cancelled());

        drop(child);
        clone.cancel();
        clone.cancel();
        // Also before the first wait: nothing is lost.
        for heard in [token.clone(), grandchild, token.child_token()] {
            assert!(heard.is_cancelled());
            hears(heard).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_cancel_racing_the_start_of_a_wait_is_heard() {
        for i in 0..2000 {
            let token = CancellationToken::new();
            let child = token.child_token();
            let waiting = tokio::spawn(hears(token.clone()));
            let cancel = token.clone();
            let cancelling = tokio::spawn(async move { cancel.cancel() });
            let late = tokio::spawn(async move {
                for _ in 0..i % 7 {
                    tokio::task::yield_now().await;
                }
                hears(token.child_token()).await;
            });
            hears(child).await;
            for task in [waiting, cancelling, late] {
                task.await.unwrap();
            }
        }
    }
}

#[cfg(test)]
mod bridge_tests {
    use crate::Bridge;
    use std::time::Duration;

    #[derive(Clone)]
    struct Quiet;
    impl rmcp::ServerHandler for Quiet {}

    #[tokio::test]
    async fn stopping_the_bridge_ends_the_stream_a_program_listens_on() {
        let bridge = Bridge::start(Quiet).await.unwrap();
        let url = bridge.url.clone();
        let http = reqwest::Client::new();
        let opened = http
            .post(&url)
            .header("accept", "application/json, text/event-stream")
            .header("content-type", "application/json")
            .body(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#)
            .send()
            .await
            .unwrap();
        let session = opened.headers()["mcp-session-id"].clone();
        drop(opened);
        let mut listening = http
            .get(&url)
            .header("accept", "text/event-stream")
            .header("mcp-session-id", session)
            .send()
            .await
            .unwrap();
        assert!(listening.status().is_success());
        let ended = tokio::spawn(async move { while let Ok(Some(_)) = listening.chunk().await {} });
        bridge.stop().await;
        tokio::time::timeout(Duration::from_secs(2), ended)
            .await
            .expect("the stream ends with the bridge")
            .unwrap();
    }
}
