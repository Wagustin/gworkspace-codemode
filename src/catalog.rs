//! Shared tool catalog loaded from `golden/tools_list.json` and search
//! helper used by Code Mode and Compact mode.

use std::sync::OnceLock;

use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::toolset::{is_destructive, is_read_only, service_of, Toolset, SERVICES};

const TOOLS_LIST_JSON: &str = include_str!("../golden/tools_list.json");
const DEFAULT_LIMIT: usize = 10;
const MAX_LIMIT: usize = 30;

/// Returns the parsed `golden/tools_list.json` document.
pub(crate) fn tools_list_value() -> &'static Value {
    static TOOLS_LIST: OnceLock<Value> = OnceLock::new();
    TOOLS_LIST.get_or_init(|| {
        serde_json::from_str(TOOLS_LIST_JSON).unwrap_or_else(|err| {
            eprintln!("Invalid golden/tools_list.json: {err}");
            json!({ "tools": [] })
        })
    })
}

/// Shared MCP tool definition for `searchTools`.
pub fn search_tools_definition() -> Value {
    json!({
        "name": "searchTools",
        "description": "Search enabled Google Workspace tools by keyword, service, or read-only status. Defaults to compact TypeScript-style declarations (`format: \"ts\"`) so you can inspect `gws.<service>.<tool>(args)` signatures in minimal tokens; pass `format: \"json\"` for raw JSON schemas.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Space-separated case-insensitive keywords matched against tool name, service, description, and parameter names. Omit or leave empty to list summaries of enabled tools."
                },
                "service": {
                    "type": "string",
                    "enum": ["gmail", "calendar", "drive", "docs", "sheets", "script"],
                    "description": "Optional service filter."
                },
                "readOnlyOnly": {
                    "type": "boolean",
                    "description": "When true, return only read-only tools."
                },
                "includeSchema": {
                    "type": "boolean",
                    "description": "Include full parameter types/inputSchema for each tool (defaults to true when query is non-empty, false otherwise)."
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 30,
                    "default": 10,
                    "description": "Maximum number of tools to return (1-30, default 10)."
                },
                "format": {
                    "type": "string",
                    "enum": ["ts", "json"],
                    "default": "ts",
                    "description": "Output format: \"ts\" (compact TypeScript declarations, default) or \"json\" (structured JSON)."
                }
            },
            "additionalProperties": false
        },
        "annotations": {
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        }
    })
}

fn compact_params(schema: &Value) -> Vec<String> {
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    let Some(props) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };

    props
        .iter()
        .map(|(name, spec)| {
            let ty = spec.get("type").and_then(Value::as_str).unwrap_or("any");
            if required.contains(&name.as_str()) {
                format!("{name}: {ty} (required)")
            } else {
                format!("{name}: {ty}")
            }
        })
        .collect()
}

fn schema_to_ts_type(spec: &Value) -> String {
    if let Some(enum_vals) = spec.get("enum").and_then(Value::as_array) {
        let parts: Vec<String> = enum_vals
            .iter()
            .filter_map(|v| match v {
                Value::String(s) => Some(format!("\"{s}\"")),
                Value::Number(n) => Some(n.to_string()),
                Value::Bool(b) => Some(b.to_string()),
                _ => None,
            })
            .collect();
        if !parts.is_empty() {
            return parts.join(" | ");
        }
    }

    match spec.get("type").and_then(Value::as_str) {
        Some("string") => "string".to_string(),
        Some("number") | Some("integer") => "number".to_string(),
        Some("boolean") => "boolean".to_string(),
        Some("array") => {
            let inner = spec
                .get("items")
                .map(schema_to_ts_type)
                .unwrap_or_else(|| "any".to_string());
            if inner.contains(" | ") {
                format!("({inner})[]")
            } else {
                format!("{inner}[]")
            }
        }
        Some("object") => {
            if let Some(props) = spec.get("properties").and_then(Value::as_object) {
                if !props.is_empty() && props.len() <= 6 {
                    let req: Vec<&str> = spec
                        .get("required")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(Value::as_str).collect())
                        .unwrap_or_default();
                    let fields: Vec<String> = props
                        .iter()
                        .map(|(k, v)| {
                            let opt = if req.contains(&k.as_str()) { "" } else { "?" };
                            format!("{k}{opt}: {}", schema_to_ts_type(v))
                        })
                        .collect();
                    return format!("{{ {} }}", fields.join(", "));
                }
            }
            "object".to_string()
        }
        _ => "any".to_string(),
    }
}

