//! Safe async bridge for running synchronous sandboxed JavaScript (Boa) on
//! `spawn_blocking` threads without ever calling `Handle::block_on` on the
//! current-thread Tokio runtime.

use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::{self, StreamExt};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use crate::auth::Ctx;
use crate::error::{Error, Result};
use crate::tools;
use crate::toolset::is_read_only;

pub const MAX_SCRIPT_CALLS: usize = 32;
pub const MAX_RESULT_BYTES: usize = 512 * 1024;
pub const SCRIPT_TIMEOUT: Duration = Duration::from_secs(60);
pub const MAX_BATCH_CONCURRENCY: usize = 8;

/// Runtime resource limits for sandboxed scripts (configurable via `GWCM_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptLimits {
    pub max_calls: usize,
    pub timeout: Duration,
    pub max_output_bytes: usize,
}

impl Default for ScriptLimits {
    fn default() -> Self {
        Self {
            max_calls: MAX_SCRIPT_CALLS,
            timeout: SCRIPT_TIMEOUT,
            max_output_bytes: MAX_RESULT_BYTES,
        }
    }
}

fn parse_bounded_usize(
    name: &str,
    raw: Option<&str>,
    default: usize,
    min: usize,
    max: usize,
) -> Result<usize> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(default);
    };
    let val: usize = s.parse().map_err(|_| {
        Error::User(format!(
            "{name}: expected integer in {min}..={max}, got \"{s}\"."
        ))
    })?;
    if !(min..=max).contains(&val) {
        return Err(Error::User(format!(
            "{name}: expected value in {min}..={max}, got {val}."
        )));
    }
    Ok(val)
}

impl ScriptLimits {
    /// Parses `GWCM_MAX_CALLS`, `GWCM_SCRIPT_TIMEOUT_SECS`, and
    /// `GWCM_MAX_OUTPUT_BYTES` from explicit optional values.
    pub fn parse(
        max_calls: Option<&str>,
        timeout_secs: Option<&str>,
        max_output_bytes: Option<&str>,
    ) -> Result<Self> {
        let calls = parse_bounded_usize("GWCM_MAX_CALLS", max_calls, MAX_SCRIPT_CALLS, 1, 100)?;
        let secs = parse_bounded_usize(
            "GWCM_SCRIPT_TIMEOUT_SECS",
            timeout_secs,
            SCRIPT_TIMEOUT.as_secs() as usize,
            1,
            300,
        )?;
        let out_bytes = parse_bounded_usize(
            "GWCM_MAX_OUTPUT_BYTES",
            max_output_bytes,
            MAX_RESULT_BYTES,
            4096,
            2 * 1024 * 1024,
        )?;
        Ok(Self {
            max_calls: calls,
            timeout: Duration::from_secs(secs as u64),
            max_output_bytes: out_bytes,
        })
    }

    /// Reads configurable script limits from environment variables.
    pub fn from_env() -> Result<Self> {
        let max_calls = std::env::var("GWCM_MAX_CALLS").ok();
        let timeout_secs = std::env::var("GWCM_SCRIPT_TIMEOUT_SECS").ok();
        let max_output_bytes = std::env::var("GWCM_MAX_OUTPUT_BYTES").ok();
        Self::parse(
            max_calls.as_deref(),
            timeout_secs.as_deref(),
            max_output_bytes.as_deref(),
        )
    }
}

/// Outcome of a single item executed inside `ScriptBridge::batch`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchItemResult {
    Ok(String),
    Err(String),
}

enum ToolCallReq {
    Single {
        tool: String,
        args: Value,
        reply: oneshot::Sender<Result<String>>,
    },
    Batch {
        calls: Vec<(String, Value)>,
        reply: oneshot::Sender<Result<Vec<BatchItemResult>>>,
    },
}

/// Thread-safe handle passed into blocking script execution to invoke enabled
/// Google Workspace tools on the async runtime.
#[derive(Clone)]
pub struct ScriptBridge {
    tx: mpsc::Sender<ToolCallReq>,
}

