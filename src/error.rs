use std::time::Duration;

use serde_json::Value;
use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("{0}")]
    User(String),

    #[error("Google API error ({status}): {message}")]
    Api { status: u16, message: String },

    /// Google (or the client-side limiter) refused a request over quota. Not
    /// an [`Error::Api`], so the tools' 403 mappings cannot relabel it as a
    /// permission problem. `text` is the complete agent-facing message.
    #[error("{text}")]
    RateLimited {
        text: String,
        reason: String,
        retry_after: Option<u64>,
    },

    #[error("Authentication error: {0}")]
    Auth(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Not implemented: {0}")]
    NotImplemented(&'static str),
}

/// Quota reasons Google sends with HTTP 403 (legacy and `google.rpc` names).
const QUOTA_REASONS: &[&str] = &[
    "rateLimitExceeded",
    "userRateLimitExceeded",
    "quotaExceeded",
    "dailyLimitExceeded",
    "sharingRateLimitExceeded",
    "RATE_LIMIT_EXCEEDED",
    "RESOURCE_EXHAUSTED",
];

/// Quota reasons that a retry within the same call cannot fix.
const LONG_QUOTA_REASONS: &[&str] = &[
    "quotaExceeded",
    "dailyLimitExceeded",
    "sharingRateLimitExceeded",
];

/// The quota reason of a Google error body, if it has one.
fn quota_reason(body: &str) -> Option<String> {
    let body: Value = serde_json::from_str(body).ok()?;
    let error = body.get("error")?;
    let listed = ["errors", "details"]
        .iter()
        .filter_map(|key| error.get(key).and_then(Value::as_array))
        .flatten()
        .filter_map(|item| item.get("reason"));
    listed
        .chain(error.get("status"))
        .filter_map(Value::as_str)
        .find(|reason| QUOTA_REASONS.contains(reason))
        .map(str::to_string)
}

impl Error {
    /// Builds the error for a failed Google response, telling quota
    /// rejections (HTTP 429, or 403 with a quota reason) from the rest.
    pub(crate) fn from_response(
        status: reqwest::StatusCode,
        retry_after: Option<&str>,
        body: &str,
    ) -> Self {
        let message = crate::google::extract_api_error_message(status, body);
        let too_many = status == reqwest::StatusCode::TOO_MANY_REQUESTS;
        // Not a rate limit: waiting does not help. A plain user error, so no
        // tool relabels it as a permission problem.
        if status == reqwest::StatusCode::FORBIDDEN && body.contains("\"storageQuotaExceeded\"") {
            return Self::User(format!(
                "[STORAGE_FULL] Google Drive storage is full. Free up space; retrying will not help. Permissions are fine. Google: {message}"
            ));
        }
        let reason = match quota_reason(body) {
            Some(reason) if too_many || status == reqwest::StatusCode::FORBIDDEN => reason,
            _ if too_many => "tooManyRequests".to_string(),
            _ => {
                return Self::Api {
                    status: status.as_u16(),
                    message,
                }
            }
        };
        let retry_after = retry_after.and_then(|v| v.trim().parse::<u64>().ok());
        let advice = if LONG_QUOTA_REASONS.contains(&reason.as_str()) {
            "This limit does not reset within a minute; do not retry in a loop.".to_string()
        } else if let Some(secs) = retry_after {
            format!("Retry in ~{secs}s.")
        } else if message.to_ascii_lowercase().contains("retry after") {
            "Retry at the time Google gives below.".to_string()
        } else {
            "Retry in ~60s.".to_string()
        };
        Self::RateLimited {
            text: format!(
                "[RATE_LIMITED] Google API quota ({} {reason}). This request was not executed. {advice} Permissions are fine; do not re-authorize. Google: {message}",
                status.as_u16()
            ),
            reason,
            retry_after,
        }
    }

    /// Every request slot stayed taken for as long as the call may wait.
    pub(crate) fn slots_busy() -> Self {
        Self::RateLimited {
            text: "[RATE_LIMITED] Too many Gmail requests in flight. This request was not sent. Retry in ~10s.".to_string(),
            reason: "localConcurrency".to_string(),
            retry_after: Some(10),
        }
    }

    /// The client-side limiter refused to send a request.
    pub(crate) fn local_rate_limit(wait: Duration, units_per_min: u32) -> Self {
        let secs = wait.as_secs_f64().ceil() as u64;
        Self::RateLimited {
            text: format!(
                "[RATE_LIMITED] Gmail quota budget used up ({units_per_min} units/min, {}) or paused after Google rejections. This request was not sent. Retry in ~{secs}s. Permissions are fine; do not re-authorize.",
                crate::quota::UNITS_ENV
            ),
            reason: "localQuotaBudget".to_string(),
            retry_after: Some(secs),
        }
    }

    /// Whether this is a quota rejection that may clear within the call.
    pub(crate) fn is_short_rate_limit(&self) -> bool {
        matches!(self, Self::RateLimited { reason, .. }
            if !LONG_QUOTA_REASONS.contains(&reason.as_str()))
    }

    pub fn retry_after_seconds(&self) -> Option<u64> {
        match self {
            Self::RateLimited { retry_after, .. } => *retry_after,
            _ => None,
        }
    }

    pub fn code(&self) -> Option<u16> {
        match self {
            Self::Api { status, .. } => Some(*status),
            _ => None,
        }
    }

    pub fn api_message(&self) -> &str {
        match self {
            Self::User(msg)
            | Self::Auth(msg)
            | Self::Api { message: msg, .. }
            | Self::RateLimited { text: msg, .. } => msg,
            Self::NotImplemented(name) => name,
            Self::Io(_) => "",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    #[test]
    fn error_code_and_display() {
        let user = Error::User("invalid input".to_string());
        assert_eq!(user.code(), None);
        assert_eq!(user.to_string(), "invalid input");
        assert_eq!(user.api_message(), "invalid input");

        let api = Error::Api {
            status: 404,
            message: "File not found".to_string(),
        };
        assert_eq!(api.code(), Some(404));
        assert_eq!(api.to_string(), "Google API error (404): File not found");
        assert_eq!(api.api_message(), "File not found");

        let auth = Error::Auth("refresh failed".to_string());
        assert_eq!(auth.code(), None);
        assert_eq!(auth.to_string(), "Authentication error: refresh failed");
        assert_eq!(auth.api_message(), "refresh failed");

        let io_err = Error::from(io::Error::new(io::ErrorKind::NotFound, "missing"));
        assert_eq!(io_err.code(), None);
        assert!(io_err.to_string().starts_with("I/O error:"));

        let ni = Error::NotImplemented("op");
        assert_eq!(ni.code(), None);
        assert_eq!(ni.to_string(), "Not implemented: op");
    }

    #[test]
    fn quota_rejections_are_not_api_errors() {
        use reqwest::StatusCode;
        let body = |reason: &str| {
            format!(
                r#"{{"error":{{"code":403,"message":"Slow down","errors":[{{"domain":"usageLimits","reason":"{reason}"}}]}}}}"#
            )
        };
        let from = |status, body: &str| Error::from_response(status, None, body);

        for reason in ["rateLimitExceeded", "userRateLimitExceeded"] {
            let err = from(StatusCode::FORBIDDEN, &body(reason));
            assert_eq!(err.code(), None);
            assert!(err.is_short_rate_limit());
            let text = err.to_string();
            assert!(text.starts_with("[RATE_LIMITED]"), "{text}");
            assert!(
                text.contains(reason) && text.contains("Slow down"),
                "{text}"
            );
        }
        let daily = from(StatusCode::FORBIDDEN, &body("dailyLimitExceeded"));
        assert!(matches!(daily, Error::RateLimited { .. }));
        assert!(!daily.is_short_rate_limit());

        for reason in ["domainPolicy", "insufficientPermissions"] {
            let err = from(StatusCode::FORBIDDEN, &body(reason));
            assert_eq!(err.code(), Some(403), "{reason}");
        }

        let full = from(StatusCode::FORBIDDEN, &body("storageQuotaExceeded"));
        assert_eq!(full.code(), None);
        assert!(full.to_string().starts_with("[STORAGE_FULL]"), "{full}");

        let rpc = r#"{"error":{"message":"m","status":"PERMISSION_DENIED","details":[{"reason":"RATE_LIMIT_EXCEEDED"}]}}"#;
        assert!(from(StatusCode::FORBIDDEN, rpc).is_short_rate_limit());
        let plain = Error::from_response(StatusCode::TOO_MANY_REQUESTS, Some("7"), "busy");
        assert_eq!(plain.retry_after_seconds(), Some(7));
        assert_eq!(from(StatusCode::NOT_FOUND, "x").code(), Some(404));
    }
}
