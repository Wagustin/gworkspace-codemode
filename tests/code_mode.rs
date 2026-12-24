#![cfg(all(feature = "mock-endpoints", feature = "code-js"))]

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::{method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct McpClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
    _config_dir: TempDir,
}

impl McpClient {
    fn spawn(mode: Option<&str>, api_base: &str, extra_env: &[(&str, &str)]) -> Self {
        Self::spawn_with_token_dir(mode, api_base, "gworkspace-codemode", extra_env)
    }

    fn spawn_with_token_dir(
        mode: Option<&str>,
        api_base: &str,
        token_dir_name: &str,
        extra_env: &[(&str, &str)],
    ) -> Self {
        let config_dir = TempDir::new().expect("create temp XDG_CONFIG_HOME");
        let token_dir = config_dir.path().join(token_dir_name);
        std::fs::create_dir_all(&token_dir).expect("create token dir");
        std::fs::write(
            token_dir.join("token.json"),
            r#"{"access_token":"test-static-token","expiry_date":4102444800000}"#,
        )
        .expect("write fake token.json");

        let mut cmd = Command::new(env!("CARGO_BIN_EXE_gworkspace-codemode"));
        cmd.env("HOME", config_dir.path())
            .env("XDG_CONFIG_HOME", config_dir.path())
            .env("GWCM_API_BASE", api_base)
            .env_remove("GWCM_MODE")
            .env_remove("GWMCP_MODE")
            .env_remove("GOOGLE_CLIENT_ID")
            .env_remove("GOOGLE_CLIENT_SECRET")
            .env_remove("GOOGLE_MCP_PROFILE")
            .env_remove("GWCM_TOOLS")
            .env_remove("GWMCP_TOOLS")
            .env_remove("GWCM_READ_ONLY")
            .env_remove("GWMCP_READ_ONLY")
            .env_remove("GWCM_MAX_CALLS")
            .env_remove("GWCM_SCRIPT_TIMEOUT_SECS")
            .env_remove("GWCM_MAX_OUTPUT_BYTES")
            .env_remove("XDG_DATA_HOME")
            .env_remove("GOOGLE_APPLICATION_CREDENTIALS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(m) = mode {
            cmd.env("GWCM_MODE", m);
        }
        for (k, v) in extra_env {
            cmd.env(k, v);
        }

        let mut child = cmd.spawn().expect("spawn gworkspace-codemode");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));

        let mut client = Self {
            child,
            stdin,
            stdout,
            next_id: 1,
            _config_dir: config_dir,
        };
        let init = client.rpc(
            "initialize",
            json!({
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "code-mode-test", "version": "0.2.0" }
            }),
        );
        assert!(init.get("error").is_none(), "initialize failed: {init}");
        assert_eq!(init["result"]["serverInfo"]["name"], "gworkspace-codemode");
        client
    }

    fn rpc(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        writeln!(self.stdin, "{req}").expect("write rpc");
        self.stdin.flush().expect("flush rpc");

        let mut line = String::new();
        self.stdout.read_line(&mut line).expect("read rpc line");
        let resp: Value = serde_json::from_str(&line).expect("parse rpc json");
        assert_eq!(resp["id"], id, "mismatched id in {resp}");
        resp
    }

    fn tools_list(&mut self) -> Vec<Value> {
        let resp = self.rpc("tools/list", json!({}));
        resp["result"]["tools"]
            .as_array()
            .expect("tools array")
            .clone()
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> Value {
        self.rpc(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        )
    }

    fn text_of(resp: &Value) -> &str {
        resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("missing text content in {resp}"))
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn gmail_message_json(id: &str, from: &str, subject: &str, body_text: &str) -> Value {
    let encoded = URL_SAFE_NO_PAD.encode(body_text.as_bytes());
    json!({
        "id": id,
        "threadId": format!("thread-{id}"),
        "labelIds": ["INBOX"],
        "snippet": body_text.chars().take(80).collect::<String>(),
        "historyId": "1001",
        "internalDate": "1735689600000",
        "sizeEstimate": body_text.len() + 400,
        "payload": {
            "mimeType": "text/plain",
            "headers": [
                { "name": "From", "value": from },
                { "name": "To", "value": "me@example.com" },
                { "name": "Subject", "value": subject },
                { "name": "Date", "value": "Wed, 01 Jan 2025 10:00:00 +0000" },
                { "name": "Message-Id", "value": format!("<{id}@example.com>") }
            ],
            "body": { "data": encoded }
        }
    })
}

async fn mount_calendar_event(server: &MockServer, delay: Duration) {
    Mock::given(method("GET"))
        .and(path("/calendar/v3/calendars/primary/events"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(delay)
                .set_body_json(json!({
                    "items": [
                        {
                            "id": "ev1",
                            "status": "confirmed",
                            "summary": "Standup",
                            "start": { "dateTime": "2025-01-02T09:00:00Z" },
                            "end": { "dateTime": "2025-01-02T09:30:00Z" },
                            "organizer": { "email": "lead@example.com" }
                        }
                    ]
                })),
        )
        .mount(server)
        .await;
}

#[tokio::test]
async fn default_mode_is_code_js_and_respects_read_only_aliases() {
    let server = MockServer::start().await;

    for (mode, extra, expected_names, expect_all_ro) in [
        (None, vec![], vec!["searchTools", "query", "execute"], false),
        (
            None,
            vec![("GWCM_READ_ONLY", "1")],
            vec!["searchTools", "query"],
            true,
        ),
        (
            None,
            vec![("GWMCP_READ_ONLY", "1")],
            vec!["searchTools", "query"],
            true,
        ),
        (
            Some("compact"),
            vec![("GWCM_READ_ONLY", "1")],
            vec!["searchTools", "callTool", "runBatch"],
            true,
        ),
        (
            Some("code-js"),
            vec![],
            vec!["searchTools", "query", "execute"],
            false,
        ),
    ] {
        let mut client = McpClient::spawn(mode, &server.uri(), &extra);
        let tools = client.tools_list();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, expected_names, "mode={mode:?} extra={extra:?}");
        if expect_all_ro {
            for t in &tools {
                assert_eq!(t["annotations"]["readOnlyHint"], Value::Bool(true));
            }
        }
        // Raw tool names are rejected with -32602 in all non-classic modes.
        let raw = client.call_tool("sendEmail", json!({}));
        assert_eq!(raw["error"]["code"], -32602);
    }

    // Classic mode still exposes all 131 tools.
    let mut classic = McpClient::spawn(Some("classic"), &server.uri(), &[]);
    assert_eq!(classic.tools_list().len(), 131);
}

#[tokio::test]
async fn gws_batch_runs_concurrently_preserves_order_and_enforces_guards() {
    let server = MockServer::start().await;
    for i in 1..=6 {
        let id = format!("m{i}");
        Mock::given(method("GET"))
            .and(path(format!("/gmail/v1/users/me/messages/{id}")))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(50))
                    .set_body_json(gmail_message_json(
                        &id,
                        &format!("s{i}@example.com"),
                        &format!("Subject {i}"),
                        &format!("Body {i}"),
                    )),
            )
            .mount(&server)
            .await;
    }

    let mut client = McpClient::spawn(None, &server.uri(), &[]);
    let start = Instant::now();
    let resp = client.call_tool(
        "query",
        json!({
            "code": r#"
                const calls = [1, 2, 3, 4, 5, 6].map(i => ({
                    tool: "getMessage",
                    args: { messageId: "m" + i, format: "full" }
                }));
                const res = gws.batch(calls);
                return res.map(r => r.ok ? JSON.parse(r.value).id : "ERR");
            "#
        }),
    );
    let elapsed = start.elapsed();
    assert_ne!(resp["result"]["isError"], Value::Bool(true), "{resp}");
    let ids: Value = serde_json::from_str(McpClient::text_of(&resp)).unwrap();
    assert_eq!(ids, json!(["m1", "m2", "m3", "m4", "m5", "m6"]));
    // 6 calls x 50ms in parallel (concurrency 8) must finish well under 300ms sequential time.
    assert!(
        elapsed < Duration::from_millis(200),
        "expected parallel batch < 200ms, got {elapsed:?}"
    );

    // Pre-validation rejects mixed read/write batch in `query` BEFORE executing any call.
    let before = server.received_requests().await.unwrap().len();
    let blocked = client.call_tool(
        "query",
        json!({
            "code": r#"
                return gws.batch([
                    ["getMessage", { messageId: "m1" }],
                    ["sendEmail", {}]
                ]);
            "#
        }),
    );
    assert_eq!(blocked["result"]["isError"], Value::Bool(true));
    assert!(McpClient::text_of(&blocked).contains("not read-only"));
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        before,
        "blocked batch must not execute partial calls"
    );

    // Respects GWCM_MAX_CALLS inside batch.
    let mut capped = McpClient::spawn(None, &server.uri(), &[("GWCM_MAX_CALLS", "3")]);
    let cap_err = capped.call_tool(
        "query",
        json!({
            "code": r#"
                return gws.batch([
                    ["getMessage", { messageId: "m1" }],
                    ["getMessage", { messageId: "m2" }],
                    ["getMessage", { messageId: "m3" }],
                    ["getMessage", { messageId: "m4" }]
                ]);
            "#
        }),
    );
    assert_eq!(cap_err["result"]["isError"], Value::Bool(true));
    assert!(McpClient::text_of(&cap_err).contains("maximum of 3 tool calls"));
}

