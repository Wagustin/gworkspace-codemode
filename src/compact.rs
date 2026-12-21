//! Compact MCP mode (`GWCM_MODE=compact`): exposes `searchTools`, `callTool`,
//! and `runBatch` so clients discover schemas lazily and chain calls in one
//! round-trip.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use regex::Regex;
use serde_json::{json, Value};

use crate::auth::Ctx;
use crate::catalog;
use crate::error::{Error, Result};
use crate::script_bridge::{cap_result, MAX_SCRIPT_CALLS};
use crate::tools;
use crate::toolset::Toolset;

pub const TOOL_NAMES: &[&str] = &["searchTools", "callTool", "runBatch"];

/// Returns the `tools/list` payload for compact mode.
pub fn tools_list(toolset: &Toolset) -> Value {
    let has_write = toolset.has_write_tools();
    let has_destructive = toolset.has_destructive_tools();

    let call_annotations = if has_write {
        json!({
            "readOnlyHint": false,
            "destructiveHint": has_destructive,
            "idempotentHint": false,
            "openWorldHint": true,
        })
    } else {
        json!({
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": true,
        })
    };

    json!({
        "tools": [
            catalog::search_tools_definition(),
            {
                "name": "callTool",
                "description": "Invoke a single enabled Google Workspace tool by name. Use searchTools first to inspect the exact tool name and inputSchema.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "name": {
                            "type": "string",
                            "description": "Exact name of an enabled Google Workspace tool."
                        },
                        "arguments": {
                            "type": "object",
                            "description": "Tool arguments matching the tool's inputSchema.",
                            "default": {}
                        }
                    },
                    "required": ["name"],
                    "additionalProperties": false
                },
                "annotations": call_annotations.clone()
            },
            {
                "name": "runBatch",
                "description": "Execute up to 32 enabled Google Workspace tool calls sequentially in one round-trip. Supports {{prev}}, {{stepId}}, and JSON dot-path templates like {{stepId.field}} or {{stepId.items.0.id}} in arguments, optional regex line filtering (pickLinesMatching), maxChars truncation, onError ('stop'|'continue'), and returnSteps to omit intermediate outputs.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "steps": {
                            "type": "array",
                            "maxItems": MAX_SCRIPT_CALLS,
                            "items": {
                                "type": "object",
                                "properties": {
                                    "id": {
                                        "type": "string",
                                        "description": "Optional identifier for referencing this step in later templates or returnSteps."
                                    },
                                    "tool": {
                                        "type": "string",
                                        "description": "Exact name of an enabled Google Workspace tool."
                                    },
                                    "arguments": {
                                        "type": "object",
                                        "description": "Tool arguments; string values may contain {{prev}}, {{stepId}}, or {{stepId.path}} templates.",
                                        "default": {}
                                    },
                                    "onError": {
                                        "type": "string",
                                        "enum": ["stop", "continue"],
                                        "default": "stop",
                                        "description": "Whether to stop the batch or continue on tool error."
                                    },
                                    "pickLinesMatching": {
                                        "type": "string",
                                        "description": "Optional regex; keep only output lines matching this pattern."
                                    },
                                    "maxChars": {
                                        "type": "integer",
                                        "minimum": 1,
                                        "description": "Optional maximum characters to keep from this step's output."
                                    }
                                },
                                "required": ["tool"],
                                "additionalProperties": false
                            }
                        },
                        "returnSteps": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Optional list of step IDs (or 0-based step index strings) to include in the returned results."
                        }
                    },
                    "required": ["steps"],
                    "additionalProperties": false
                },
                "annotations": call_annotations
            }
        ]
    })
}

/// Dispatches a compact-mode tool call.
pub async fn dispatch(ctx: &Arc<Ctx>, name: &str, args: Value) -> Result<String> {
    match name {
        "searchTools" => catalog::search_tools(&ctx.toolset, args),
        "callTool" => call_tool(ctx, args).await,
        "runBatch" => run_batch(ctx, args).await,
        _ => Err(Error::User(format!("Unknown tool: {name}"))),
    }
}

