//! JavaScript Code Mode (`GWCM_MODE=code` / `GWCM_MODE=code-js`, default):
//! exposes `searchTools`, `query` (read-only), and `execute` (read+write,
//! omitted when the active toolset has no write tools enabled), powered by
//! pure-Rust Boa (`boa_engine`).

use std::cell::RefCell;
use std::future::Future as _;
use std::sync::Arc;
use std::task::{Context as TaskContext, Poll, Waker};
use std::time::{Duration, Instant};

use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{
    js_string, Context, JsArgs, JsNativeError, JsResult, JsValue, NativeFunction, Script, Source,
};
use serde_json::{json, Value};

use crate::auth::Ctx;
use crate::catalog;
use crate::error::{Error, Result};
use crate::script_bridge::{cap_result_with, run_sandboxed_script, BatchItemResult, ScriptBridge};
use crate::toolset::{is_read_only, Toolset, SERVICES};

const TOOL_NAMES_ALL: &[&str] = &["searchTools", "query", "execute"];

/// VM "clock cycles" between deadline checks while a script runs.
const EVAL_BUDGET: u32 = 10_000;
const TOOL_NAMES_READ_ONLY: &[&str] = &["searchTools", "query"];

const JS_HINTS: &str = "\
JavaScript API:
- Code runs inside `(function() { ... })()` — use `return` to emit a result.
- Service calls: `gws.<service>.<tool>(args)` (e.g. `gws.gmail.listMessages({ maxResults: 10 })`).
- Generic/JSON: `gws.call(name, args)` returns a string; `gws.callJson(name, args)` parses JSON automatically (or returns `{ text }` for plain-text responses).
- Parallel batch: `gws.batch([{ tool, args }, ...])` (alias `gws.all`) runs up to 8 calls concurrently and returns `[{ ok: true, value }, { ok: false, error }]` in order.
- Standard ECMAScript built-ins (`JSON`, `RegExp`, `Array`, `Math`, `Date`) are available.";

thread_local! {
    static ACTIVE_BRIDGE: RefCell<Option<ScriptBridge>> = const { RefCell::new(None) };
}

struct BridgeGuard;

impl BridgeGuard {
    fn install(bridge: ScriptBridge) -> Self {
        ACTIVE_BRIDGE.with(|slot| {
            *slot.borrow_mut() = Some(bridge);
        });
        Self
    }
}

impl Drop for BridgeGuard {
    fn drop(&mut self) {
        ACTIVE_BRIDGE.with(|slot| {
            *slot.borrow_mut() = None;
        });
    }
}

fn with_bridge<T>(f: impl FnOnce(&ScriptBridge) -> JsResult<T>) -> JsResult<T> {
    let bridge = ACTIVE_BRIDGE
        .with(|slot| slot.borrow().clone())
        .ok_or_else(|| JsNativeError::error().with_message("gws bridge is not active"))?;
    f(&bridge)
}

fn maybe_add_schema_hint(tool: &str, err: Error) -> String {
    let msg = err.to_string();
    let looks_like_validation = matches!(&err, Error::User(s) if {
        let lc = s.to_ascii_lowercase();
        lc.contains("unknown tool")
            || lc.contains("invalid arguments")
            || lc.contains("missing required")
            || lc.contains("missing field")
            || lc.contains("must be")
            || lc.contains("expected ")
    });
    if looks_like_validation && !msg.contains("searchTools") {
        format!("{msg} (Hint: call searchTools({{ query: \"{tool}\" }}) to inspect parameters.)")
    } else {
        msg
    }
}

fn call_active_bridge(tool: &str, args: Value) -> JsResult<String> {
    with_bridge(|bridge| {
        bridge.call(tool, args).map_err(|err| {
            JsNativeError::error()
                .with_message(maybe_add_schema_hint(tool, err))
                .into()
        })
    })
}