fn format_ts_signature(name: &str, service: &str, schema: &Value, include_schema: bool) -> String {
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    let Some(props) = schema.get("properties").and_then(Value::as_object) else {
        return format!("gws.{service}.{name}(): string");
    };
    if props.is_empty() {
        return format!("gws.{service}.{name}(): string");
    }

    let fields: Vec<String> = props
        .iter()
        .map(|(k, spec)| {
            let opt = if required.contains(&k.as_str()) {
                ""
            } else {
                "?"
            };
            let ty = if include_schema {
                schema_to_ts_type(spec)
            } else {
                match spec.get("type").and_then(Value::as_str) {
                    Some("integer") => "number".to_string(),
                    Some(other) => other.to_string(),
                    None => "any".to_string(),
                }
            };
            format!("{k}{opt}: {ty}")
        })
        .collect();

    format!(
        "gws.{service}.{name}(args: {{ {} }}): string",
        fields.join(", ")
    )
}

fn first_sentence(desc: &str) -> &str {
    let trimmed = desc.trim();
    match trimmed.find(". ") {
        Some(idx) => &trimmed[..=idx],
        None => trimmed,
    }
}

fn score_tool(
    keywords: &[String],
    name_lc: &str,
    service_lc: &str,
    desc_lc: &str,
    prop_names_lc: &[String],
) -> Option<u32> {
    if keywords.is_empty() {
        return Some(0);
    }

    let mut total = 0u32;
    for kw in keywords {
        let mut kw_score = 0u32;
        if name_lc == kw {
            kw_score += 100;
        } else if name_lc.contains(kw) {
            kw_score += 40;
        }
        if service_lc == kw {
            kw_score += 30;
        } else if service_lc.contains(kw) {
            kw_score += 10;
        }
        if prop_names_lc.iter().any(|p| p == kw) {
            kw_score += 20;
        } else if prop_names_lc.iter().any(|p| p.contains(kw)) {
            kw_score += 8;
        }
        if desc_lc.contains(kw) {
            kw_score += 5;
        }
        if kw_score == 0 {
            return None;
        }
        total += kw_score;
    }
    Some(total)
}

struct MatchedTool<'a> {
    score: u32,
    idx: usize,
    name: &'a str,
    service: &'static str,
    read_only: bool,
    destructive: bool,
    description: &'a str,
    schema: &'a Value,
}

