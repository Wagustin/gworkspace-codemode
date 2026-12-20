#![cfg(all(feature = "mock-endpoints", feature = "code-js"))]

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use serde::Serialize;
use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::{method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const URGENT_IDS: &[&str] = &["msg_02", "msg_05", "msg_08"];

struct BenchClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
    tools_list_bytes: usize,
    _config_dir: TempDir,
}

impl BenchClient {
    fn spawn(mode: &str, api_base: &str) -> Self {
        let config_dir = TempDir::new().expect("create temp XDG_CONFIG_HOME");
        let token_dir = config_dir.path().join("gworkspace-codemode");
        std::fs::create_dir_all(&token_dir).expect("create token dir");
        std::fs::write(
            token_dir.join("token.json"),
            r#"{"access_token":"bench-static-token","expiry_date":4102444800000}"#,
        )
        .expect("write fake token.json");

        let mut child = Command::new(env!("CARGO_BIN_EXE_gworkspace-codemode"))
            .env("HOME", config_dir.path())
            .env("XDG_CONFIG_HOME", config_dir.path())
            .env("GWCM_MODE", mode)
            .env("GWCM_API_BASE", api_base)
            .env_remove("GOOGLE_CLIENT_ID")
            .env_remove("GOOGLE_CLIENT_SECRET")
            .env_remove("GOOGLE_MCP_PROFILE")
            .env_remove("GWCM_TOOLS")
            .env_remove("GWMCP_TOOLS")
            .env_remove("GWCM_READ_ONLY")
            .env_remove("GWMCP_READ_ONLY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn gworkspace-codemode");

        let stdin = child.stdin.take().expect("stdin");
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        let mut client = Self {
            child,
            stdin,
            stdout,
            next_id: 1,
            tools_list_bytes: 0,
            _config_dir: config_dir,
        };
        client.rpc(
            "initialize",
            json!({
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "bench", "version": "0.2.0" }
            }),
        );
        let list = client.rpc("tools/list", json!({}));
        client.tools_list_bytes = serde_json::to_string(&list["result"]).unwrap().len();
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
        self.stdout.read_line(&mut line).expect("read rpc");
        let resp: Value = serde_json::from_str(&line).expect("parse rpc");
        assert_eq!(resp["id"], id);
        resp
    }

    fn call_tracked(
        &mut self,
        name: &str,
        arguments: Value,
        req_bytes: &mut usize,
        resp_bytes: &mut usize,
    ) -> String {
        let params = json!({ "name": name, "arguments": arguments });
        *req_bytes += serde_json::to_string(&params).unwrap().len();
        let resp = self.rpc("tools/call", params);
        assert!(resp.get("error").is_none(), "rpc error: {resp}");
        assert_ne!(resp["result"]["isError"], Value::Bool(true), "{resp}");
        let text = resp["result"]["content"][0]["text"]
            .as_str()
            .expect("text response")
            .to_string();
        *resp_bytes += text.len();
        text
    }
}

impl Drop for BenchClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Debug, Serialize)]
struct BenchRow {
    workflow: &'static str,
    delay_ms: u64,
    mode: &'static str,
    turns: usize,
    http_requests: usize,
    tools_list_bytes: usize,
    request_bytes: usize,
    response_bytes: usize,
    total_context_bytes: usize,
    wall_ms: f64,
}

fn realistic_email_body(idx: usize, urgent: bool) -> String {
    let lead = if urgent {
        format!("URGENT action required on incident #{idx}. Please acknowledge before 5pm UTC.")
    } else {
        format!("Weekly engineering status update #{idx} covering routine maintenance items.")
    };
    let filler = "Lorem ipsum dolor sit amet, consectetur adipiscing elit. Sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat. ";
    let mut body = format!("{lead}\n\n");
    while body.len() < 2400 {
        body.push_str(filler);
        body.push('\n');
    }
    body.push_str("\nBest regards,\nAutomated Test Sender");
    body
}