/// Converts a script value the way `JSON.stringify` does. Boa's own `to_json`
/// panics on `undefined`, which aborts the whole server.
fn js_to_json(value: &JsValue, context: &mut Context) -> JsResult<Value> {
    let json = context.intrinsics().objects().json();
    let stringify = json.get(js_string!("stringify"), context)?;
    let Some(stringify) = stringify.as_callable() else {
        return Err(JsNativeError::typ()
            .with_message("JSON.stringify is not available.")
            .into());
    };
    let text = stringify.call(&JsValue::undefined(), std::slice::from_ref(value), context)?;
    let Some(text) = text.as_string() else {
        return Ok(Value::Null);
    };
    serde_json::from_str(&text.to_std_string_escaped()).map_err(|e| {
        JsNativeError::typ()
            .with_message(format!("Value is not valid JSON: {e}"))
            .into()
    })
}

fn parse_js_args(value: Option<&JsValue>, context: &mut Context) -> JsResult<Value> {
    let Some(v) = value else {
        return Ok(json!({}));
    };
    if v.is_undefined() || v.is_null() {
        return Ok(json!({}));
    }
    let json_val = js_to_json(v, context)?;
    if json_val.is_object() {
        Ok(json_val)
    } else {
        Err(JsNativeError::typ()
            .with_message("Tool arguments must be a JSON object.")
            .into())
    }
}

fn js_gws_call(_this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let name = args
        .get_or_undefined(0)
        .as_string()
        .ok_or_else(|| {
            JsNativeError::typ().with_message("gws.call(name, args): name must be a string.")
        })?
        .to_std_string_escaped();
    let tool_args = parse_js_args(args.get(1), context)?;
    let raw = call_active_bridge(&name, tool_args)?;
    Ok(JsValue::from(js_string!(raw)))
}

fn js_gws_call_json(_this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let name = args
        .get_or_undefined(0)
        .as_string()
        .ok_or_else(|| {
            JsNativeError::typ().with_message("gws.callJson(name, args): name must be a string.")
        })?
        .to_std_string_escaped();
    let tool_args = parse_js_args(args.get(1), context)?;
    let raw = call_active_bridge(&name, tool_args)?;
    let trimmed = raw.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
            return JsValue::from_json(&parsed, context);
        }
    }
    let fallback = ObjectInitializer::new(context)
        .property(js_string!("text"), js_string!(raw), Attribute::all())
        .build();
    Ok(JsValue::from(fallback))
}

fn parse_batch_item(
    item: &JsValue,
    idx: usize,
    context: &mut Context,
) -> JsResult<(String, Value)> {
    let json_val = js_to_json(item, context).map_err(|_| {
        JsNativeError::typ().with_message(format!("gws.batch: item {idx} must be valid JSON."))
    })?;

    if let Some(arr) = json_val.as_array() {
        let Some(name) = arr
            .first()
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            return Err(JsNativeError::typ()
                .with_message(format!(
                    "gws.batch: tuple item {idx} must start with a tool name string."
                ))
                .into());
        };
        let args = match arr.get(1) {
            None | Some(Value::Null) => json!({}),
            Some(v) if v.is_object() => v.clone(),
            Some(_) => {
                return Err(JsNativeError::typ()
                    .with_message(format!(
                        "gws.batch: tuple item {idx} args must be a JSON object."
                    ))
                    .into());
            }
        };
        return Ok((name.to_string(), args));
    }

    if let Some(obj) = json_val.as_object() {
        let name = obj
            .get("tool")
            .or_else(|| obj.get("name"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                JsNativeError::typ().with_message(format!(
                    "gws.batch: item {idx} requires string field `tool` (or `name`)."
                ))
            })?;
        let args = match obj.get("args").or_else(|| obj.get("arguments")) {
            None | Some(Value::Null) => json!({}),
            Some(v) if v.is_object() => v.clone(),
            Some(_) => {
                return Err(JsNativeError::typ()
                    .with_message(format!(
                        "gws.batch: item {idx} field `args` must be a JSON object."
                    ))
                    .into());
            }
        };
        return Ok((name.to_string(), args));
    }

    Err(JsNativeError::typ()
        .with_message(format!(
            "gws.batch: item {idx} must be {{ tool, args }} or [tool, args]."
        ))
        .into())
}