fn ensure_enabled(toolset: &Toolset, name: &str) -> Result<()> {
    if !tools::NAMES.contains(&name) {
        return Err(Error::User(format!("Unknown tool: {name}")));
    }
    if !toolset.is_enabled(name) {
        return Err(Error::User(format!(
            "Tool {name} is disabled by GWCM_TOOLS/GWMCP_TOOLS or GWCM_READ_ONLY/GWMCP_READ_ONLY."
        )));
    }
    Ok(())
}

async fn call_tool(ctx: &Ctx, args: Value) -> Result<String> {
    let tool_name = args
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::User("Missing required string parameter: name".to_string()))?;
    ensure_enabled(&ctx.toolset, tool_name)?;

    let tool_args = match args.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(v) if v.is_object() => v.clone(),
        Some(_) => {
            return Err(Error::User(
                "Parameter `arguments` must be a JSON object.".to_string(),
            ));
        }
    };

    let output = tools::dispatch(ctx, tool_name, tool_args).await?;
    Ok(cap_result(output))
}

struct ParsedStep {
    id: String,
    index: usize,
    tool: String,
    arguments: Value,
    stop_on_error: bool,
    filter: Option<Regex>,
    max_chars: Option<usize>,
}

struct StepOutput {
    raw: String,
    parsed_json: Option<Value>,
}

fn json_path_lookup<'a>(mut current: &'a Value, path: &str) -> Option<&'a Value> {
    for segment in path.split('.') {
        if segment.is_empty() {
            return None;
        }
        current = match current {
            Value::Object(map) => map.get(segment)?,
            Value::Array(arr) => {
                let idx: usize = segment.parse().ok()?;
                arr.get(idx)?
            }
            _ => return None,
        };
    }
    Some(current)
}

fn value_to_template_str(val: &Value) -> String {
    match val {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn resolve_template(
    token: &str,
    prev: Option<&StepOutput>,
    by_id: &HashMap<String, StepOutput>,
) -> Result<String> {
    let trimmed = token.trim();
    let (target, path) = match trimmed.split_once('.') {
        Some((head, tail)) => (head, Some(tail)),
        None => (trimmed, None),
    };

    let output = if target == "prev" {
        prev.ok_or_else(|| {
            Error::User("Template `{{prev}}` used before any previous step succeeded.".to_string())
        })?
    } else {
        by_id
            .get(target)
            .ok_or_else(|| Error::User(format!("Template references unknown step `{target}`.")))?
    };

    match path {
        None => Ok(output.raw.clone()),
        Some(p) => {
            let root = output.parsed_json.as_ref().ok_or_else(|| {
                Error::User(format!(
                    "Template `{{{{{trimmed}}}}}` requires step `{target}` output to be valid JSON."
                ))
            })?;
            let found = json_path_lookup(root, p).ok_or_else(|| {
                Error::User(format!(
                    "Template path `{p}` not found in step `{target}` JSON output."
                ))
            })?;
            Ok(value_to_template_str(found))
        }
    }
}

fn substitute_value(
    value: &Value,
    template_re: &Regex,
    prev: Option<&StepOutput>,
    by_id: &HashMap<String, StepOutput>,
) -> Result<Value> {
    match value {
        Value::String(s) => {
            if !s.contains("{{") {
                return Ok(Value::String(s.clone()));
            }
            let mut result = String::with_capacity(s.len());
            let mut last = 0usize;
            for caps in template_re.captures_iter(s) {
                let whole = caps.get(0).expect("capture 0");
                result.push_str(&s[last..whole.start()]);
                let token = caps.get(1).expect("capture 1").as_str();
                let replacement = resolve_template(token, prev, by_id)?;
                result.push_str(&replacement);
                last = whole.end();
            }
            result.push_str(&s[last..]);
            Ok(Value::String(result))
        }
        Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(substitute_value(item, template_re, prev, by_id)?);
            }
            Ok(Value::Array(out))
        }
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(k.clone(), substitute_value(v, template_re, prev, by_id)?);
            }
            Ok(Value::Object(out))
        }
        other => Ok(other.clone()),
    }
}