impl ScriptBridge {
    /// Invokes a single tool through the async dispatcher and blocks the script
    /// thread until the result arrives.
    pub fn call(&self, name: &str, args: Value) -> Result<String> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .blocking_send(ToolCallReq::Single {
                tool: name.to_string(),
                args,
                reply: reply_tx,
            })
            .map_err(|_| Error::User("Script execution aborted or timed out.".to_string()))?;
        reply_rx
            .blocking_recv()
            .map_err(|_| Error::User("Script execution aborted or timed out.".to_string()))?
    }

    /// Invokes multiple tools concurrently (bounded by `MAX_BATCH_CONCURRENCY`)
    /// after validating every item up front, preserving input order.
    pub fn batch(&self, calls: Vec<(String, Value)>) -> Result<Vec<BatchItemResult>> {
        if calls.is_empty() {
            return Ok(Vec::new());
        }
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .blocking_send(ToolCallReq::Batch {
                calls,
                reply: reply_tx,
            })
            .map_err(|_| Error::User("Script execution aborted or timed out.".to_string()))?;
        reply_rx
            .blocking_recv()
            .map_err(|_| Error::User("Script execution aborted or timed out.".to_string()))?
    }
}

fn validate_call(ctx: &Ctx, read_only_only: bool, tool: &str) -> Result<()> {
    if !tools::NAMES.contains(&tool) {
        return Err(Error::User(format!("Unknown tool: {tool}")));
    }
    if !ctx.toolset.is_enabled(tool) {
        return Err(Error::User(format!(
            "Tool {tool} is disabled by GWCM_TOOLS/GWMCP_TOOLS or GWCM_READ_ONLY/GWMCP_READ_ONLY."
        )));
    }
    if read_only_only && !is_read_only(tool) {
        return Err(Error::User(format!(
            "Tool {tool} is not read-only; use execute instead."
        )));
    }
    Ok(())
}

/// Runs a synchronous script runner on a blocking thread while servicing single
/// and batched tool calls asynchronously with enforced call count, toolset,
/// read-only, and wall-clock timeout guards.
pub async fn run_sandboxed_script(
    ctx: Arc<Ctx>,
    read_only_only: bool,
    runner: impl FnOnce(ScriptBridge) -> Result<String> + Send + 'static,
) -> Result<String> {
    let limits = ctx.limits;
    let (tx, mut rx) = mpsc::channel::<ToolCallReq>(8);
    let bridge = ScriptBridge { tx };
    let handle = tokio::task::spawn_blocking(move || runner(bridge));

    let execution = async move {
        let mut call_count = 0usize;
        while let Some(req) = rx.recv().await {
            match req {
                ToolCallReq::Single { tool, args, reply } => {
                    call_count += 1;
                    let res = if call_count > limits.max_calls {
                        Err(Error::User(format!(
                            "Script exceeded maximum of {} tool calls.",
                            limits.max_calls
                        )))
                    } else if let Err(err) = validate_call(&ctx, read_only_only, &tool) {
                        Err(err)
                    } else {
                        tools::dispatch(&ctx, &tool, args).await
                    };
                    let _ = reply.send(res);
                }
                ToolCallReq::Batch { calls, reply } => {
                    if calls.is_empty() {
                        let _ = reply.send(Ok(Vec::new()));
                        continue;
                    }
                    if call_count + calls.len() > limits.max_calls {
                        let _ = reply.send(Err(Error::User(format!(
                            "Script exceeded maximum of {} tool calls.",
                            limits.max_calls
                        ))));
                        continue;
                    }
                    let mut invalid = None;
                    for (tool, _) in &calls {
                        if let Err(err) = validate_call(&ctx, read_only_only, tool) {
                            invalid = Some(err);
                            break;
                        }
                    }
                    if let Some(err) = invalid {
                        let _ = reply.send(Err(err));
                        continue;
                    }

                    call_count += calls.len();
                    let results: Vec<BatchItemResult> = stream::iter(calls)
                        .map(|(tool, args)| {
                            let ctx = Arc::clone(&ctx);
                            async move {
                                match tools::dispatch(&ctx, &tool, args).await {
                                    Ok(text) => BatchItemResult::Ok(text),
                                    Err(err) => BatchItemResult::Err(err.to_string()),
                                }
                            }
                        })
                        .buffered(MAX_BATCH_CONCURRENCY)
                        .collect()
                        .await;
                    let _ = reply.send(Ok(results));
                }
            }
        }

        handle
            .await
            .map_err(|err| Error::User(format!("Script execution failed: {err}")))?
    };

    let execution = crate::callctx::with_script_timeout(limits.timeout, execution);
    tokio::time::timeout(limits.timeout, execution)
        .await
        .map_err(|_| {
            Error::User(format!(
                "Script timed out after {}s.",
                limits.timeout.as_secs()
            ))
        })?
}