fn js_gws_batch(_this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let input = args.get_or_undefined(0);
    let Some(obj) = input.as_object() else {
        return Err(JsNativeError::typ()
            .with_message("gws.batch(calls): calls must be an array.")
            .into());
    };
    if !obj.is_array() {
        return Err(JsNativeError::typ()
            .with_message("gws.batch(calls): calls must be an array.")
            .into());
    }
    let len = obj.get(js_string!("length"), context)?.to_length(context)?;
    let mut parsed_calls = Vec::with_capacity(len as usize);
    for i in 0..len {
        let item = obj.get(i, context)?;
        parsed_calls.push(parse_batch_item(&item, i as usize, context)?);
    }

    let results = with_bridge(|bridge| {
        bridge
            .batch(parsed_calls)
            .map_err(|err| JsNativeError::error().with_message(err.to_string()).into())
    })?;

    let out_arr = boa_engine::object::builtins::JsArray::new(context);
    for item in results {
        let entry = match item {
            BatchItemResult::Ok(val) => ObjectInitializer::new(context)
                .property(js_string!("ok"), true, Attribute::all())
                .property(js_string!("value"), js_string!(val), Attribute::all())
                .build(),
            BatchItemResult::Err(err) => ObjectInitializer::new(context)
                .property(js_string!("ok"), false, Attribute::all())
                .property(js_string!("error"), js_string!(err), Attribute::all())
                .build(),
        };
        out_arr.push(entry, context)?;
    }
    Ok(out_arr.into())
}

fn js_service_tool_call(
    _this: &JsValue,
    args: &[JsValue],
    tool_name: &&'static str,
    context: &mut Context,
) -> JsResult<JsValue> {
    let tool_args = parse_js_args(args.first(), context)?;
    let raw = call_active_bridge(tool_name, tool_args)?;
    Ok(JsValue::from(js_string!(raw)))
}

/// Returns the tool names exposed by JS Code Mode for `toolset`.
pub fn tool_names(toolset: &Toolset) -> &'static [&'static str] {
    if toolset.has_write_tools() {
        TOOL_NAMES_ALL
    } else {
        TOOL_NAMES_READ_ONLY
    }
}

/// Returns the `tools/list` payload for JS Code Mode.
pub fn tools_list(toolset: &Toolset) -> Value {
    let mut tools = vec![
        catalog::search_tools_definition(),
        json!({
            "name": "query",
            "description": format!(
                "Execute a sandboxed read-only JavaScript snippet (Boa) against enabled read-only Google Workspace tools. Write tools are blocked; use `execute` when enabled.\n\n{JS_HINTS}"
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "code": {
                        "type": "string",
                        "description": "JavaScript function body; use `return` to emit the result."
                    }
                },
                "required": ["code"],
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": true
            }
        }),
    ];

    if toolset.has_write_tools() {
        tools.push(json!({
            "name": "execute",
            "description": format!(
                "Execute a sandboxed JavaScript snippet (Boa) against any enabled Google Workspace tool including writes and batch pipelines.\n\n{JS_HINTS}"
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "code": {
                        "type": "string",
                        "description": "JavaScript function body; use `return` to emit the result."
                    }
                },
                "required": ["code"],
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": toolset.has_destructive_tools(),
                "idempotentHint": false,
                "openWorldHint": true
            }
        }));
    }

    json!({ "tools": tools })
}

/// Dispatches a JS Code Mode tool call.
pub async fn dispatch(ctx: Arc<Ctx>, name: &str, args: Value) -> Result<String> {
    match name {
        "searchTools" => catalog::search_tools(&ctx.toolset, args),
        "query" => eval_script(ctx, args, true).await,
        "execute" => {
            if !ctx.toolset.has_write_tools() {
                return Err(Error::User(format!("Unknown tool: {name}")));
            }
            eval_script(ctx, args, false).await
        }
        _ => Err(Error::User(format!("Unknown tool: {name}"))),
    }
}