/// Searches enabled tools in `toolset` and returns either TypeScript-style
/// declarations (`format: "ts"`, default) or compact JSON (`format: "json"`).
///
/// Disabled tools are strictly excluded from counts and results.
pub fn search_tools(toolset: &Toolset, args: Value) -> Result<String> {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();

    let service_filter = match args.get("service").and_then(Value::as_str) {
        Some(raw) if !raw.trim().is_empty() => {
            let norm = raw.trim().to_ascii_lowercase();
            let valid = SERVICES.iter().any(|(svc, _)| *svc == norm);
            if !valid {
                return Err(Error::User(format!(
                    "Unknown service \"{raw}\". Valid services: gmail, calendar, drive, docs, sheets, script."
                )));
            }
            Some(norm)
        }
        _ => None,
    };

    let format = match args.get("format").and_then(Value::as_str) {
        None => "ts",
        Some(raw) if raw.trim().is_empty() || raw.eq_ignore_ascii_case("ts") => "ts",
        Some(raw) if raw.eq_ignore_ascii_case("json") => "json",
        Some(other) => {
            return Err(Error::User(format!(
                "Invalid format \"{other}\". Valid formats: ts, json."
            )));
        }
    };

    let read_only_only = args
        .get("readOnlyOnly")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let include_schema = args
        .get("includeSchema")
        .and_then(Value::as_bool)
        .unwrap_or(!query.is_empty());

    let limit = args
        .get("limit")
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_i64().filter(|i| *i > 0).map(|i| i as u64))
        })
        .map(|n| usize::try_from(n).unwrap_or(MAX_LIMIT).clamp(1, MAX_LIMIT))
        .unwrap_or(DEFAULT_LIMIT);

    let keywords: Vec<String> = query
        .split_whitespace()
        .map(|s| s.to_ascii_lowercase())
        .collect();

    let all_tools = tools_list_value()["tools"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut total_enabled = 0usize;
    let mut ranked: Vec<MatchedTool<'_>> = Vec::new();

    for (idx, tool) in all_tools.iter().enumerate() {
        let Some(name) = tool["name"].as_str() else {
            continue;
        };
        if !toolset.is_enabled(name) {
            continue;
        }
        total_enabled += 1;

        let service = service_of(name).unwrap_or("other");
        if let Some(ref svc) = service_filter {
            if service != svc {
                continue;
            }
        }
        let read_only = is_read_only(name);
        if read_only_only && !read_only {
            continue;
        }

        let description = tool["description"].as_str().unwrap_or("");
        let schema = &tool["inputSchema"];
        let prop_names_lc: Vec<String> = schema
            .get("properties")
            .and_then(Value::as_object)
            .map(|m| m.keys().map(|k| k.to_ascii_lowercase()).collect())
            .unwrap_or_default();

        let Some(score) = score_tool(
            &keywords,
            &name.to_ascii_lowercase(),
            service,
            &description.to_ascii_lowercase(),
            &prop_names_lc,
        ) else {
            continue;
        };

        ranked.push(MatchedTool {
            score,
            idx,
            name,
            service,
            read_only,
            destructive: is_destructive(name),
            description,
            schema,
        });
    }

    if !keywords.is_empty() {
        ranked.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.idx.cmp(&b.idx)));
    }

    let matched = ranked.len();
    let shown: Vec<MatchedTool<'_>> = ranked.into_iter().take(limit).collect();

    if format == "ts" {
        let mut lines = vec![format!(
            "// Showing {} of {matched} matched (totalEnabled: {total_enabled})",
            shown.len()
        )];
        for item in &shown {
            let access = if item.read_only {
                "read-only"
            } else if item.destructive {
                "write, destructive"
            } else {
                "write"
            };
            lines.push(format!(
                "// [{} | {access}] {}",
                item.service,
                first_sentence(item.description)
            ));
            lines.push(format_ts_signature(
                item.name,
                item.service,
                item.schema,
                include_schema,
            ));
        }
        return Ok(lines.join("\n"));
    }

    let tools: Vec<Value> = shown
        .into_iter()
        .map(|item| {
            let mut entry = json!({
                "name": item.name,
                "service": item.service,
                "readOnly": item.read_only,
                "destructive": item.destructive,
                "description": item.description,
            });
            if include_schema {
                entry["inputSchema"] = item.schema.clone();
            } else {
                entry["params"] = json!(compact_params(item.schema));
            }
            entry
        })
        .collect();

    serde_json::to_string(&json!({
        "totalEnabled": total_enabled,
        "matched": matched,
        "tools": tools,
    }))
    .map_err(|e| Error::User(format!("Failed to serialize tool search result: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_tools_never_reveals_disabled_tools() {
        let toolset = Toolset::parse(Some("gmail"), Some("1")).unwrap();
        let raw =
            search_tools(&toolset, json!({ "query": "sendEmail", "format": "json" })).unwrap();
        let val: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(val["totalEnabled"], 6);
        assert_eq!(val["matched"], 0);
        assert!(val["tools"].as_array().unwrap().is_empty());

        let all_raw = search_tools(&toolset, json!({ "format": "json" })).unwrap();
        let all_val: Value = serde_json::from_str(&all_raw).unwrap();
        assert_eq!(all_val["totalEnabled"], 6);
        assert_eq!(all_val["matched"], 6);
        let first = &all_val["tools"][0];
        assert!(first.get("params").is_some());
        assert!(first.get("inputSchema").is_none());
    }

    #[test]
    fn search_tools_ts_default_and_filtering() {
        let toolset = Toolset::parse(Some("sheets"), None).unwrap();
        let ts = search_tools(&toolset, json!({ "query": "appendRows" })).unwrap();
        assert!(ts.starts_with("// Showing "));
        assert!(ts.contains("totalEnabled: 46"));
        assert!(ts.contains("gws.sheets.appendRows(args:"));
        assert!(ts.contains("spreadsheetId: string"));
        assert!(ts.contains("values: "));

        let ro_toolset = Toolset::parse(Some("gmail"), Some("1")).unwrap();
        let ts_hidden = search_tools(&ro_toolset, json!({ "query": "sendEmail" })).unwrap();
        assert!(ts_hidden.contains("Showing 0 of 0 matched (totalEnabled: 6)"));
        assert!(!ts_hidden.contains("sendEmail"));
    }

    #[test]
    fn search_tools_filters_by_service_readonly_and_limit() {
        let toolset = Toolset::all();
        let raw = search_tools(
            &toolset,
            json!({
                "service": "gmail",
                "readOnlyOnly": true,
                "limit": 2,
                "query": "message",
                "format": "json"
            }),
        )
        .unwrap();
        let val: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(val["totalEnabled"], 131);
        let tools = val["tools"].as_array().unwrap();
        assert!(tools.len() <= 2);
        assert!(!tools.is_empty());
        for t in tools {
            assert_eq!(t["service"], "gmail");
            assert_eq!(t["readOnly"], true);
            assert!(t.get("inputSchema").is_some());
        }
    }

    #[test]
    fn search_tools_clamps_limit_and_rejects_bad_service_or_format() {
        let toolset = Toolset::all();
        let raw = search_tools(&toolset, json!({ "limit": 999, "format": "json" })).unwrap();
        let val: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(val["tools"].as_array().unwrap().len(), 30);

        let err = search_tools(&toolset, json!({ "service": "slack" })).unwrap_err();
        assert!(err.to_string().contains("Unknown service"));

        let ferr = search_tools(&toolset, json!({ "format": "yaml" })).unwrap_err();
        assert!(ferr.to_string().contains("Invalid format"));
    }
}