fn apply_filters(raw: String, filter: Option<&Regex>, max_chars: Option<usize>) -> String {
    let mut text = match filter {
        Some(re) => raw
            .lines()
            .filter(|line| re.is_match(line))
            .collect::<Vec<_>>()
            .join("\n"),
        None => raw,
    };

    if let Some(limit) = max_chars {
        if let Some((byte_idx, _)) = text.char_indices().nth(limit) {
            text.truncate(byte_idx);
            text.push_str("... [truncated]");
        }
    }

    text
}

fn parse_steps(ctx: &Ctx, raw_steps: &[Value]) -> Result<Vec<ParsedStep>> {
    if raw_steps.len() > MAX_SCRIPT_CALLS {
        return Err(Error::User(format!(
            "runBatch supports at most {MAX_SCRIPT_CALLS} steps (got {}).",
            raw_steps.len()
        )));
    }

    let mut steps = Vec::with_capacity(raw_steps.len());
    for (index, item) in raw_steps.iter().enumerate() {
        let obj = item
            .as_object()
            .ok_or_else(|| Error::User(format!("Step {index} must be a JSON object.")))?;
        let tool = obj
            .get("tool")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| Error::User(format!("Step {index} is missing string field `tool`.")))?;
        ensure_enabled(&ctx.toolset, tool)?;

        let id = obj
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| index.to_string());

        let arguments = match obj.get("arguments") {
            None | Some(Value::Null) => json!({}),
            Some(v) if v.is_object() => v.clone(),
            Some(_) => {
                return Err(Error::User(format!(
                    "Step `{id}` field `arguments` must be a JSON object."
                )));
            }
        };

        let stop_on_error = match obj.get("onError").and_then(Value::as_str) {
            None | Some("stop") => true,
            Some("continue") => false,
            Some(other) => {
                return Err(Error::User(format!(
                    "Step `{id}` has invalid onError `{other}` (expected 'stop' or 'continue')."
                )));
            }
        };

        let filter = match obj.get("pickLinesMatching").and_then(Value::as_str) {
            Some(pattern) if !pattern.is_empty() => Some(Regex::new(pattern).map_err(|err| {
                Error::User(format!(
                    "Step `{id}` has invalid pickLinesMatching regex: {err}"
                ))
            })?),
            _ => None,
        };

        let max_chars = obj
            .get("maxChars")
            .and_then(|v| v.as_u64())
            .map(|n| usize::try_from(n).unwrap_or(usize::MAX).max(1));

        steps.push(ParsedStep {
            id,
            index,
            tool: tool.to_string(),
            arguments,
            stop_on_error,
            filter,
            max_chars,
        });
    }

    Ok(steps)
}