fn build_context(allowed_services: &[(&'static str, Vec<&'static str>)]) -> Result<Context> {
    let mut context = Context::default();
    {
        let limits = context.runtime_limits_mut();
        limits.set_loop_iteration_limit(100_000);
        limits.set_recursion_limit(32);
        limits.set_stack_size_limit(256);
    }

    let mut gws_init = ObjectInitializer::new(&mut context);
    gws_init.function(
        NativeFunction::from_copy_closure(js_gws_call),
        js_string!("call"),
        2,
    );
    gws_init.function(
        NativeFunction::from_copy_closure(js_gws_call_json),
        js_string!("callJson"),
        2,
    );
    gws_init.function(
        NativeFunction::from_copy_closure(js_gws_batch),
        js_string!("batch"),
        1,
    );
    gws_init.function(
        NativeFunction::from_copy_closure(js_gws_batch),
        js_string!("all"),
        1,
    );

    for (service, tool_names) in allowed_services {
        let mut svc_init = ObjectInitializer::new(gws_init.context());
        for &tool_name in tool_names {
            let func =
                NativeFunction::from_copy_closure_with_captures(js_service_tool_call, tool_name);
            svc_init.function(func, js_string!(tool_name), 1);
        }
        let svc_obj = svc_init.build();
        gws_init.property(js_string!(*service), svc_obj, Attribute::READONLY);
    }

    let gws_obj = gws_init.build();
    context
        .register_global_property(js_string!("gws"), gws_obj, Attribute::READONLY)
        .map_err(|e| Error::User(format!("Failed to register global gws object: {e}")))?;

    Ok(context)
}

/// Evaluates `src` on the current (blocking) thread, checking `deadline`
/// every `EVAL_BUDGET` VM cycles. Without this, the blocking thread of a
/// script that outlived `GWCM_SCRIPT_TIMEOUT_SECS` kept burning CPU after the
/// caller had already received the timeout error (the per-frame loop limit
/// does not bound nested loops across function calls).
fn eval_with_deadline(
    context: &mut Context,
    src: &str,
    deadline: Instant,
    timeout: Duration,
) -> Result<JsValue> {
    let script = Script::parse(Source::from_bytes(src.as_bytes()), None, context)
        .map_err(|err| Error::User(format!("JS error: {err}")))?;
    let mut fut = std::pin::pin!(script.evaluate_async_with_budget(context, EVAL_BUDGET));
    let mut cx = TaskContext::from_waker(Waker::noop());
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(res) => return res.map_err(|err| Error::User(format!("JS error: {err}"))),
            Poll::Pending => {
                if Instant::now() >= deadline {
                    return Err(Error::User(format!(
                        "Script timed out after {}s.",
                        timeout.as_secs()
                    )));
                }
            }
        }
    }
}

fn format_js_value(value: JsValue, context: &mut Context) -> Result<String> {
    if value.is_undefined() {
        return Ok(String::new());
    }
    if let Some(s) = value.as_string() {
        return Ok(s.to_std_string_escaped());
    }
    if value.is_object() {
        let json_val = js_to_json(&value, context)
            .map_err(|e| Error::User(format!("Failed to serialize JS result: {e}")))?;
        return serde_json::to_string(&json_val)
            .map_err(|e| Error::User(format!("Failed to serialize JS result: {e}")));
    }
    let s = value
        .to_string(context)
        .map_err(|e| Error::User(format!("Failed to format JS result: {e}")))?;
    Ok(s.to_std_string_escaped())
}

