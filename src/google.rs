use std::fs::File;
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::Method;
use serde_json::Value;
use tokio::sync::OwnedSemaphorePermit;

use crate::auth::Auth;
use crate::callctx;
use crate::error::{Error, Result};
use crate::quota::{gmail_cost, GmailQuota, DEFAULT_UNITS_PER_MIN};

const MAX_RETRY_ATTEMPTS: usize = 3;
const JSON_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const UPLOAD_REQUEST_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Api {
    Gmail,
    GmailUpload,
    Calendar,
    Drive,
    Docs,
    Sheets,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    pub oauth_token: String,
    pub gmail: String,
    pub gmail_upload: String,
    pub calendar: String,
    pub drive: String,
    pub docs: String,
    pub sheets: String,
}

impl Endpoints {
    pub fn google() -> Self {
        Self {
            oauth_token: "https://oauth2.googleapis.com/token".to_string(),
            gmail: "https://gmail.googleapis.com/gmail/v1".to_string(),
            gmail_upload: "https://gmail.googleapis.com/upload/gmail/v1".to_string(),
            calendar: "https://www.googleapis.com/calendar/v3".to_string(),
            drive: "https://www.googleapis.com/drive/v3".to_string(),
            docs: "https://docs.googleapis.com/v1".to_string(),
            sheets: "https://sheets.googleapis.com/v4".to_string(),
        }
    }

    pub fn mock(base: &str) -> Self {
        let base = base.trim_end_matches('/');
        Self {
            oauth_token: format!("{base}/oauth/token"),
            gmail: format!("{base}/gmail/v1"),
            gmail_upload: format!("{base}/upload/gmail/v1"),
            calendar: format!("{base}/calendar/v3"),
            drive: format!("{base}/drive/v3"),
            docs: format!("{base}/docs/v1"),
            sheets: format!("{base}/sheets/v4"),
        }
    }

    pub fn from_env() -> Self {
        #[cfg(feature = "mock-endpoints")]
        if let Some(base) = crate::util::env_var("GWCM_API_BASE", "GWMCP_API_BASE") {
            let trimmed = base.trim();
            if !trimmed.is_empty() {
                return Self::mock(trimmed);
            }
        }
        Self::google()
    }

    pub fn base_for(&self, api: Api) -> &str {
        match api {
            Api::Gmail => &self.gmail,
            Api::GmailUpload => &self.gmail_upload,
            Api::Calendar => &self.calendar,
            Api::Drive => &self.drive,
            Api::Docs => &self.docs,
            Api::Sheets => &self.sheets,
        }
    }

    /// Like [`Endpoints::url`], but refuses a `path` with a `.` or `..`
    /// segment (also percent-encoded), which the URL parser would resolve and
    /// thereby move the request to a different API path than the tool meant.
    pub fn checked_url(&self, api: Api, path: &str) -> Result<String> {
        reject_dot_segments(path)?;
        Ok(self.url(api, path))
    }

    pub fn url(&self, api: Api, path: &str) -> String {
        let base = self.base_for(api).trim_end_matches('/');
        let path = path.trim_start_matches('/');
        format!("{base}/{path}")
    }
}

const MAX_REDIRECTS: usize = 5;

/// Hosts that a Google API response may redirect to.
fn is_google_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    ["googleapis.com", "googleusercontent.com", "google.com"]
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// Decides whether to follow a redirect from `first` (the original request
/// URL) to `next`, given `hops` redirects already followed. Only HTTPS Google
/// hosts, or the original host with the original scheme (used by the mock
/// endpoints in tests), are allowed, so a redirect can never carry a request
/// to a third-party host or downgrade it to plain HTTP.
pub(crate) fn redirect_allowed(first: &reqwest::Url, next: &reqwest::Url, hops: usize) -> bool {
    if hops >= MAX_REDIRECTS {
        return false;
    }
    let Some(host) = next.host_str() else {
        return false;
    };
    if next.scheme() == "https" && is_google_host(host) {
        return true;
    }
    next.scheme() == first.scheme()
        && next.host_str() == first.host_str()
        && next.port_or_known_default() == first.port_or_known_default()
}