async fn run_batch(ctx: &Ctx, args: Value) -> Result<String> {
    let raw_steps = args
        .get("steps")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::User("Missing required array parameter: steps".to_string()))?;

    let return_steps: Option<HashSet<String>> = args
        .get("returnSteps")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToString::to_string)
                .collect()
        });

    let steps = parse_steps(ctx, raw_steps)?;
    let template_re = Regex::new(r"\{\{([^}]+)\}\}").expect("valid template regex");

    let mut outputs_by_id: HashMap<String, StepOutput> = HashMap::new();
    let mut prev_id: Option<String> = None;
    let mut results: Vec<Value> = Vec::with_capacity(steps.len());
    let mut all_ok = true;
    let mut stopped_at: Option<String> = None;

    for step in &steps {
        let prev_output = prev_id.as_deref().and_then(|id| outputs_by_id.get(id));
        let resolved_args =
            match substitute_value(&step.arguments, &template_re, prev_output, &outputs_by_id) {
                Ok(v) => v,
                Err(err) => {
                    all_ok = false;
                    results.push(json!({
                        "id": step.id,
                        "index": step.index,
                        "tool": step.tool,
                        "ok": false,
                        "error": err.to_string(),
                    }));
                    if step.stop_on_error {
                        stopped_at = Some(step.id.clone());
                        break;
                    }
                    continue;
                }
            };

        match tools::dispatch(ctx, &step.tool, resolved_args).await {
            Ok(raw_text) => {
                let filtered = apply_filters(raw_text, step.filter.as_ref(), step.max_chars);
                let parsed_json = serde_json::from_str::<Value>(&filtered).ok();
                outputs_by_id.insert(
                    step.id.clone(),
                    StepOutput {
                        raw: filtered.clone(),
                        parsed_json,
                    },
                );
                prev_id = Some(step.id.clone());
                results.push(json!({
                    "id": step.id,
                    "index": step.index,
                    "tool": step.tool,
                    "ok": true,
                    "output": filtered,
                }));
            }
            Err(err) => {
                all_ok = false;
                results.push(json!({
                    "id": step.id,
                    "index": step.index,
                    "tool": step.tool,
                    "ok": false,
                    "error": err.to_string(),
                }));
                if step.stop_on_error {
                    stopped_at = Some(step.id.clone());
                    break;
                }
            }
        }
    }

    let returned_results: Vec<Value> = match return_steps {
        Some(ref wanted) => results
            .into_iter()
            .filter(|entry| {
                let id_match = entry["id"].as_str().is_some_and(|s| wanted.contains(s));
                let idx_match = entry["index"]
                    .as_u64()
                    .is_some_and(|i| wanted.contains(&i.to_string()));
                id_match || idx_match
            })
            .collect(),
        None => results,
    };

    let mut payload = json!({
        "ok": all_ok,
        "results": returned_results,
    });
    if let Some(stopped) = stopped_at {
        payload["stoppedAtStep"] = Value::String(stopped);
    }

    let serialized = serde_json::to_string(&payload)
        .map_err(|e| Error::User(format!("Failed to serialize batch output: {e}")))?;
    Ok(cap_result(serialized))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::google::Endpoints;

    #[test]
    fn template_substitution_and_filters() {
        let re = Regex::new(r"\{\{([^}]+)\}\}").unwrap();
        let mut by_id = HashMap::new();
        by_id.insert(
            "s1".to_string(),
            StepOutput {
                raw: r#"{"items":[{"id":"abc123"}],"count":2}"#.to_string(),
                parsed_json: Some(json!({ "items": [{ "id": "abc123" }], "count": 2 })),
            },
        );
        let prev = by_id.get("s1");

        let resolved = substitute_value(
            &json!({
                "docId": "{{s1.items.0.id}}",
                "msg": "found {{prev.count}} items",
                "raw": "{{prev}}",
            }),
            &re,
            prev,
            &by_id,
        )
        .unwrap();
        assert_eq!(resolved["docId"], "abc123");
        assert_eq!(resolved["msg"], "found 2 items");
        assert!(resolved["raw"].as_str().unwrap().contains("abc123"));

        let err = substitute_value(&json!({ "x": "{{missing}}" }), &re, prev, &by_id).unwrap_err();
        assert!(err.to_string().contains("unknown step"));

        let line_re = Regex::new("KEEP").unwrap();
        let filtered = apply_filters(
            "drop this\nKEEP αβγδε\nignore".to_string(),
            Some(&line_re),
            Some(7),
        );
        assert_eq!(filtered, "KEEP αβ... [truncated]");
    }

    #[tokio::test]
    async fn run_batch_rejects_disabled_tool_and_too_many_steps() {
        let toolset = Toolset::parse(None, Some("1")).unwrap();
        let ctx = Arc::new(
            Ctx::with_token(Endpoints::mock("http://127.0.0.1:1"), "tok").with_toolset(toolset),
        );

        let err = dispatch(
            &ctx,
            "runBatch",
            json!({
                "steps": [
                    { "tool": "listMessages" },
                    { "tool": "sendEmail" }
                ]
            }),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("disabled"));

        let too_many: Vec<Value> = (0..=MAX_SCRIPT_CALLS)
            .map(|_| json!({ "tool": "listMessages" }))
            .collect();
        let err = dispatch(&ctx, "runBatch", json!({ "steps": too_many }))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("at most 32"));
    }
}