#[tokio::test]
async fn gws_call_json_handles_json_and_plain_text() {
    let server = MockServer::start().await;
    mount_calendar_event(&server, Duration::ZERO).await;
    Mock::given(method("GET"))
        .and(path("/docs/v1/documents/doc1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "documentId": "doc1",
            "title": "Plain",
            "body": {
                "content": [
                    { "paragraph": { "elements": [{ "textRun": { "content": "Hello plain doc\n" } }] } }
                ]
            }
        })))
        .mount(&server)
        .await;

    let mut client = McpClient::spawn(None, &server.uri(), &[]);
    let resp = client.call_tool(
        "query",
        json!({
            "code": r#"
                const evs = gws.callJson("listEvents", { maxResults: 5 });
                const doc = gws.callJson("readDocument", { documentId: "doc1" });
                return { eventCount: evs.count, docText: doc.text.trim() };
            "#
        }),
    );
    assert_ne!(resp["result"]["isError"], Value::Bool(true), "{resp}");
    let out: Value = serde_json::from_str(McpClient::text_of(&resp)).unwrap();
    assert_eq!(out["eventCount"], 1);
    assert!(out["docText"].as_str().unwrap().contains("Hello plain doc"));
}

#[tokio::test]
async fn search_tools_ts_and_json_strictly_respect_env_filters() {
    let server = MockServer::start().await;
    for (tools_var, ro_var) in [
        ("GWCM_TOOLS", "GWCM_READ_ONLY"),
        ("GWMCP_TOOLS", "GWMCP_READ_ONLY"),
    ] {
        let mut client = McpClient::spawn(
            None,
            &server.uri(),
            &[(tools_var, "gmail,calendar"), (ro_var, "1")],
        );

        let ts_resp = client.call_tool("searchTools", json!({ "query": "listEvents" }));
        let ts_text = McpClient::text_of(&ts_resp);
        assert!(ts_text.contains("totalEnabled: 7"), "{ts_text}");
        assert!(
            ts_text.contains("gws.calendar.listEvents(args:"),
            "{ts_text}"
        );

        let json_resp = client.call_tool(
            "searchTools",
            json!({ "query": "sendEmail", "format": "json" }),
        );
        let payload: Value = serde_json::from_str(McpClient::text_of(&json_resp)).unwrap();
        assert_eq!(payload["totalEnabled"], 7);
        assert_eq!(payload["matched"], 0);
    }
}

