//! Per-call context carried in task-locals: how long a tool call may wait for
//! quota, and notices that must reach the agent even if its script ignores them.

use std::cell::RefCell;
use std::future::Future;
use std::time::Duration;

use tokio::time::Instant;

/// Longest time one tool call waits for Google quota before failing.
pub const MAX_QUOTA_WAIT: Duration = Duration::from_secs(20);
/// Time kept free at the end of a script so it can still return its result.
const SCRIPT_MARGIN: Duration = Duration::from_secs(5);
const MAX_NOTICES: usize = 8;

tokio::task_local! {
    static WAIT_UNTIL: Instant;
    static SCRIPT_DEADLINE: Instant;
    static NOTICES: RefCell<Vec<String>>;
}

/// Runs a whole script; quota waits inside it end before `timeout` does.
pub async fn with_script_timeout<F: Future>(timeout: Duration, fut: F) -> F::Output {
    let usable = timeout.saturating_sub(SCRIPT_MARGIN);
    SCRIPT_DEADLINE.scope(Instant::now() + usable, fut).await
}

/// Runs one tool call with its own quota wait budget.
pub async fn with_call_budget<F: Future>(fut: F) -> F::Output {
    WAIT_UNTIL.scope(default_wait_until(), fut).await
}

fn default_wait_until() -> Instant {
    let own = Instant::now() + MAX_QUOTA_WAIT;
    SCRIPT_DEADLINE
        .try_with(|deadline| own.min(*deadline))
        .unwrap_or(own)
}

/// The instant after which the current call must not keep waiting for quota.
pub fn wait_until() -> Instant {
    WAIT_UNTIL
        .try_with(|until| *until)
        .unwrap_or_else(|_| default_wait_until())
}

/// Runs `fut` and returns its output with the notices raised meanwhile.
pub async fn with_notices<F: Future>(fut: F) -> (F::Output, Vec<String>) {
    NOTICES
        .scope(RefCell::new(Vec::new()), async {
            let out = fut.await;
            (out, NOTICES.with(RefCell::take))
        })
        .await
}

/// Raises a notice for the agent; repeated and excess notices are dropped.
pub fn notify(message: String) {
    let _ = NOTICES.try_with(|notices| {
        let mut notices = notices.borrow_mut();
        if notices.len() < MAX_NOTICES && !notices.contains(&message) {
            notices.push(message);
        }
    });
}
