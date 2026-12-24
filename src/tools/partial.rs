//! Partial results for tools that list IDs and then fetch each item.

use serde::Serialize;
use serde_json::Value;

use crate::callctx;
use crate::error::{Error, Result};

/// Marks an output that lacks some items, and says how to get them.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Incomplete {
    pub reason: String,
    pub failed_count: usize,
    pub failed_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after_seconds: Option<u64>,
}

/// Keeps the fetched items when some fetches failed. Returns the error only
/// when nothing was fetched, so an empty success always means "no items".
pub fn settle(
    tool: &str,
    ids: &[&str],
    results: Vec<Result<Value>>,
) -> Result<(Vec<Value>, Option<Incomplete>)> {
    let mut items = Vec::with_capacity(results.len());
    let mut failed_ids = Vec::new();
    let mut error: Option<Error> = None;
    for (id, result) in ids.iter().zip(results) {
        match result {
            Ok(item) => items.push(item),
            Err(err) => {
                failed_ids.push((*id).to_string());
                // A quota error explains the gap better than any other.
                let better = matches!(err, Error::RateLimited { .. })
                    && !matches!(error, Some(Error::RateLimited { .. }));
                if error.is_none() || better {
                    error = Some(err);
                }
            }
        }
    }
    let Some(error) = error else {
        return Ok((items, None));
    };
    if items.is_empty() {
        return Err(error);
    }
    let reason = error.to_string();
    callctx::notify(format!(
        "INCOMPLETE RESULT: {tool} fetched {} of {} items; the rest are in `incomplete.failedIds`. {reason}",
        items.len(),
        ids.len(),
    ));
    Ok((
        items,
        Some(Incomplete {
            reason,
            failed_count: failed_ids.len(),
            failed_ids,
            retry_after_seconds: error.retry_after_seconds(),
        }),
    ))
}