#[tokio::test]
async fn realistic_sheets_pipeline_in_one_execute_call() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path_regex(
            r"^/sheets/v4/spreadsheets/sales_1/values/Sales(%21|!)A1(%3A|:)B3$",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "range": "Sales!A1:B3",
            "values": [
                ["Item", "Amount"],
                ["Alpha", "125"],
                ["Beta", "75"]
            ]
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/sheets/v4/spreadsheets/sales_1/values:batchUpdate"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "totalUpdatedRows": 1,
            "totalUpdatedCells": 2,
            "totalUpdatedSheets": 1,
            "responses": [{ "updatedRange": "Sales!A4:B4" }]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/sheets/v4/spreadsheets/sales_1"))
        .and(query_param("includeGridData", "false"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "spreadsheetId": "sales_1",
            "sheets": [{ "properties": { "sheetId": 0, "title": "Sales" } }]
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/sheets/v4/spreadsheets/sales_1:batchUpdate"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "spreadsheetId": "sales_1",
            "replies": [{}]
        })))
        .mount(&server)
        .await;

    let mut client = McpClient::spawn(None, &server.uri(), &[]);
    let resp = client.call_tool(
        "execute",
        json!({
            "code": r#"
                const sheet = gws.callJson("readSpreadsheet", { spreadsheetId: "sales_1", range: "Sales!A1:B3" });
                let total = 0;
                for (let i = 1; i < sheet.values.length; i++) {
                    total += Number(sheet.values[i][1]);
                }
                gws.sheets.batchWrite({
                    spreadsheetId: "sales_1",
                    data: [{ range: "Sales!A4:B4", values: [["Total", total]] }]
                });
                gws.sheets.formatCells({
                    spreadsheetId: "sales_1",
                    range: "Sales!A4:B4",
                    bold: true
                });
                return { total };
            "#
        }),
    );
    assert_ne!(resp["result"]["isError"], Value::Bool(true), "{resp}");
    let out: Value = serde_json::from_str(McpClient::text_of(&resp)).unwrap();
    assert_eq!(out["total"].as_f64(), Some(200.0));

    let reqs = server.received_requests().await.unwrap();
    let write_req = reqs
        .iter()
        .find(|r| r.url.path().ends_with("/values:batchUpdate"))
        .expect("missing batchWrite POST");
    let write_body: Value = serde_json::from_slice(&write_req.body).unwrap();
    assert_eq!(write_body["data"][0]["values"][0][0], "Total");
    assert_eq!(write_body["data"][0]["values"][0][1].as_f64(), Some(200.0));
    assert!(reqs
        .iter()
        .any(|r| r.url.path().ends_with("/sales_1:batchUpdate")));
}

