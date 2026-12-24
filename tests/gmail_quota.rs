//! Regression tests against a mock that enforces Google's published Gmail
//! quota (6,000 units per minute) and answers like the real API.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::future::join_all;
use gworkspace_codemode::auth::Ctx;
use gworkspace_codemode::callctx::with_notices;
use gworkspace_codemode::catalog;
use gworkspace_codemode::google::Endpoints;
use gworkspace_codemode::tools;
use gworkspace_codemode::toolset::Toolset;
use serde_json::{json, Value};
use wiremock::matchers::{any, method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const DELAY: Duration = Duration::from_millis(100);

#[derive(Default)]
struct Usage {
    units: u32,
    arrivals: Vec<Instant>,
}

#[derive(Clone)]
struct Gmail {
    limit: u32,
    usage: Arc<Mutex<Usage>>,
}

fn rejection(status: u16, reason: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({ "error": {
        "code": status,
        "message": format!("Google says {reason}"),
        "errors": [{ "domain": "usageLimits", "reason": reason }],
    }}))
}

impl Respond for Gmail {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let query = |key: &str| {
            req.url
                .query_pairs()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.into_owned())
        };
        let collection = req.url.path().rsplit('/').next().unwrap().to_string();
        let is_list = matches!(collection.as_str(), "messages" | "drafts");
        let cost = match query("format").as_deref() {
            _ if is_list => 5,
            Some("metadata" | "minimal") => 20,
            _ => 60,
        };
        let mut usage = self.usage.lock().unwrap();
        usage.arrivals.push(Instant::now());
        if usage.units + cost > self.limit {
            return rejection(403, "userRateLimitExceeded").set_delay(DELAY);
        }
        usage.units += cost;
        let message = json!({ "id": collection, "threadId": "t", "labelIds": ["INBOX"] });
        let body = if is_list {
            let n: usize = query("maxResults").unwrap().parse().unwrap();
            let ids: Vec<Value> = (0..n).map(|i| json!({ "id": format!("x{i}") })).collect();
            json!({ collection: ids, "resultSizeEstimate": n })
        } else if req.url.path().contains("/drafts/") {
            json!({ "id": collection, "message": message })
        } else {
            message
        };
        ResponseTemplate::new(200)
            .set_body_json(body)
            .set_delay(DELAY)
    }
}

async fn gmail(limit: u32) -> (MockServer, Ctx, Arc<Mutex<Usage>>) {
    let server = MockServer::start().await;
    let usage = Arc::new(Mutex::new(Usage::default()));
    Mock::given(any())
        .respond_with(Gmail {
            limit,
            usage: Arc::clone(&usage),
        })
        .mount(&server)
        .await;
    let ctx = Ctx::with_token(Endpoints::mock(&server.uri()), "tok");
    (server, ctx, usage)
}

#[tokio::test]
async fn bursts_stay_in_budget_and_say_what_is_missing() {
    let (_server, ctx, usage) = gmail(6_000).await;
    let started = Instant::now();
    let mut fetched = Vec::new();
    for _ in 0..3 {
        let (out, notices) = with_notices(tools::dispatch(
            &ctx,
            "listMessages",
            json!({ "maxResults": 100 }),
        ))
        .await;
        let out: Value = serde_json::from_str(&out.unwrap()).unwrap();
        let got = out["messages"].as_array().unwrap().len();
        let missing = out["incomplete"]["failedCount"].as_u64().unwrap_or(0) as usize;
        assert_eq!(got + missing, 100);
        assert_eq!(notices.len(), usize::from(missing > 0), "{notices:?}");
        if missing > 0 {
            assert_eq!(
                out.as_object().unwrap().keys().next().unwrap(),
                "incomplete"
            );
            let ids = out["incomplete"]["failedIds"].as_array().unwrap();
            assert_eq!(ids.len(), missing);
            let reason = out["incomplete"]["reason"].as_str().unwrap();
            assert!(reason.starts_with("[RATE_LIMITED]"), "{reason}");
            assert!(out["incomplete"]["retryAfterSeconds"].as_u64().unwrap() > 0);
        }
        fetched.push(got);
    }
    assert_eq!(fetched[..2], [100, 100]);
    assert!(fetched[2] > 0 && fetched[2] < 100, "{fetched:?}");
    assert!(started.elapsed() < Duration::from_secs(30));

    let err = tools::dispatch(&ctx, "triageInbox", json!({ "maxResults": 50 }))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.starts_with("[RATE_LIMITED]"), "{err}");

    let usage = usage.lock().unwrap();
    assert!(usage.units <= 5_000, "{}", usage.units);
    // Each request holds its slot for DELAY, so arrivals inside a shorter
    // span were simultaneous.
    let peak = usage
        .arrivals
        .iter()
        .map(|start| {
            let end = *start + DELAY / 2;
            let inside = |at: &&Instant| *at >= start && **at < end;
            usage.arrivals.iter().filter(inside).count()
        })
        .max()
        .unwrap();
    assert!(peak <= 8, "{peak} simultaneous requests");
}

#[tokio::test]
async fn google_rejections_give_partial_results_without_a_retry_storm() {
    // Another process has used most of the shared quota.
    let (_server, ctx, usage) = gmail(505).await;
    for tool in ["listMessages", "listDrafts"] {
        usage.lock().unwrap().units = 0;
        let ctx = if tool == "listMessages" {
            &ctx
        } else {
            &Ctx::with_token(ctx.endpoints.clone(), "tok")
        };
        let before = usage.lock().unwrap().arrivals.len();
        let out = tools::dispatch(ctx, tool, json!({ "maxResults": 100 }))
            .await
            .unwrap();
        let out: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(out["incomplete"]["failedCount"], 75, "{tool}");
        let sent = usage.lock().unwrap().arrivals.len() - before;
        assert!(sent <= 26 + 3 * 8, "{tool}: {sent} requests");
    }
}