async fn eval_script(ctx: Arc<Ctx>, args: Value, read_only_only: bool) -> Result<String> {
    let code = args
        .get("code")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::User("Missing required string parameter: code".to_string()))?
        .to_string();
    let max_output_bytes = ctx.limits.max_output_bytes;

    let allowed_services: Vec<(&'static str, Vec<&'static str>)> = SERVICES
        .iter()
        .map(|(service, names)| {
            let filtered: Vec<&'static str> = names
                .iter()
                .copied()
                .filter(|name| {
                    ctx.toolset.is_enabled(name) && (!read_only_only || is_read_only(name))
                })
                .collect();
            (*service, filtered)
        })
        .collect();

    let wrapped = format!("(function() {{\n{code}\n}})()");
    let timeout = ctx.limits.timeout;
    let deadline = Instant::now() + timeout;

    let output = run_sandboxed_script(ctx, read_only_only, move |bridge| {
        let _guard = BridgeGuard::install(bridge);
        let mut context = build_context(&allowed_services)?;
        let value = eval_with_deadline(&mut context, &wrapped, deadline, timeout)?;
        format_js_value(value, &mut context)
    })
    .await?;

    Ok(cap_result_with(output, max_output_bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::google::Endpoints;

    #[test]
    fn read_only_toolset_omits_execute() {
        let ro = Toolset::parse(None, Some("1")).unwrap();
        assert_eq!(tool_names(&ro), &["searchTools", "query"]);
        assert_eq!(tools_list(&ro)["tools"].as_array().unwrap().len(), 2);

        let all = Toolset::all();
        assert_eq!(tool_names(&all), &["searchTools", "query", "execute"]);
        assert_eq!(tools_list(&all)["tools"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn eval_with_deadline_stops_nested_loops_across_calls() {
        // Each frame has its own 100k loop budget, so this would run ~10^10
        // iterations without the wall-clock deadline.
        let src = "(function() { function f() { let i = 0; while (i < 99999) { i++; } } \
                   let n = 0; while (n < 99999) { f(); n++; } return n; })()";
        let mut context = build_context(&[]).unwrap();
        let timeout = Duration::from_millis(300);
        let started = Instant::now();
        let err =
            eval_with_deadline(&mut context, src, Instant::now() + timeout, timeout).unwrap_err();
        assert!(err.to_string().contains("timed out"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(10));

        let mut context = build_context(&[]).unwrap();
        let ok = eval_with_deadline(
            &mut context,
            "(function() { return 40 + 2; })()",
            Instant::now() + Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(format_js_value(ok, &mut context).unwrap(), "42");
    }

    #[tokio::test]
    async fn undefined_values_do_not_abort_the_server() {
        let ctx = Arc::new(Ctx::with_token(
            Endpoints::mock("http://127.0.0.1:1"),
            "tok",
        ));
        for (code, expected) in [
            ("return {a: undefined, b: 1};", r#"{"b":1}"#),
            ("return [undefined, NaN];", "[null,null]"),
            ("return {f: function() {}};", "{}"),
        ] {
            let out = dispatch(Arc::clone(&ctx), "query", json!({ "code": code }))
                .await
                .unwrap();
            assert_eq!(out, expected, "{code}");
        }
        // Arguments go through the same conversion.
        let out = dispatch(
            Arc::clone(&ctx),
            "query",
            json!({ "code": "try { gws.call('listMessages', {q: undefined, nope: 1}); } catch (e) { return String(e); }" }),
        )
        .await
        .unwrap();
        assert!(out.contains("unknown field `nope`"), "{out}");
    }

    #[tokio::test]
    async fn js_returns_strings_json_and_stops_infinite_loops() {
        let ctx = Arc::new(Ctx::with_token(
            Endpoints::mock("http://127.0.0.1:1"),
            "tok",
        ));

        let str_out = dispatch(
            Arc::clone(&ctx),
            "query",
            json!({ "code": "return 'hello js';" }),
        )
        .await
        .unwrap();
        assert_eq!(str_out, "hello js");

        let obj_out = dispatch(
            Arc::clone(&ctx),
            "query",
            json!({ "code": "return { hasGmail: typeof gws.gmail.listMessages === 'function', hasSend: typeof gws.gmail.sendEmail === 'function', hasBatch: typeof gws.batch === 'function', hasCallJson: typeof gws.callJson === 'function' };" }),
        )
        .await
        .unwrap();
        let val: Value = serde_json::from_str(&obj_out).unwrap();
        assert_eq!(val["hasGmail"], true);
        assert_eq!(val["hasSend"], false);
        assert_eq!(val["hasBatch"], true);
        assert_eq!(val["hasCallJson"], true);

        let hint_err = dispatch(
            Arc::clone(&ctx),
            "query",
            json!({ "code": r#"return gws.call("getMessage", {});"# }),
        )
        .await
        .unwrap_err();
        assert!(hint_err.to_string().contains("searchTools"));

        let empty_batch = dispatch(
            Arc::clone(&ctx),
            "query",
            json!({ "code": "return gws.batch([]);" }),
        )
        .await
        .unwrap();
        assert_eq!(empty_batch, "[]");

        let loop_err = dispatch(ctx, "query", json!({ "code": "while (true) {}" }))
            .await
            .unwrap_err();
        assert!(loop_err.to_string().contains("JS error"));
    }
}