/// Redirect policy shared by every HTTP client of this crate.
pub(crate) fn redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let hops = attempt.previous().len();
        let allowed = attempt
            .previous()
            .first()
            .is_some_and(|first| redirect_allowed(first, attempt.url(), hops));
        if allowed {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

/// Rejects a request path whose segments include `.` or `..` (in any
/// percent-encoded spelling), since a caller-supplied ID such as `..` would
/// otherwise be resolved away by the URL parser.
pub fn reject_dot_segments(path: &str) -> Result<()> {
    let path = path.split(['?', '#']).next().unwrap_or("");
    for segment in path.split('/') {
        let decoded = segment.to_ascii_lowercase().replace("%2e", ".");
        if decoded == "." || decoded == ".." {
            return Err(Error::User(
                "Invalid ID: \".\" and \"..\" are not valid resource IDs.".to_string(),
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct GoogleClient {
    http: reqwest::Client,
    auth: Arc<Auth>,
    endpoints: Endpoints,
    upload_timeout: Duration,
    gmail_quota: Arc<GmailQuota>,
}

impl GoogleClient {
    pub fn new(auth: Arc<Auth>, endpoints: Endpoints) -> Self {
        let http = reqwest::Client::builder()
            .redirect(redirect_policy())
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(60))
            .tcp_keepalive(Duration::from_secs(30))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            http,
            auth,
            endpoints,
            upload_timeout: UPLOAD_REQUEST_TIMEOUT,
            gmail_quota: Arc::new(GmailQuota::new(DEFAULT_UNITS_PER_MIN)),
        }
    }

    /// Sets the Gmail quota budget, in units per minute.
    pub fn with_gmail_units(mut self, units_per_min: u32) -> Self {
        self.gmail_quota = Arc::new(GmailQuota::new(units_per_min));
        self
    }

    /// Waits for Gmail quota before a request; other APIs are not limited.
    /// Hold the permit until the response arrives.
    pub(crate) async fn acquire_quota(
        &self,
        method: &Method,
        api: Api,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<Option<OwnedSemaphorePermit>> {
        if !matches!(api, Api::Gmail | Api::GmailUpload) {
            return Ok(None);
        }
        let cost = gmail_cost(method, path, query);
        let write = *method != Method::GET;
        self.gmail_quota.acquire(cost, write).await.map(Some)
    }

    /// Decides whether to retry `err`, returning the delay, and slows the
    /// other Gmail requests down after a Gmail quota rejection.
    pub(crate) fn plan_retry(
        &self,
        api: Api,
        status: reqwest::StatusCode,
        retry_after: Option<&str>,
        err: &Error,
        attempt: usize,
        max_attempts: usize,
    ) -> Option<Duration> {
        let quota = err.is_short_rate_limit();
        let gmail_quota = quota && matches!(api, Api::Gmail | Api::GmailUpload);
        let mut delay = None;
        if (quota || is_retryable_status(status)) && attempt + 1 < max_attempts {
            let too_many = reqwest::StatusCode::TOO_MANY_REQUESTS;
            let mut wait = retry_delay(if quota { too_many } else { status }, retry_after, attempt);
            if gmail_quota {
                wait = wait.max(Duration::from_secs(1 << attempt.min(4)));
            }
            // Google's own Retry-After may be longer than the capped delay.
            let asked = Duration::from_secs(err.retry_after_seconds().unwrap_or(0));
            let needed = wait.max(asked);
            if !quota || tokio::time::Instant::now() + needed <= callctx::wait_until() {
                delay = Some(wait);
            }
        }
        // A rejected write (single attempt) may be a sending limit, which says
        // nothing about reads, so only retryable requests pause the client.
        if gmail_quota && max_attempts > 1 {
            self.gmail_quota
                .rejected(err.retry_after_seconds().map(Duration::from_secs));
        }
        delay
    }

    #[cfg(test)]
    fn with_upload_timeout(mut self, timeout: Duration) -> Self {
        self.upload_timeout = timeout;
        self
    }

    pub fn endpoints(&self) -> &Endpoints {
        &self.endpoints
    }

    pub fn auth(&self) -> &Auth {
        &self.auth
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    async fn execute_request(
        &self,
        method: Method,
        api: Api,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
        request_timeout: Option<Duration>,
    ) -> Result<reqwest::Response> {
        let url = self.endpoints.checked_url(api, path)?;
        let mut token = self
            .auth
            .access_token_at(&self.endpoints.oauth_token)
            .await?;
        let max_attempts = if is_retryable_method(&method) {
            MAX_RETRY_ATTEMPTS
        } else {
            1
        };

        let mut attempt = 0usize;
        let mut auth_refreshed = false;
        // The error of the last request that was actually sent.
        let mut sent_error = None;
        loop {
            let permit = match self.acquire_quota(&method, api, path, query).await {
                Ok(permit) => permit,
                Err(err) => return Err(sent_error.unwrap_or(err)),
            };
            let mut req = self.http.request(method.clone(), &url).bearer_auth(&token);
            if let Some(timeout) = request_timeout {
                req = req.timeout(timeout);
            }
            if !query.is_empty() {
                req = req.query(query);
            }
            if let Some(json_body) = body {
                req = req.json(json_body);
            }

            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        if permit.is_some() {
                            self.gmail_quota.accepted();
                        }
                        return Ok(resp);
                    }
                    let retry_after = retry_after_header(&resp);
                    let err_body = resp.text().await.unwrap_or_default();
                    drop(permit);
                    if status == reqwest::StatusCode::UNAUTHORIZED
                        && !auth_refreshed
                        && self.auth.invalidate_access_token(&token).await
                    {
                        auth_refreshed = true;
                        token = self
                            .auth
                            .access_token_at(&self.endpoints.oauth_token)
                            .await?;
                        continue;
                    }
                    let retry_after = retry_after.as_deref();
                    let err = Error::from_response(status, retry_after, &err_body);
                    let Some(delay) =
                        self.plan_retry(api, status, retry_after, &err, attempt, max_attempts)
                    else {
                        return Err(err);
                    };
                    sent_error = Some(err);
                    tokio::time::sleep(delay).await;
                    attempt += 1;
                }
                Err(err) => {
                    drop(permit);
                    if is_retryable_reqwest_error(&err) && attempt + 1 < max_attempts {
                        sent_error = Some(Error::Io(std::io::Error::other(err)));
                        tokio::time::sleep(backoff_duration(attempt)).await;
                        attempt += 1;
                        continue;
                    }
                    return Err(Error::Io(std::io::Error::other(err)));
                }
            }
        }
    }

    pub async fn get_json(&self, api: Api, path: &str, query: &[(&str, String)]) -> Result<Value> {
        self.send_json(Method::GET, api, path, query, None).await
    }

    pub async fn send_json(
        &self,
        method: Method,
        api: Api,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<Value> {
        let resp = self
            .execute_request(method, api, path, query, body, Some(JSON_REQUEST_TIMEOUT))
            .await?;
        parse_json_response(resp).await
    }

    pub async fn get_text(&self, api: Api, path: &str, query: &[(&str, String)]) -> Result<String> {
        let resp = self
            .execute_request(
                Method::GET,
                api,
                path,
                query,
                None,
                Some(JSON_REQUEST_TIMEOUT),
            )
            .await?;
        resp.text()
            .await
            .map_err(|e| Error::Io(std::io::Error::other(e)))
    }

    pub async fn download(
        &self,
        api: Api,
        path: &str,
        query: &[(&str, String)],
        dest: &mut File,
        on_chunk: &mut (dyn FnMut(&[u8]) + Send),
    ) -> Result<u64> {
        let resp = self
            .execute_request(Method::GET, api, path, query, None, None)
            .await?;
        let mut file = dest.try_clone()?;
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let writer_handle = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            while let Some(chunk) = rx.blocking_recv() {
                file.write_all(AsRef::<[u8]>::as_ref(&chunk))?;
            }
            file.flush()?;
            Ok(())
        });

        let mut stream = resp.bytes_stream();
        let mut total: u64 = 0;
        let mut stream_err: Option<Error> = None;
        while let Some(chunk_res) = stream.next().await {
            match chunk_res {
                Ok(chunk) => {
                    on_chunk(&chunk);
                    total += chunk.len() as u64;
                    if tx.send(chunk).await.is_err() {
                        break;
                    }
                }
                Err(e) => {
                    stream_err = Some(Error::Io(std::io::Error::other(e)));
                    break;
                }
            }
        }
        drop(tx);

        let write_res = writer_handle.await.map_err(|e| {
            Error::Io(std::io::Error::other(format!(
                "Download writer task failed: {e}"
            )))
        })?;

        if let Some(err) = stream_err {
            return Err(err);
        }
        write_res?;
        Ok(total)
    }

    pub async fn upload_related(
        &self,
        api: Api,
        path: &str,
        query: &[(&str, String)],
        metadata: &Value,
        media_content_type: &str,
        media_bytes: &[u8],
    ) -> Result<Value> {
        let url = self.endpoints.checked_url(api, path)?;
        let mut token = self
            .auth
            .access_token_at(&self.endpoints.oauth_token)
            .await?;

        let mut effective_query: Vec<(&str, String)> = query.to_vec();
        if !effective_query.iter().any(|(k, _)| *k == "uploadType") {
            effective_query.push(("uploadType", "multipart".to_string()));
        }

        let boundary = format!("gwmcp-related-{}", random_hex(16));
        let meta_json = serde_json::to_string(metadata)
            .map_err(|e| Error::User(format!("Failed to serialize upload metadata: {e}")))?;

        let mut body = Vec::with_capacity(256 + meta_json.len() + media_bytes.len());
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(b"Content-Type: application/json; charset=UTF-8\r\n\r\n");
        body.extend_from_slice(meta_json.as_bytes());
        body.extend_from_slice(b"\r\n");
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(format!("Content-Type: {media_content_type}\r\n\r\n").as_bytes());
        body.extend_from_slice(media_bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        // Uploads use POST and must never be retried on 408/429/5xx, except a single
        // retry after refreshing an expired access token on HTTP 401.
        let mut auth_refreshed = false;
        loop {
            let _permit = self.acquire_quota(&Method::POST, api, path, query).await?;
            let resp = self
                .http
                .post(&url)
                .timeout(self.upload_timeout)
                .bearer_auth(&token)
                .query(&effective_query)
                .header(
                    reqwest::header::CONTENT_TYPE,
                    format!("multipart/related; boundary={boundary}"),
                )
                .body(body.clone())
                .send()
                .await
                .map_err(|e| Error::Io(std::io::Error::other(e)))?;

            let status = resp.status();
            if status.is_success() {
                return parse_json_response(resp).await;
            }
            let retry_after = retry_after_header(&resp);
            let err_body = resp.text().await.unwrap_or_default();
            if status == reqwest::StatusCode::UNAUTHORIZED
                && !auth_refreshed
                && self.auth.invalidate_access_token(&token).await
            {
                auth_refreshed = true;
                token = self
                    .auth
                    .access_token_at(&self.endpoints.oauth_token)
                    .await?;
                continue;
            }
            return Err(Error::from_response(
                status,
                retry_after.as_deref(),
                &err_body,
            ));
        }
    }
}

async fn parse_json_response(resp: reqwest::Response) -> Result<Value> {
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| Error::Io(std::io::Error::other(e)))?;
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&text).map_err(|e| Error::Api {
        status: status.as_u16(),
        message: format!("Invalid JSON response: {e}"),
    })
}

pub(crate) fn retry_after_header(resp: &reqwest::Response) -> Option<String> {
    resp.headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

fn is_retryable_method(method: &Method) -> bool {
    matches!(
        *method,
        Method::GET | Method::HEAD | Method::PUT | Method::DELETE
    )
}

pub(crate) fn is_retryable_status(status: reqwest::StatusCode) -> bool {
    let code = status.as_u16();
    code == 408 || code == 429 || status.is_server_error()
}

pub(crate) fn is_retryable_reqwest_error(err: &reqwest::Error) -> bool {
    err.is_connect() || err.is_timeout() || err.is_request()
}

/// Delay before retrying a retryable response. An integer `Retry-After` (seconds) wins, capped at
/// 10 s. Google does not send HTTP dates, so other values are ignored. Without a usable header a
/// 429 waits 500 ms * 2^attempt plus jitter; any other status uses [`backoff_duration`].
pub(crate) fn retry_delay(
    status: reqwest::StatusCode,
    retry_after: Option<&str>,
    attempt: usize,
) -> Duration {
    if let Some(secs) = retry_after.and_then(|v| v.trim().parse::<u64>().ok()) {
        return Duration::from_secs(secs.min(10));
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        let base_ms = 500u64.saturating_mul(1u64 << attempt.min(5));
        return Duration::from_millis(base_ms.saturating_add(jitter_ms(base_ms / 2)));
    }
    backoff_duration(attempt)
}

pub(crate) fn backoff_duration(attempt: usize) -> Duration {
    let shift = (attempt as u32).min(10);
    let base_ms = 100u64.saturating_mul(1u64 << shift);
    let jitter = jitter_ms(base_ms / 2);
    Duration::from_millis(base_ms.saturating_add(jitter))
}

fn jitter_ms(max_exclusive: u64) -> u64 {
    if max_exclusive == 0 {
        return 0;
    }
    let mut buf = [0u8; 8];
    if getrandom::getrandom(&mut buf).is_ok() {
        u64::from_le_bytes(buf) % max_exclusive
    } else {
        0
    }
}

fn random_hex(num_bytes: usize) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut buf = vec![0u8; num_bytes];
    if getrandom::getrandom(&mut buf).is_err() {
        return "0".repeat(num_bytes * 2);
    }
    let mut out = String::with_capacity(num_bytes * 2);
    for b in buf {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub(crate) fn extract_api_error_message(status: reqwest::StatusCode, body: &str) -> String {
    if let Ok(val) = serde_json::from_str::<Value>(body) {
        if let Some(msg) = val
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            return msg.to_string();
        }
        if let Some(desc) = val
            .get("error_description")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            return desc.to_string();
        }
        if let Some(err_str) = val
            .get("error")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            return err_str.to_string();
        }
        if let Some(msg) = val
            .get("message")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            return msg.to_string();
        }
    }
    let trimmed = body.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    status
        .canonical_reason()
        .unwrap_or("HTTP error")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{Read, Seek, SeekFrom};
    use tempfile::NamedTempFile;
    use wiremock::matchers::{body_string_contains, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn test_client(server: &MockServer) -> GoogleClient {
        let auth = Arc::new(Auth::static_token("test-access-token"));
        GoogleClient::new(auth, Endpoints::mock(&server.uri()))
    }

    #[test]
    fn endpoints_google_and_mock_urls() {
        let g = Endpoints::google();
        assert_eq!(g.oauth_token, "https://oauth2.googleapis.com/token");
        assert_eq!(g.gmail, "https://gmail.googleapis.com/gmail/v1");
        assert_eq!(
            g.gmail_upload,
            "https://gmail.googleapis.com/upload/gmail/v1"
        );
        assert_eq!(g.calendar, "https://www.googleapis.com/calendar/v3");
        assert_eq!(g.drive, "https://www.googleapis.com/drive/v3");
        assert_eq!(g.docs, "https://docs.googleapis.com/v1");
        assert_eq!(g.sheets, "https://sheets.googleapis.com/v4");

        let m = Endpoints::mock("http://127.0.0.1:8080/");
        assert_eq!(m.oauth_token, "http://127.0.0.1:8080/oauth/token");
        assert_eq!(
            m.url(Api::Docs, "/documents/123"),
            "http://127.0.0.1:8080/docs/v1/documents/123"
        );
        assert_eq!(
            m.url(Api::GmailUpload, "users/me/drafts"),
            "http://127.0.0.1:8080/upload/gmail/v1/users/me/drafts"
        );
    }

    #[test]
    fn redirects_only_to_google_https_or_same_origin() {
        let u = |s: &str| reqwest::Url::parse(s).unwrap();
        let first = u("https://www.googleapis.com/drive/v3/files/x?alt=media");
        assert!(redirect_allowed(
            &first,
            &u("https://doc-0s.googleusercontent.com/a"),
            1
        ));
        assert!(redirect_allowed(
            &first,
            &u("https://www.googleapis.com/other"),
            1
        ));
        assert!(!redirect_allowed(
            &first,
            &u("http://www.googleapis.com/other"),
            1
        ));
        assert!(!redirect_allowed(
            &first,
            &u("https://evil.example/steal"),
            1
        ));
        assert!(!redirect_allowed(
            &first,
            &u("https://googleapis.com.evil.example/"),
            1
        ));
        assert!(!redirect_allowed(&first, &u("https://notgoogle.com/"), 1));
        assert!(!redirect_allowed(
            &first,
            &u("https://www.googleapis.com/x"),
            MAX_REDIRECTS
        ));
        let mock = u("http://127.0.0.1:4000/drive/v3/files");
        assert!(redirect_allowed(
            &mock,
            &u("http://127.0.0.1:4000/other"),
            1
        ));
        assert!(!redirect_allowed(
            &mock,
            &u("http://127.0.0.1:4001/other"),
            1
        ));
        assert!(!redirect_allowed(
            &mock,
            &u("http://169.254.169.254/latest"),
            1
        ));
    }

    #[test]
    fn checked_url_rejects_dot_segments() {
        let g = Endpoints::google();
        assert!(g.checked_url(Api::Drive, "files/abc/permissions").is_ok());
        assert!(g.checked_url(Api::Drive, "files/a.b/x").is_ok());
        assert!(g.checked_url(Api::Drive, "files/.../x").is_ok());
        for bad in [
            "files/../permissions",
            "files/./x",
            "files/%2E%2E/x",
            "files/.%2e",
            "files/%2e",
        ] {
            assert!(g.checked_url(Api::Drive, bad).is_err(), "{bad}");
        }
        assert!(g
            .checked_url(Api::Drive, &format!("files/{}/x", crate::util::seg("..")))
            .is_err());
    }

    #[tokio::test]
    async fn get_json_with_repeated_query_params_and_bearer_auth() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/gmail/v1/users/me/messages/msg-1"))
            .and(header("authorization", "Bearer test-access-token"))
            .and(query_param("format", "metadata"))
            .and(query_param("metadataHeaders", "Message-Id"))
            .and(query_param("metadataHeaders", "Subject"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "msg-1",
                "threadId": "thr-1"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let client = test_client(&server);
        let query = [
            ("format", "metadata".to_string()),
            ("metadataHeaders", "Message-Id".to_string()),
            ("metadataHeaders", "Subject".to_string()),
        ];
        let val = client
            .get_json(Api::Gmail, "users/me/messages/msg-1", &query)
            .await
            .expect("get_json succeeds");
        assert_eq!(val["id"], "msg-1");
        assert_eq!(val["threadId"], "thr-1");
    }

    #[test]
    fn retry_delay_honors_retry_after_seconds_with_cap() {
        let too_many = reqwest::StatusCode::TOO_MANY_REQUESTS;
        assert_eq!(retry_delay(too_many, Some("3"), 0), Duration::from_secs(3));
        assert_eq!(
            retry_delay(too_many, Some("120"), 0),
            Duration::from_secs(10)
        );
    }

    #[test]
    fn retry_delay_429_without_usable_header_backs_off_exponentially() {
        let too_many = reqwest::StatusCode::TOO_MANY_REQUESTS;
        let d = retry_delay(too_many, Some("abc"), 0);
        assert!(d >= Duration::from_millis(500) && d <= Duration::from_millis(750));
    }

    #[test]
    fn retry_delay_other_status_uses_plain_backoff() {
        let unavailable = reqwest::StatusCode::SERVICE_UNAVAILABLE;
        let d = retry_delay(unavailable, None, 0);
        assert!(d >= Duration::from_millis(100) && d <= Duration::from_millis(150));
    }

    #[tokio::test]
    async fn get_json_retries_on_503_and_429_up_to_3_attempts() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/drive/v3/files/f1"))
            .respond_with(ResponseTemplate::new(503).set_body_string("unavailable"))
            .up_to_n_times(2)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/drive/v3/files/f1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "f1" })))
            .expect(1)
            .mount(&server)
            .await;

        let client = test_client(&server);
        let val = client
            .get_json(Api::Drive, "files/f1", &[])
            .await
            .expect("retries recover on 3rd attempt");
        assert_eq!(val["id"], "f1");
    }

    #[tokio::test]
    async fn get_json_stops_after_3_attempts_and_maps_api_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/drive/v3/files/f2"))
            .respond_with(ResponseTemplate::new(429).set_body_json(json!({
                "error": { "code": 429, "message": "Rate Limit Exceeded" }
            })))
            .expect(3)
            .mount(&server)
            .await;

        let client = test_client(&server);
        let err = client
            .get_json(Api::Drive, "files/f2", &[])
            .await
            .expect_err("429 exhausts 3 attempts");
        assert!(matches!(err, Error::RateLimited { .. }), "{err:?}");
        assert!(err.to_string().contains("Rate Limit Exceeded"), "{err}");
    }

    #[tokio::test]
    async fn post_and_patch_are_never_retried() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/docs/v1/documents/d1:batchUpdate"))
            .respond_with(ResponseTemplate::new(503).set_body_json(json!({
                "error": { "code": 503, "message": "Backend Error" }
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PATCH"))
            .and(path("/calendar/v3/calendars/primary/events/e1"))
            .respond_with(ResponseTemplate::new(500).set_body_json(json!({
                "error": { "code": 500, "message": "Internal Error" }
            })))
            .expect(1)
            .mount(&server)
            .await;

        let client = test_client(&server);
        let body = json!({ "requests": [] });

        let post_err = client
            .send_json(
                Method::POST,
                Api::Docs,
                "documents/d1:batchUpdate",
                &[],
                Some(&body),
            )
            .await
            .expect_err("POST fails without retry");
        assert_eq!(post_err.code(), Some(503));

        let patch_err = client
            .send_json(
                Method::PATCH,
                Api::Calendar,
                "calendars/primary/events/e1",
                &[],
                Some(&body),
            )
            .await
            .expect_err("PATCH fails without retry");
        assert_eq!(patch_err.code(), Some(500));
    }

    #[tokio::test]
    async fn delete_204_empty_body_returns_null_and_retries_put() {
        let server = MockServer::start().await;
        Mock::given(method("DELETE"))
            .and(path("/calendar/v3/calendars/primary/events/e1"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/sheets/v4/spreadsheets/s1/values/A1"))
            .respond_with(ResponseTemplate::new(408))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/sheets/v4/spreadsheets/s1/values/A1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "updatedCells": 1 })))
            .expect(1)
            .mount(&server)
            .await;

        let client = test_client(&server);
        let deleted = client
            .send_json(
                Method::DELETE,
                Api::Calendar,
                "calendars/primary/events/e1",
                &[],
                None,
            )
            .await
            .expect("204 DELETE returns Ok(Null)");
        assert_eq!(deleted, Value::Null);

        let put_res = client
            .send_json(
                Method::PUT,
                Api::Sheets,
                "spreadsheets/s1/values/A1",
                &[],
                Some(&json!({ "values": [["x"]] })),
            )
            .await
            .expect("PUT retries on 408");
        assert_eq!(put_res["updatedCells"], 1);
    }

    #[tokio::test]
    async fn get_text_and_404_mapping() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/drive/v3/files/doc-1/export"))
            .and(query_param("mimeType", "text/markdown"))
            .respond_with(ResponseTemplate::new(200).set_body_string("# Hello\nWorld"))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/drive/v3/files/missing/export"))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({
                "error": { "code": 404, "message": "File not found: missing." }
            })))
            .expect(1)
            .mount(&server)
            .await;

        let client = test_client(&server);
        let text = client
            .get_text(
                Api::Drive,
                "files/doc-1/export",
                &[("mimeType", "text/markdown".to_string())],
            )
            .await
            .expect("get_text succeeds");
        assert_eq!(text, "# Hello\nWorld");

        let err = client
            .get_text(Api::Drive, "files/missing/export", &[])
            .await
            .expect_err("404 maps to Error::Api");
        assert_eq!(err.code(), Some(404));
        assert!(
            matches!(err, Error::Api { status: 404, ref message } if message == "File not found: missing.")
        );
    }

    #[tokio::test]
    async fn download_streams_to_file_and_callback() {
        let server = MockServer::start().await;
        let payload = "Hello, streaming world!\nLine 2.\n";
        Mock::given(method("GET"))
            .and(path("/drive/v3/files/f-dl"))
            .and(query_param("alt", "media"))
            .respond_with(ResponseTemplate::new(200).set_body_string(payload))
            .expect(1)
            .mount(&server)
            .await;

        let client = test_client(&server);
        let mut tmp = NamedTempFile::new().expect("create temp file");
        let mut captured = Vec::new();
        let written = client
            .download(
                Api::Drive,
                "files/f-dl",
                &[("alt", "media".to_string())],
                tmp.as_file_mut(),
                &mut |chunk| captured.extend_from_slice(chunk),
            )
            .await
            .expect("download succeeds");

        assert_eq!(written, payload.len() as u64);
        assert_eq!(captured, payload.as_bytes());

        tmp.as_file_mut().seek(SeekFrom::Start(0)).expect("seek");
        let mut on_disk = String::new();
        tmp.as_file_mut()
            .read_to_string(&mut on_disk)
            .expect("read back");
        assert_eq!(on_disk, payload);
    }

    #[tokio::test]
    async fn upload_related_sends_multipart_related_and_never_retries() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/upload/gmail/v1/users/me/drafts"))
            .and(query_param("uploadType", "multipart"))
            .and(header("authorization", "Bearer test-access-token"))
            .and(body_string_contains(
                "Content-Type: application/json; charset=UTF-8",
            ))
            .and(body_string_contains("Content-Type: message/rfc822"))
            .and(body_string_contains("Subject: Hello"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "draft-1",
                "message": { "id": "msg-9", "threadId": "thr-9" }
            })))
            .expect(1)
            .mount(&server)
            .await;

        let client = test_client(&server);
        let metadata = json!({ "message": { "threadId": "thr-9" } });
        let raw_mime = b"To: user@example.com\r\nSubject: Hello\r\n\r\nBody";
        let resp = client
            .upload_related(
                Api::GmailUpload,
                "users/me/drafts",
                &[],
                &metadata,
                "message/rfc822",
                raw_mime,
            )
            .await
            .expect("upload_related succeeds");

        assert_eq!(resp["id"], "draft-1");
        assert_eq!(resp["message"]["id"], "msg-9");
    }

    #[tokio::test]
    async fn send_json_and_upload_related_refresh_and_retry_once_on_401() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "expired-tok",
                "expires_in": 3600
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "fresh-tok",
                "expires_in": 3600
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/drive/v3/files/f-401"))
            .and(header("authorization", "Bearer expired-tok"))
            .respond_with(ResponseTemplate::new(401).set_body_json(json!({
                "error": { "code": 401, "message": "Invalid Credentials" }
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/drive/v3/files/f-401"))
            .and(header("authorization", "Bearer fresh-tok"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "f-401" })))
            .expect(1)
            .mount(&server)
            .await;

        let endpoints = Endpoints::mock(&server.uri());
        let auth = Arc::new(Auth::from_refresh_credentials(
            "cid",
            "csec",
            "rt-401",
            endpoints.oauth_token.clone(),
        ));
        let client = GoogleClient::new(auth, endpoints);

        let val = client
            .get_json(Api::Drive, "files/f-401", &[])
            .await
            .expect("401 triggers refresh and retry");
        assert_eq!(val["id"], "f-401");

        // Now test upload_related 401 retry once with a second refresh.
        let server2 = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "old-up-tok",
                "expires_in": 3600
            })))
            .up_to_n_times(1)
            .mount(&server2)
            .await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "new-up-tok",
                "expires_in": 3600
            })))
            .expect(1)
            .mount(&server2)
            .await;
        Mock::given(method("POST"))
            .and(path("/upload/gmail/v1/users/me/drafts"))
            .and(header("authorization", "Bearer old-up-tok"))
            .respond_with(ResponseTemplate::new(401).set_body_json(json!({
                "error": { "code": 401, "message": "Expired" }
            })))
            .expect(1)
            .mount(&server2)
            .await;
        Mock::given(method("POST"))
            .and(path("/upload/gmail/v1/users/me/drafts"))
            .and(header("authorization", "Bearer new-up-tok"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "draft-401" })))
            .expect(1)
            .mount(&server2)
            .await;

        let endpoints2 = Endpoints::mock(&server2.uri());
        let auth2 = Arc::new(Auth::from_refresh_credentials(
            "cid",
            "csec",
            "rt-up",
            endpoints2.oauth_token.clone(),
        ));
        let client2 = GoogleClient::new(auth2, endpoints2);
        let up = client2
            .upload_related(
                Api::GmailUpload,
                "users/me/drafts",
                &[],
                &json!({}),
                "message/rfc822",
                b"Subject: Hi\r\n\r\nBody",
            )
            .await
            .expect("upload_related retries once after 401 refresh");
        assert_eq!(up["id"], "draft-401");
    }

    #[tokio::test]
    async fn upload_related_uses_300s_upload_timeout_instead_of_json_timeout() {
        assert_eq!(UPLOAD_REQUEST_TIMEOUT, Duration::from_secs(300));
        assert!(UPLOAD_REQUEST_TIMEOUT > JSON_REQUEST_TIMEOUT);

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/upload/gmail/v1/users/me/drafts"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "id": "draft-slow" }))
                    .set_delay(Duration::from_millis(150)),
            )
            .mount(&server)
            .await;

        let default_client = test_client(&server);
        assert_eq!(default_client.upload_timeout, Duration::from_secs(300));

        let err = default_client
            .clone()
            .with_upload_timeout(Duration::from_millis(40))
            .upload_related(
                Api::GmailUpload,
                "users/me/drafts",
                &[],
                &json!({}),
                "message/rfc822",
                b"Subject: Slow\r\n\r\nBody",
            )
            .await
            .expect_err("short upload timeout should abort slow upload");
        assert!(matches!(err, Error::Io(_)));

        let resp = default_client
            .with_upload_timeout(Duration::from_millis(500))
            .upload_related(
                Api::GmailUpload,
                "users/me/drafts",
                &[],
                &json!({}),
                "message/rfc822",
                b"Subject: Slow\r\n\r\nBody",
            )
            .await
            .expect("sufficient upload timeout succeeds");
        assert_eq!(resp["id"], "draft-slow");
    }
}