/// Truncates `s` to at most `max_bytes` bytes on a UTF-8 char boundary.
pub fn cap_result_with(mut s: String, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s;
    }
    let suffix = format!("\n... [truncated to {max_bytes} bytes]");
    let budget = max_bytes.saturating_sub(suffix.len());
    let mut cut = budget.min(s.len());
    while cut > 0 && !s.is_char_boundary(cut) {
        cut -= 1;
    }
    s.truncate(cut);
    s.push_str(&suffix);
    s
}

/// Truncates `s` to at most `MAX_RESULT_BYTES` bytes on a UTF-8 char boundary.
pub fn cap_result(s: String) -> String {
    cap_result_with(s, MAX_RESULT_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::google::Endpoints;
    use serde_json::json;

    #[test]
    fn cap_result_preserves_utf8_boundaries() {
        let small = "hello".to_string();
        assert_eq!(cap_result(small.clone()), small);

        // Repeat a 4-byte emoji past MAX_RESULT_BYTES.
        let big = "😀".repeat((MAX_RESULT_BYTES / 4) + 50);
        let capped = cap_result(big);
        assert!(capped.len() <= MAX_RESULT_BYTES);
        assert!(capped.contains("[truncated to"));

        let custom = cap_result_with("abcdefghij".repeat(1000), 4096);
        assert!(custom.len() <= 4096);
    }

    #[test]
    fn script_limits_parse_and_validate_bounds() {
        let defaults = ScriptLimits::parse(None, None, None).unwrap();
        assert_eq!(defaults, ScriptLimits::default());

        let custom = ScriptLimits::parse(Some("50"), Some("120"), Some("65536")).unwrap();
        assert_eq!(custom.max_calls, 50);
        assert_eq!(custom.timeout, Duration::from_secs(120));
        assert_eq!(custom.max_output_bytes, 65536);

        assert!(ScriptLimits::parse(Some("0"), None, None).is_err());
        assert!(ScriptLimits::parse(Some("101"), None, None).is_err());
        assert!(ScriptLimits::parse(None, Some("0"), None).is_err());
        assert!(ScriptLimits::parse(None, Some("301"), None).is_err());
        assert!(ScriptLimits::parse(None, None, Some("100")).is_err());
        assert!(ScriptLimits::parse(None, None, Some("3000000")).is_err());
        assert!(ScriptLimits::parse(Some("abc"), None, None).is_err());
    }

    #[tokio::test]
    async fn bridge_enforces_call_limit_and_read_only_guard() {
        let ctx = Arc::new(Ctx::with_token(
            Endpoints::mock("http://127.0.0.1:1"),
            "test-token",
        ));

        let err = run_sandboxed_script(Arc::clone(&ctx), true, |bridge| {
            bridge.call("sendEmail", json!({}))
        })
        .await
        .unwrap_err();
        assert!(err.to_string().contains("not read-only"));

        let err = run_sandboxed_script(Arc::clone(&ctx), true, |bridge| {
            bridge.call("notARealTool", json!({}))
        })
        .await
        .unwrap_err();
        assert!(err.to_string().contains("Unknown tool"));

        let err = run_sandboxed_script(Arc::clone(&ctx), true, |bridge| {
            let calls = vec![
                ("getMessage".to_string(), json!({})),
                ("sendEmail".to_string(), json!({})),
            ];
            let _ = bridge.batch(calls)?;
            Ok("ok".to_string())
        })
        .await
        .unwrap_err();
        assert!(err.to_string().contains("not read-only"));

        let err = run_sandboxed_script(ctx, true, |bridge| {
            for _ in 0..MAX_SCRIPT_CALLS {
                let _ = bridge.call("getMessage", json!({}));
            }
            bridge.call("getMessage", json!({}))
        })
        .await
        .unwrap_err();
        assert!(err.to_string().contains("maximum of 32 tool calls"));
    }
}