#[tokio::test]
async fn legacy_google_docs_mcp_token_works_without_reauth() {
    let server = MockServer::start().await;
    mount_calendar_event(&server, Duration::ZERO).await;

    let mut client = McpClient::spawn_with_token_dir(None, &server.uri(), "google-docs-mcp", &[]);
    let resp = client.call_tool(
        "query",
        json!({ "code": r#"return gws.callJson("listEvents", { maxResults: 5 }).count;"# }),
    );
    assert_ne!(resp["result"]["isError"], Value::Bool(true), "{resp}");
    assert_eq!(McpClient::text_of(&resp), "1");
}

#[tokio::test]
async fn infinite_loop_aborts_and_subsequent_calls_succeed() {
    let server = MockServer::start().await;
    mount_calendar_event(&server, Duration::ZERO).await;

    let mut client = McpClient::spawn(None, &server.uri(), &[]);
    let err = client.call_tool("query", json!({ "code": "while (true) {}" }));
    assert_eq!(err["result"]["isError"], Value::Bool(true));

    let ping = client.rpc("ping", json!({}));
    assert_eq!(ping["result"], json!({}));

    let ok = client.call_tool(
        "query",
        json!({ "code": r#"return gws.calendar.listEvents({});"# }),
    );
    assert_ne!(ok["result"]["isError"], Value::Bool(true), "{ok}");
    assert!(McpClient::text_of(&ok).contains("Standup"));
}

#[tokio::test]
async fn incomplete_results_reach_the_agent_even_if_the_script_hides_them() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/gmail/v1/users/me/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "messages": [{ "id": "m1" }, { "id": "gone" }]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/gmail/v1/users/me/messages/m1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "m1" })))
        .mount(&server)
        .await;

    let mut client = McpClient::spawn(None, &server.uri(), &[]);
    let resp = client.call_tool(
        "query",
        json!({ "code": "return gws.callJson('listMessages', {}).messages.length;" }),
    );
    assert_eq!(McpClient::text_of(&resp), "1");
    let content = resp["result"]["content"].as_array().unwrap();
    assert_eq!(content.len(), 2, "{resp}");
    let notice = content[1]["text"].as_str().unwrap();
    assert!(notice.starts_with("INCOMPLETE RESULT: listMessages fetched 1 of 2"));
}
