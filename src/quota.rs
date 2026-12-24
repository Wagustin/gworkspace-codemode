//! Client-side Gmail quota: a sliding one-minute window of quota units plus a
//! cap on simultaneous requests.
//!
//! Gmail allows 6,000 units per minute, user and project, and answers bursts
//! above that with HTTP 403. The default budget stays below it because other
//! processes on the same account and OAuth project share the same allowance.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use reqwest::Method;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

use crate::callctx;
use crate::error::{Error, Result};

pub const UNITS_ENV: &str = "GWCM_GMAIL_UNITS_PER_MIN";
pub const DEFAULT_UNITS_PER_MIN: u32 = 5_000;
const MIN_UNITS_PER_MIN: u32 = 200;
const MAX_UNITS_PER_MIN: u32 = 1_200_000;
pub const MAX_CONCURRENT: usize = 8;
const WINDOW: Duration = Duration::from_secs(60);
/// Pause for the whole client once Google keeps rejecting requests.
const COOLDOWN: Duration = Duration::from_secs(30);
/// Share of the budget (one in this many units) that reads leave for writes,
/// so a heavy read script cannot stop the agent from sending a reply.
const WRITE_RESERVE_DIVISOR: u32 = 10;

/// Parses the `GWCM_GMAIL_UNITS_PER_MIN` value; unset or blank is the default.
pub fn parse_units(raw: Option<&str>) -> Result<u32> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(DEFAULT_UNITS_PER_MIN);
    };
    s.parse()
        .ok()
        .filter(|n| (MIN_UNITS_PER_MIN..=MAX_UNITS_PER_MIN).contains(n))
        .ok_or_else(|| {
            Error::User(format!(
                "{UNITS_ENV}: expected integer in {MIN_UNITS_PER_MIN}..={MAX_UNITS_PER_MIN}, got \"{s}\"."
            ))
        })
}

pub fn units_from_env() -> Result<u32> {
    parse_units(std::env::var(UNITS_ENV).ok().as_deref())
}

/// Quota units Gmail charges for a request.
/// <https://developers.google.com/workspace/gmail/api/reference/quota>
pub fn gmail_cost(method: &Method, path: &str, query: &[(&str, String)]) -> u32 {
    let path = path.split('?').next().unwrap_or("").trim_matches('/');
    let mut parts = path.split('/').skip(2);
    let (collection, id, action) = (parts.next(), parts.next(), parts.next());
    let light = query
        .iter()
        .any(|(k, v)| *k == "format" && matches!(v.as_str(), "metadata" | "minimal"));
    let read = *method == Method::GET;
    match (collection, id, action) {
        (Some("messages" | "drafts"), Some("send"), _) => 100,
        (Some("messages"), _, Some("attachments")) => 20,
        (Some("messages"), Some(_), Some("trash")) => 20,
        (Some("messages"), Some(_), Some(_)) => 5,
        (Some("messages"), Some(_), None) if *method == Method::DELETE => 10,
        (Some("profile"), ..) => 1,
        (Some("messages" | "drafts"), Some(_), None) if read => {
            if light {
                20
            } else {
                60
            }
        }
        (Some("messages" | "drafts"), None, _) if read => 5,
        (Some("labels"), ..) if read => 1,
        (Some("drafts"), Some(_), _) if *method == Method::PUT => 15,
        (Some("drafts"), ..) => 10,
        _ => 5,
    }
}

#[derive(Debug, Default)]
struct State {
    spent: VecDeque<(Instant, u32)>,
    used: u32,
    blocked_until: Option<Instant>,
    strikes: u32,
}

#[derive(Debug)]
pub struct GmailQuota {
    units_per_window: u32,
    window: Duration,
    slots: Arc<Semaphore>,
    state: Mutex<State>,
}

impl GmailQuota {
    pub fn new(units_per_min: u32) -> Self {
        Self::with_window(units_per_min, WINDOW)
    }