fn realistic_doc_json(doc_id: &str, idx: usize) -> Value {
    let filler = "This section summarizes Q4 operational metrics, cross-team dependencies, reliability targets, and architecture review notes gathered during stakeholder interviews over the past sprint. No action is needed from readers for this background context.\n";
    let mut content = vec![json!({
        "paragraph": { "elements": [{ "textRun": { "content": format!("Document {idx} ({doc_id}) — Project Notes\n") } }] }
    })];
    for p in 0..6 {
        content.push(json!({
            "paragraph": { "elements": [{ "textRun": { "content": format!("Section {p}: {filler}") } }] }
        }));
    }
    content.push(json!({
        "paragraph": { "elements": [{ "textRun": { "content": format!("ACTION: Doc {idx} Owner A - Finalize rollout checklist\n") } }] }
    }));
    for p in 6..12 {
        content.push(json!({
            "paragraph": { "elements": [{ "textRun": { "content": format!("Section {p}: {filler}") } }] }
        }));
    }
    content.push(json!({
        "paragraph": { "elements": [{ "textRun": { "content": format!("ACTION: Doc {idx} Owner B - Publish postmortem summary\n") } }] }
    }));
    json!({
        "documentId": doc_id,
        "title": format!("Project Notes {idx}"),
        "body": { "content": content }
    })
}