#[tokio::test]
async fn triage_never_reports_an_empty_success_when_every_fetch_fails() {
    let (_server, ctx, _) = gmail(5).await;
    let err = tools::dispatch(&ctx, "triageInbox", json!({}))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.starts_with("[RATE_LIMITED]"), "{err}");
    assert!(err.contains("Google says userRateLimitExceeded") || err.contains("not sent"));
}

#[tokio::test]
async fn triage_without_excerpts_uses_metadata() {
    let (_server, ctx, usage) = gmail(6_000).await;
    let args = json!({ "maxResults": 50, "bodyExcerptLength": 0 });
    tools::dispatch(&ctx, "triageInbox", args).await.unwrap();
    assert_eq!(usage.lock().unwrap().units, 5 + 50 * 20);
}

#[tokio::test]
async fn policy_denials_and_writes_are_not_retried() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(rejection(403, "domainPolicy"))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/gmail/v1/users/me/messages/send"))
        .respond_with(rejection(403, "userRateLimitExceeded"))
        .expect(1)
        .mount(&server)
        .await;
    let ctx = Ctx::with_token(Endpoints::mock(&server.uri()), "tok");
    let err = tools::dispatch(&ctx, "listLabels", json!({}))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("Permission denied"), "{err}");
    let mail = json!({ "to": "a@b.co", "subject": "s", "body": "b" });
    let err = tools::dispatch(&ctx, "sendEmail", mail)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("[RATE_LIMITED]"), "{err}");
    assert!(err.contains("was not executed"), "{err}");
}

/// A plausible value for a schema, enough to get past argument validation.
fn sample(name: &str, schema: &Value) -> Value {
    if let Some(first) = schema["enum"].as_array().and_then(|v| v.first()) {
        return first.clone();
    }
    match schema["type"].as_str() {
        Some("integer" | "number") => {
            let min = schema["minimum"].as_i64().unwrap_or(1).max(1);
            json!(if name.starts_with("end") {
                min + 5
            } else {
                min
            })
        }
        Some("boolean") => json!(true),
        Some("array") => json!([sample(name, &schema["items"])]),
        Some("object") => {
            let required = schema["required"].as_array().cloned().unwrap_or_default();
            let fields = required.iter().filter_map(Value::as_str);
            Value::Object(
                fields
                    .map(|f| (f.to_string(), sample(f, &schema["properties"][f])))
                    .collect(),
            )
        }
        _ => {
            let lower = name.to_ascii_lowercase();
            json!(if lower.contains("range") || lower.contains("cell") {
                "Sheet1!A1:B2"
            } else if lower.contains("email") || lower == "to" {
                "a@b.co"
            } else if lower.contains("url") {
                "https://example.com/a.png"
            } else if lower.contains("date") || lower.contains("time") || lower == "start" {
                "2026-05-07"
            } else {
                "abc123"
            })
        }
    }
}

#[tokio::test]
async fn no_tool_relabels_a_quota_rejection_as_a_permission_problem() {
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(rejection(403, "userRateLimitExceeded"))
        .mount(&server)
        .await;
    let endpoints = Endpoints::mock(&server.uri());
    let calls = tools::NAMES.iter().map(|name| {
        let ctx = Ctx::with_token(endpoints.clone(), "tok");
        async move {
            let found = catalog::search_tools(
                &Toolset::all(),
                json!({ "query": name, "format": "json", "limit": 30 }),
            )
            .unwrap();
            let found: Value = serde_json::from_str(&found).unwrap();
            let tools = found["tools"].as_array().unwrap();
            let tool = tools.iter().find(|t| t["name"] == *name).unwrap();
            let out = tools::dispatch(&ctx, name, sample("", &tool["inputSchema"])).await;
            (*name, out)
        }
    });
    let mut limited = 0;
    let mut other = Vec::new();
    for (name, out) in join_all(calls).await {
        let text = match out {
            Ok(text) => panic!("{name} succeeded without quota: {text}"),
            Err(err) => err.to_string(),
        };
        let lower = text.to_ascii_lowercase();
        assert!(!lower.contains("permission denied"), "{name}: {text}");
        if text.contains("[RATE_LIMITED]") {
            limited += 1;
        } else {
            other.push(format!("{name}: {text}"));
        }
    }
    // The rest reject the sample arguments before any request.
    assert!(limited >= 110, "only {limited} reached Google: {other:#?}");
}

#[tokio::test]
async fn a_sent_request_is_never_reported_as_not_sent() {
    let server = MockServer::start().await;
    // A 503 whose retry cannot get quota: a 20-unit budget fits one 15-unit send.
    Mock::given(any())
        .respond_with(ResponseTemplate::new(503).set_body_string("backend down"))
        .expect(1)
        .mount(&server)
        .await;
    let ctx = Ctx::with_token(Endpoints::mock(&server.uri()), "tok");
    let client = ctx.client().await.unwrap().clone().with_gmail_units(20);
    let last;
    {
        last = client
            .send_json(
                reqwest::Method::PUT,
                gworkspace_codemode::google::Api::Gmail,
                "users/me/drafts/d1",
                &[],
                None,
            )
            .await
            .unwrap_err()
            .to_string();
    }
    assert!(!last.contains("not sent"), "{last}");
}