    fn with_window(units_per_window: u32, window: Duration) -> Self {
        Self {
            units_per_window,
            window,
            slots: Arc::new(Semaphore::new(MAX_CONCURRENT)),
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Books `cost` units, or returns how long to wait until they fit.
    fn try_book(&self, cost: u32, write: bool) -> std::result::Result<(), Duration> {
        let now = Instant::now();
        let mut state = self.state();
        while let Some(&(at, units)) = state.spent.front() {
            if now.duration_since(at) < self.window {
                break;
            }
            state.used -= units;
            state.spent.pop_front();
        }

        // Writes are never retried, so they skip the pause: Google decides.
        let mut ready = state.blocked_until.filter(|until| !write && *until > now);
        let limit = if write {
            self.units_per_window
        } else {
            self.units_per_window - self.units_per_window / WRITE_RESERVE_DIVISOR
        };
        let mut excess = (state.used + cost).saturating_sub(limit);
        for &(at, units) in &state.spent {
            if excess == 0 {
                break;
            }
            excess = excess.saturating_sub(units);
            ready = ready.max(Some(at + self.window));
        }
        if let Some(ready) = ready {
            return Err(ready.saturating_duration_since(now));
        }
        state.spent.push_back((now, cost));
        state.used += cost;
        Ok(())
    }

    /// Waits for a request slot and `cost` units. Fails at once, without
    /// sending anything, when the wait would outlast the current call.
    pub async fn acquire(&self, cost: u32, write: bool) -> Result<OwnedSemaphorePermit> {
        loop {
            let slot = Arc::clone(&self.slots).acquire_owned();
            let permit = tokio::time::timeout_at(callctx::wait_until(), slot)
                .await
                .map_err(|_| Error::slots_busy())?
                .map_err(|_| Error::User("Gmail request limiter is closed.".to_string()))?;
            let Err(wait) = self.try_book(cost, write) else {
                return Ok(permit);
            };
            drop(permit);
            if Instant::now() + wait > callctx::wait_until() {
                return Err(Error::local_rate_limit(wait, self.units_per_window));
            }
            tokio::time::sleep(wait + Duration::from_millis(5)).await;
        }
    }

    /// Pauses every Gmail request after a quota rejection: 1 s, then 2 s, then
    /// the long cooldown. Rejections are counted per client, not per request;
    /// otherwise requests waiting in line would each start their own retries.
    pub fn rejected(&self, retry_after: Option<Duration>) {
        let now = Instant::now();
        let mut state = self.state();
        if state.blocked_until.is_some_and(|until| until > now) {
            return; // Same burst as the rejection that started this pause.
        }
        state.strikes += 1;
        let pause = match state.strikes {
            1 => Duration::from_secs(1),
            2 => Duration::from_secs(2),
            _ => COOLDOWN,
        };
        let pause = pause.max(retry_after.unwrap_or_default().min(self.window));
        state.blocked_until = Some(now + pause);
    }

    /// Ends the count of consecutive rejections.
    pub fn accepted(&self) {
        self.state().strikes = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn costs_follow_the_published_table() {
        let format = |f: &str| vec![("format", f.to_string())];
        let get = |path: &str, q: &[(&str, String)]| gmail_cost(&Method::GET, path, q);
        assert_eq!(get("users/me/messages", &[]), 5);
        assert_eq!(get("users/me/messages/a", &format("metadata")), 20);
        assert_eq!(get("users/me/messages/a", &format("full")), 60);
        assert_eq!(get("users/me/messages/a", &[]), 60);
        assert_eq!(get("users/me/messages/a/attachments/b", &[]), 20);
        assert_eq!(get("users/me/drafts", &[]), 5);
        assert_eq!(get("users/me/drafts/d", &format("metadata")), 20);
        assert_eq!(get("users/me/labels", &[]), 1);
        let post = |path: &str| gmail_cost(&Method::POST, path, &[]);
        assert_eq!(post("users/me/messages/send"), 100);
        assert_eq!(post("users/me/drafts/send"), 100);
        assert_eq!(post("users/me/messages/a/modify"), 5);
        assert_eq!(post("users/me/messages/a/trash"), 20);
        assert_eq!(gmail_cost(&Method::DELETE, "users/me/messages/a", &[]), 10);
        assert_eq!(post("users/me/drafts"), 10);
    }

    #[test]
    fn units_env_is_validated() {
        assert_eq!(parse_units(None).unwrap(), DEFAULT_UNITS_PER_MIN);
        assert_eq!(parse_units(Some(" ")).unwrap(), DEFAULT_UNITS_PER_MIN);
        assert_eq!(parse_units(Some("2500")).unwrap(), 2_500);
        for bad in ["0", "199", "-1", "abc", "1200001"] {
            assert!(parse_units(Some(bad)).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn waits_for_the_window_when_the_wait_is_short() {
        let quota = GmailQuota::with_window(200, Duration::from_millis(200));
        let started = Instant::now();
        for _ in 0..3 {
            drop(quota.acquire(90, false).await.unwrap());
        }
        assert!(started.elapsed() >= Duration::from_millis(200));
    }

    #[tokio::test]
    async fn fails_at_once_when_the_wait_is_too_long() {
        let quota = GmailQuota::new(200);
        drop(quota.acquire(180, false).await.unwrap());
        let started = Instant::now();
        let err = quota.acquire(20, false).await.unwrap_err().to_string();
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(err.contains("[RATE_LIMITED]"), "{err}");
        assert!(err.contains("was not sent"), "{err}");
        assert!(err.contains("Retry in ~60s"), "{err}");
    }

    #[tokio::test]
    async fn cooldown_blocks_other_requests() {
        let quota = GmailQuota::new(5_000);
        quota.rejected(Some(Duration::from_secs(45)));
        let err = quota.acquire(5, false).await.unwrap_err();
        assert_eq!(err.retry_after_seconds(), Some(45));
    }

    #[test]
    fn a_burst_of_rejections_counts_once() {
        let quota = GmailQuota::new(5_000);
        for _ in 0..8 {
            quota.rejected(None);
        }
        assert_eq!(quota.state().strikes, 1);
        quota.accepted();
        assert_eq!(quota.state().strikes, 0);
    }

    #[tokio::test]
    async fn a_short_script_deadline_bounds_the_wait() {
        let quota = GmailQuota::with_window(200, Duration::from_secs(3));
        drop(quota.acquire(180, false).await.unwrap());
        let res =
            callctx::with_script_timeout(Duration::from_secs(6), quota.acquire(20, false)).await;
        assert!(res.is_err());
    }

    #[tokio::test]
    async fn reads_leave_room_and_skip_no_pause_for_writes() {
        let quota = GmailQuota::new(1_000);
        drop(quota.acquire(900, false).await.unwrap());
        assert!(quota.acquire(5, false).await.is_err());
        drop(quota.acquire(100, true).await.unwrap());
        assert!(quota.acquire(5, true).await.is_err());

        let paused = GmailQuota::new(1_000);
        paused.rejected(Some(Duration::from_secs(45)));
        assert!(paused.acquire(5, false).await.is_err());
        assert!(paused.acquire(100, true).await.is_ok());
    }

    #[tokio::test]
    async fn waiting_for_a_slot_is_bounded() {
        let quota = GmailQuota::new(5_000);
        let mut held = Vec::new();
        for _ in 0..MAX_CONCURRENT {
            held.push(quota.acquire(5, false).await.unwrap());
        }
        let short = Duration::from_secs(6);
        let err = callctx::with_script_timeout(short, quota.acquire(5, false))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("in flight"), "{err}");
    }
}