async fn mount_gmail_mocks(server: &MockServer, delay: Duration) {
    let ids: Vec<String> = (1..=15).map(|i| format!("msg_{i:02}")).collect();
    let list_body = json!({
        "messages": ids.iter().map(|id| json!({ "id": id, "threadId": format!("t_{id}") })).collect::<Vec<_>>(),
        "resultSizeEstimate": ids.len(),
    });
    Mock::given(method("GET"))
        .and(path("/gmail/v1/users/me/messages"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(delay)
                .set_body_json(list_body),
        )
        .mount(server)
        .await;

    for (idx, id) in ids.iter().enumerate() {
        let urgent = URGENT_IDS.contains(&id.as_str());
        let subject = if urgent {
            format!("[URGENT] Production alert #{idx}")
        } else {
            format!("Weekly digest #{idx}")
        };
        let from = format!("sender{idx}@example.com");
        let body_text = realistic_email_body(idx, urgent);
        let snippet: String = body_text.chars().take(90).collect();

        let headers = json!([
            { "name": "From", "value": from },
            { "name": "To", "value": "me@example.com" },
            { "name": "Subject", "value": subject },
            { "name": "Date", "value": "Wed, 01 Jan 2025 10:00:00 +0000" },
            { "name": "Message-Id", "value": format!("<{id}@example.com>") }
        ]);

        Mock::given(method("GET"))
            .and(path(format!("/gmail/v1/users/me/messages/{id}")))
            .and(query_param("format", "metadata"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(delay)
                    .set_body_json(json!({
                        "id": id,
                        "threadId": format!("t_{id}"),
                        "labelIds": ["INBOX"],
                        "snippet": snippet,
                        "payload": { "headers": headers }
                    })),
            )
            .mount(server)
            .await;

        let encoded = URL_SAFE_NO_PAD.encode(body_text.as_bytes());
        Mock::given(method("GET"))
            .and(path(format!("/gmail/v1/users/me/messages/{id}")))
            .and(query_param("format", "full"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(delay)
                    .set_body_json(json!({
                        "id": id,
                        "threadId": format!("t_{id}"),
                        "labelIds": ["INBOX"],
                        "snippet": snippet,
                        "historyId": "2025",
                        "internalDate": "1735689600000",
                        "sizeEstimate": body_text.len() + 512,
                        "payload": {
                            "mimeType": "text/plain",
                            "headers": headers,
                            "body": { "data": encoded }
                        }
                    })),
            )
            .mount(server)
            .await;
    }
}

async fn mount_drive_docs_sheets_mocks(server: &MockServer, delay: Duration) {
    Mock::given(method("GET"))
        .and(path("/drive/v3/files"))
        .respond_with(ResponseTemplate::new(200).set_delay(delay).set_body_json(
            json!({
                "files": [
                    { "id": "doc_1", "name": "Notes 1", "mimeType": "application/vnd.google-apps.document" },
                    { "id": "sheet_ref", "name": "Budget", "mimeType": "application/vnd.google-apps.spreadsheet" },
                    { "id": "doc_2", "name": "Notes 2", "mimeType": "application/vnd.google-apps.document" },
                    { "id": "pdf_ref", "name": "Deck.pdf", "mimeType": "application/pdf" },
                    { "id": "doc_3", "name": "Notes 3", "mimeType": "application/vnd.google-apps.document" }
                ]
            }),
        ))
        .mount(server)
        .await;

    for idx in 1..=3 {
        let doc_id = format!("doc_{idx}");
        Mock::given(method("GET"))
            .and(path(format!("/docs/v1/documents/{doc_id}")))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(delay)
                    .set_body_json(realistic_doc_json(&doc_id, idx)),
            )
            .mount(server)
            .await;
    }

    Mock::given(method("POST"))
        .and(path_regex(
            r"^/sheets/v4/spreadsheets/sheet_123/values/Actions(%21|!)A1:append$",
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(delay)
                .set_body_json(json!({
                    "updates": {
                        "updatedRange": "Actions!A1:A6",
                        "updatedRows": 6,
                        "updatedCells": 6
                    }
                })),
        )
        .mount(server)
        .await;
}

async fn mount_calendar_mocks(server: &MockServer, delay: Duration) {
    let items: Vec<Value> = (1..=5)
        .map(|i| {
            json!({
                "id": format!("ev_{i}"),
                "status": "confirmed",
                "summary": format!("Team Sync #{i}"),
                "description": "Agenda: review weekly deliverables, blockers, and upcoming milestones across engineering and product teams.",
                "location": format!("Room {i}01"),
                "start": { "dateTime": format!("2025-01-0{i}T10:00:00Z") },
                "end": { "dateTime": format!("2025-01-0{i}T11:00:00Z") },
                "organizer": { "email": "org@example.com" },
                "attendees": [
                    { "email": "alice@example.com", "responseStatus": "accepted" },
                    { "email": "bob@example.com", "responseStatus": "tentative" }
                ]
            })
        })
        .collect();
    Mock::given(method("GET"))
        .and(path("/calendar/v3/calendars/primary/events"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(delay)
                .set_body_json(json!({ "items": items })),
        )
        .mount(server)
        .await;
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap());
    values[values.len() / 2]
}

fn extract_actions(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let trimmed = l.trim();
            trimmed.starts_with("ACTION:").then(|| trimmed.to_string())
        })
        .collect()
}

fn verify_append_post(requests: &[wiremock::Request]) {
    let post = requests
        .iter()
        .find(|r| {
            r.method == wiremock::http::Method::POST
                && r.url
                    .path()
                    .contains("/spreadsheets/sheet_123/values/Actions")
                && r.url.path().ends_with("A1:append")
        })
        .expect("missing appendRows POST");
    let body: Value = serde_json::from_slice(&post.body).expect("appendRows JSON body");
    let rows = body["values"].as_array().expect("values array");
    assert_eq!(rows.len(), 6, "expected 6 ACTION rows, got {body}");
    let joined = body.to_string();
    for idx in 1..=3 {
        assert!(joined.contains(&format!("ACTION: Doc {idx} Owner A")));
        assert!(joined.contains(&format!("ACTION: Doc {idx} Owner B")));
    }
}

fn server_mode_for(label: &str) -> &str {
    if label == "code-batch" {
        "code-js"
    } else {
        label
    }
}

#[tokio::test]
#[ignore]
async fn run_head_to_head_benchmark() {
    let mut rows = Vec::new();
    let labels = ["classic", "compact", "code", "code-batch"];

    for delay_ms in [0u64, 30u64] {
        let delay = Duration::from_millis(delay_ms);

        // Workflow 1: Gmail Triage & Filter
        let gmail_server = MockServer::start().await;
        mount_gmail_mocks(&gmail_server, delay).await;
        for label in labels {
            let mode = match label {
                "classic" => "classic",
                "compact" => "compact",
                _ => server_mode_for(label),
            };
            let mode_arg = if mode == "code" { "code-js" } else { mode };
            let mut client = BenchClient::spawn(mode_arg, &gmail_server.uri());
            let tools_bytes = client.tools_list_bytes;
            let mut times = Vec::new();
            let (mut turns, mut http_reqs, mut req_bytes, mut resp_bytes) = (0, 0, 0, 0);

            for _ in 0..3 {
                let before = gmail_server.received_requests().await.unwrap().len();
                let (mut rb, mut sb, mut t) = (0usize, 0usize, 0usize);

                let start = Instant::now();
                let final_out = match label {
                    "classic" => {
                        t += 1;
                        let list_txt = client.call_tracked(
                            "listMessages",
                            json!({ "maxResults": 15 }),
                            &mut rb,
                            &mut sb,
                        );
                        let list_json: Value = serde_json::from_str(&list_txt).unwrap();
                        let ids: Vec<String> = list_json["messages"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .take(10)
                            .map(|m| m["id"].as_str().unwrap().to_string())
                            .collect();
                        let mut urgent = Vec::new();
                        for id in ids {
                            t += 1;
                            let msg_txt = client.call_tracked(
                                "getMessage",
                                json!({ "messageId": id, "format": "full" }),
                                &mut rb,
                                &mut sb,
                            );
                            let msg: Value = serde_json::from_str(&msg_txt).unwrap();
                            if msg["headers"]["subject"]
                                .as_str()
                                .unwrap_or("")
                                .contains("[URGENT]")
                            {
                                urgent.push(msg["id"].as_str().unwrap().to_string());
                            }
                        }
                        json!(urgent).to_string()
                    }
                    "compact" => {
                        t += 1;
                        let list_txt = client.call_tracked(
                            "callTool",
                            json!({ "name": "listMessages", "arguments": { "maxResults": 15 } }),
                            &mut rb,
                            &mut sb,
                        );
                        let list_json: Value = serde_json::from_str(&list_txt).unwrap();
                        let steps: Vec<Value> = list_json["messages"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .take(10)
                            .map(|m| {
                                let id = m["id"].as_str().unwrap();
                                json!({
                                    "id": id,
                                    "tool": "getMessage",
                                    "arguments": { "messageId": id, "format": "full" },
                                    "pickLinesMatching": "\"(id|from|subject|snippet)\":|URGENT"
                                })
                            })
                            .collect();
                        t += 1;
                        client.call_tracked("runBatch", json!({ "steps": steps }), &mut rb, &mut sb)
                    }
                    "code" => {
                        t += 1;
                        client.call_tracked(
                            "query",
                            json!({
                                "code": r#"
                                    const list = gws.callJson("listMessages", { maxResults: 15 });
                                    const urgent = [];
                                    for (let i = 0; i < 10; i++) {
                                        const id = list.messages[i].id;
                                        const msg = gws.callJson("getMessage", { messageId: id, format: "full" });
                                        if ((msg.headers.subject || "").includes("[URGENT]")) {
                                            urgent.push({
                                                id: msg.id,
                                                from: msg.headers.from,
                                                subject: msg.headers.subject,
                                                snippet: msg.snippet
                                            });
                                        }
                                    }
                                    return urgent;
                                "#
                            }),
                            &mut rb,
                            &mut sb,
                        )
                    }
                    "code-batch" => {
                        t += 1;
                        client.call_tracked(
                            "query",
                            json!({
                                "code": r#"
                                    const list = gws.callJson("listMessages", { maxResults: 15 });
                                    const calls = list.messages.slice(0, 10).map(m => ({
                                        tool: "getMessage",
                                        args: { messageId: m.id, format: "full" }
                                    }));
                                    const fetched = gws.batch(calls);
                                    const urgent = [];
                                    for (const item of fetched) {
                                        if (!item.ok) continue;
                                        const msg = JSON.parse(item.value);
                                        if ((msg.headers.subject || "").includes("[URGENT]")) {
                                            urgent.push({
                                                id: msg.id,
                                                from: msg.headers.from,
                                                subject: msg.headers.subject,
                                                snippet: msg.snippet
                                            });
                                        }
                                    }
                                    return urgent;
                                "#
                            }),
                            &mut rb,
                            &mut sb,
                        )
                    }
                    _ => unreachable!(),
                };
                let elapsed = start.elapsed().as_secs_f64() * 1000.0;
                for uid in URGENT_IDS {
                    assert!(
                        final_out.contains(uid),
                        "mode={label} missing {uid} in {final_out}"
                    );
                }
                times.push(elapsed);
                turns = t;
                req_bytes = rb;
                resp_bytes = sb;
                http_reqs = gmail_server.received_requests().await.unwrap().len() - before;
            }

            rows.push(BenchRow {
                workflow: "W1_gmail_triage",
                delay_ms,
                mode: label,
                turns,
                http_requests: http_reqs,
                tools_list_bytes: tools_bytes,
                request_bytes: req_bytes,
                response_bytes: resp_bytes,
                total_context_bytes: tools_bytes + req_bytes + resp_bytes,
                wall_ms: (median(times) * 100.0).round() / 100.0,
            });
        }
        drop(gmail_server);

        // Workflow 2: Drive + Docs -> Sheets Pipeline
        let docs_server = MockServer::start().await;
        mount_drive_docs_sheets_mocks(&docs_server, delay).await;
        for label in labels {
            let mode_arg = if label == "code" || label == "code-batch" {
                "code-js"
            } else {
                label
            };
            let mut client = BenchClient::spawn(mode_arg, &docs_server.uri());
            let tools_bytes = client.tools_list_bytes;
            let mut times = Vec::new();
            let (mut turns, mut http_reqs, mut req_bytes, mut resp_bytes) = (0, 0, 0, 0);

            for _ in 0..3 {
                let before = docs_server.received_requests().await.unwrap().len();
                let (mut rb, mut sb, mut t) = (0usize, 0usize, 0usize);

                let start = Instant::now();
                match label {
                    "classic" => {
                        t += 1;
                        let search_txt = client.call_tracked(
                            "searchDriveFiles",
                            json!({ "query": "Notes" }),
                            &mut rb,
                            &mut sb,
                        );
                        let search: Value = serde_json::from_str(&search_txt).unwrap();
                        let mut actions = Vec::new();
                        for file in search["files"].as_array().unwrap() {
                            if file["mimeType"] == "application/vnd.google-apps.document" {
                                t += 1;
                                let doc_txt = client.call_tracked(
                                    "readDocument",
                                    json!({ "documentId": file["id"] }),
                                    &mut rb,
                                    &mut sb,
                                );
                                actions.extend(extract_actions(&doc_txt));
                            }
                        }
                        t += 1;
                        let values: Vec<Value> = actions.into_iter().map(|a| json!([a])).collect();
                        client.call_tracked(
                            "appendRows",
                            json!({ "spreadsheetId": "sheet_123", "range": "Actions!A1", "values": values }),
                            &mut rb,
                            &mut sb,
                        );
                    }
                    "compact" => {
                        t += 1;
                        let search_txt = client.call_tracked(
                            "callTool",
                            json!({ "name": "searchDriveFiles", "arguments": { "query": "Notes" } }),
                            &mut rb,
                            &mut sb,
                        );
                        let search: Value = serde_json::from_str(&search_txt).unwrap();
                        let steps: Vec<Value> = search["files"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .filter(|f| f["mimeType"] == "application/vnd.google-apps.document")
                            .map(|f| {
                                json!({
                                    "id": f["id"],
                                    "tool": "readDocument",
                                    "arguments": { "documentId": f["id"] },
                                    "pickLinesMatching": "^ACTION:"
                                })
                            })
                            .collect();
                        t += 1;
                        let batch_txt = client.call_tracked(
                            "runBatch",
                            json!({ "steps": steps }),
                            &mut rb,
                            &mut sb,
                        );
                        let batch: Value = serde_json::from_str(&batch_txt).unwrap();
                        let mut values = Vec::new();
                        for res in batch["results"].as_array().unwrap() {
                            for line in extract_actions(res["output"].as_str().unwrap_or("")) {
                                values.push(json!([line]));
                            }
                        }
                        t += 1;
                        client.call_tracked(
                            "callTool",
                            json!({
                                "name": "appendRows",
                                "arguments": { "spreadsheetId": "sheet_123", "range": "Actions!A1", "values": values }
                            }),
                            &mut rb,
                            &mut sb,
                        );
                    }
                    "code" => {
                        t += 1;
                        client.call_tracked(
                            "execute",
                            json!({
                                "code": r#"
                                    const found = gws.callJson("searchDriveFiles", { query: "Notes" });
                                    const rows = [];
                                    for (const file of found.files) {
                                        if (file.mimeType === "application/vnd.google-apps.document") {
                                            const text = gws.docs.readDocument({ documentId: file.id });
                                            for (const line of text.split("\n")) {
                                                const t = line.trim();
                                                if (t.startsWith("ACTION:")) rows.push([t]);
                                            }
                                        }
                                    }
                                    return gws.sheets.appendRows({
                                        spreadsheetId: "sheet_123",
                                        range: "Actions!A1",
                                        values: rows
                                    });
                                "#
                            }),
                            &mut rb,
                            &mut sb,
                        );
                    }
                    "code-batch" => {
                        t += 1;
                        client.call_tracked(
                            "execute",
                            json!({
                                "code": r#"
                                    const found = gws.callJson("searchDriveFiles", { query: "Notes" });
                                    const docCalls = found.files
                                        .filter(f => f.mimeType === "application/vnd.google-apps.document")
                                        .map(f => ({ tool: "readDocument", args: { documentId: f.id } }));
                                    const docs = gws.batch(docCalls);
                                    const rows = [];
                                    for (const item of docs) {
                                        if (!item.ok) continue;
                                        for (const line of item.value.split("\n")) {
                                            const t = line.trim();
                                            if (t.startsWith("ACTION:")) rows.push([t]);
                                        }
                                    }
                                    return gws.sheets.appendRows({
                                        spreadsheetId: "sheet_123",
                                        range: "Actions!A1",
                                        values: rows
                                    });
                                "#
                            }),
                            &mut rb,
                            &mut sb,
                        );
                    }
                    _ => unreachable!(),
                }
                let elapsed = start.elapsed().as_secs_f64() * 1000.0;
                let all_reqs = docs_server.received_requests().await.unwrap();
                let run_reqs = &all_reqs[before..];
                verify_append_post(run_reqs);
                times.push(elapsed);
                turns = t;
                req_bytes = rb;
                resp_bytes = sb;
                http_reqs = run_reqs.len();
            }

            rows.push(BenchRow {
                workflow: "W2_drive_docs_sheets",
                delay_ms,
                mode: label,
                turns,
                http_requests: http_reqs,
                tools_list_bytes: tools_bytes,
                request_bytes: req_bytes,
                response_bytes: resp_bytes,
                total_context_bytes: tools_bytes + req_bytes + resp_bytes,
                wall_ms: (median(times) * 100.0).round() / 100.0,
            });
        }
        drop(docs_server);

        // Workflow 3: Single Simple Call (listEvents)
        let cal_server = MockServer::start().await;
        mount_calendar_mocks(&cal_server, delay).await;
        for label in ["classic", "compact", "code"] {
            let mode_arg = if label == "code" { "code-js" } else { label };
            let mut client = BenchClient::spawn(mode_arg, &cal_server.uri());
            let tools_bytes = client.tools_list_bytes;
            let mut times = Vec::new();
            let (mut http_reqs, mut req_bytes, mut resp_bytes) = (0, 0, 0);

            for _ in 0..5 {
                let before = cal_server.received_requests().await.unwrap().len();
                let (mut rb, mut sb) = (0usize, 0usize);

                let start = Instant::now();
                let out = match label {
                    "classic" => client.call_tracked(
                        "listEvents",
                        json!({ "maxResults": 10 }),
                        &mut rb,
                        &mut sb,
                    ),
                    "compact" => client.call_tracked(
                        "callTool",
                        json!({ "name": "listEvents", "arguments": { "maxResults": 10 } }),
                        &mut rb,
                        &mut sb,
                    ),
                    "code" => client.call_tracked(
                        "query",
                        json!({ "code": r#"return gws.calendar.listEvents({ maxResults: 10 });"# }),
                        &mut rb,
                        &mut sb,
                    ),
                    _ => unreachable!(),
                };
                let elapsed = start.elapsed().as_secs_f64() * 1000.0;
                assert!(out.contains("Team Sync #5"));
                times.push(elapsed);
                req_bytes = rb;
                resp_bytes = sb;
                http_reqs = cal_server.received_requests().await.unwrap().len() - before;
            }

            rows.push(BenchRow {
                workflow: "W3_list_events",
                delay_ms,
                mode: label,
                turns: 1,
                http_requests: http_reqs,
                tools_list_bytes: tools_bytes,
                request_bytes: req_bytes,
                response_bytes: resp_bytes,
                total_context_bytes: tools_bytes + req_bytes + resp_bytes,
                wall_ms: (median(times) * 100.0).round() / 100.0,
            });
        }
        drop(cal_server);
    }

    println!("| Workflow | Delay (ms) | Mode | Turns | HTTP | tools/list (B) | Req (B) | Resp (B) | Total Ctx (B) | Wall (ms) |");
    println!("|---|---:|---|---:|---:|---:|---:|---:|---:|---:|");
    for r in &rows {
        println!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {:.2} |",
            r.workflow,
            r.delay_ms,
            r.mode,
            r.turns,
            r.http_requests,
            r.tools_list_bytes,
            r.request_bytes,
            r.response_bytes,
            r.total_context_bytes,
            r.wall_ms
        );
    }
    println!("\nJSON_SUMMARY={}", serde_json::to_string(&rows).unwrap());
}
