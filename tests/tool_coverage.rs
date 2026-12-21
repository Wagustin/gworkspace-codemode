//! One entry per registered Google Workspace tool, referenced by name.
//!
//! Pins each tool's service, read/write/destructive class and idempotency, and
//! checks for every tool that the golden `tools/list` describes it with a schema and all
//! four MCP hints, that `GWCM_READ_ONLY=1` blocks it unless it is read-only,
//! that Code Mode `query` refuses it unless it is read-only, and that calling
//! it with no arguments against a mock API fails cleanly (no panic, and no
//! write request is sent).

use std::sync::Arc;

use gworkspace_codemode::auth::Ctx;
use gworkspace_codemode::google::Endpoints;
use gworkspace_codemode::toolset::{self, Toolset};
use gworkspace_codemode::{compact, tools};
use serde_json::{json, Value};
use wiremock::MockServer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Read-only: allowed by `query` and by `GWCM_READ_ONLY=1`.
    Read,
    /// Mutates state; not destructive.
    Write,
    /// Mutates state and may destroy or overwrite data or send mail.
    Destructive,
}
use Kind::{Destructive, Read, Write};

/// (tool, service, kind, idempotent)
const TOOLS: &[(&str, &str, Kind, bool)] = &[
    ("listMessages", "gmail", Read, true),
    ("getMessage", "gmail", Read, true),
    ("listLabels", "gmail", Read, true),
    ("triageInbox", "gmail", Read, true),
    ("sendEmail", "gmail", Destructive, false),
    ("createDraft", "gmail", Write, false),
    ("downloadMessageAttachment", "gmail", Write, false),
    ("trashMessage", "gmail", Destructive, true),
    ("modifyMessageLabels", "gmail", Write, true),
    ("listDrafts", "gmail", Read, true),
    ("getDraft", "gmail", Read, true),
    ("updateDraft", "gmail", Destructive, true),
    ("sendDraft", "gmail", Destructive, false),
    ("deleteDraft", "gmail", Destructive, true),
    ("listEvents", "calendar", Read, true),
    ("createEvent", "calendar", Write, false),
    ("updateEvent", "calendar", Destructive, true),
    ("deleteEvent", "calendar", Destructive, true),
    ("quickAddEvent", "calendar", Write, false),
    ("searchDriveFiles", "drive", Read, true),
    ("listDriveFiles", "drive", Read, true),
    ("downloadFile", "drive", Write, false),
    ("createFolder", "drive", Write, false),
    ("renameFile", "drive", Write, true),
    ("setFilePermission", "drive", Destructive, false),
    ("listFolderContents", "drive", Read, true),
    ("getFolderInfo", "drive", Read, true),
    ("moveFile", "drive", Write, true),
    ("copyFile", "drive", Write, false),
    ("deleteFile", "drive", Destructive, true),
    ("createMarkdownFile", "drive", Write, false),
    ("readMarkdownFile", "drive", Read, true),
    ("updateMarkdownFile", "drive", Destructive, false),
    ("createDocumentFromTemplate", "drive", Write, false),
    ("listDocuments", "docs", Read, true),
    ("getDocumentInfo", "docs", Read, true),
    ("createDocument", "docs", Write, false),
    ("readDocument", "docs", Read, true),
    ("replaceDocumentWithMarkdown", "docs", Destructive, true),
    ("appendMarkdown", "docs", Write, false),
    ("listTabs", "docs", Read, true),
    ("renameTab", "docs", Write, true),
    ("addTab", "docs", Write, false),
    ("appendText", "docs", Write, false),
    ("insertText", "docs", Write, false),
    ("deleteRange", "docs", Destructive, false),
    ("modifyText", "docs", Write, false),
    ("findAndReplace", "docs", Destructive, false),
    ("findElement", "docs", Read, true),
    ("listSuggestions", "docs", Read, true),
    ("manageSuggestions", "docs", Destructive, false),
    ("insertTable", "docs", Write, false),
    ("insertTableWithData", "docs", Write, false),
    ("insertPageBreak", "docs", Write, false),
    ("insertSectionBreak", "docs", Write, false),
    ("updateSectionStyle", "docs", Write, false),
    ("insertImage", "docs", Write, false),
    ("insertDateChip", "docs", Write, false),
    ("insertPerson", "docs", Write, false),
    ("insertRichLink", "docs", Write, false),
    ("listSmartChips", "docs", Read, true),
    ("cloneTable", "docs", Write, false),
    ("listDocumentTables", "docs", Read, true),
    ("getTableStructure", "docs", Read, true),
    ("findSectionsByHeading", "docs", Read, true),
    ("replaceTableRowData", "docs", Destructive, true),
    ("deleteTableRows", "docs", Destructive, false),
    ("applyTextStyle", "docs", Write, true),
    ("batchApplyTextStyle", "docs", Write, true),
    ("applyParagraphStyle", "docs", Write, true),
    ("updateTableCellStyle", "docs", Write, true),
    ("updateTableBorders", "docs", Write, true),
    ("updateTableColumnWidth", "docs", Write, true),
    ("updateTableRowStyle", "docs", Write, true),
    ("listComments", "docs", Read, true),
    ("getComment", "docs", Read, true),
    ("addComment", "docs", Write, false),
    ("replyToComment", "docs", Write, false),
    ("resolveComment", "docs", Write, true),
    ("deleteComment", "docs", Destructive, true),
    ("replaceRangeWithMarkdown", "docs", Destructive, false),
    ("searchDocuments", "docs", Read, true),
    ("listSpreadsheets", "sheets", Read, true),
    ("getSpreadsheetInfo", "sheets", Read, true),
    ("createSpreadsheet", "sheets", Write, false),
    ("readSpreadsheet", "sheets", Read, true),
    ("writeSpreadsheet", "sheets", Destructive, true),
    ("batchWrite", "sheets", Destructive, true),
    ("appendRows", "sheets", Write, false),
    ("clearRange", "sheets", Destructive, true),
    ("addSheet", "sheets", Write, false),
    ("deleteSheet", "sheets", Destructive, true),
    ("renameSheet", "sheets", Write, true),
    ("duplicateSheet", "sheets", Write, false),
    ("copySheetTo", "sheets", Write, false),
    ("insertRows", "sheets", Write, false),
    ("deleteRows", "sheets", Destructive, false),
    ("formatCells", "sheets", Write, true),
    ("readCellFormat", "sheets", Read, true),
    ("copyFormatting", "sheets", Write, true),
    ("freezeRowsAndColumns", "sheets", Write, true),
    ("setColumnWidths", "sheets", Write, true),
    ("autoResizeColumns", "sheets", Write, true),
    ("autoResizeRows", "sheets", Write, true),
    ("setRowHeights", "sheets", Write, true),
    ("setCellBorders", "sheets", Write, true),
    ("protectRange", "sheets", Write, false),
    ("getConditionalFormatting", "sheets", Read, true),
    ("deleteConditionalFormatting", "sheets", Destructive, false),
    ("setDropdownValidation", "sheets", Write, true),
    ("addConditionalFormatting", "sheets", Write, false),
    ("groupRows", "sheets", Write, false),
    ("ungroupAllRows", "sheets", Destructive, true),
    ("createSheetsComment", "sheets", Write, false),
    ("createSheetsCellNote", "sheets", Write, true),
    ("listSheetsComments", "sheets", Read, true),
    ("getSheetsComment", "sheets", Read, true),
    ("replyToSheetsComment", "sheets", Write, false),
    ("resolveSheetsComment", "sheets", Write, true),
    ("deleteSheetsComment", "sheets", Destructive, true),
    ("createTable", "sheets", Write, false),
    ("listTables", "sheets", Read, true),
    ("getTable", "sheets", Read, true),
    ("deleteTable", "sheets", Destructive, true),
    ("updateTableRange", "sheets", Write, true),
    ("appendTableRows", "sheets", Write, false),
    ("insertChart", "sheets", Write, false),
    ("deleteChart", "sheets", Destructive, true),
    ("createAppsScriptProject", "script", Write, false),
    ("getAppsScriptContent", "script", Read, true),
    ("updateAppsScriptContent", "script", Destructive, true),
];

#[test]
fn table_covers_every_registered_tool_exactly_once() {
    assert_eq!(TOOLS.len(), tools::NAMES.len());
    for name in tools::NAMES {
        assert_eq!(
            TOOLS.iter().filter(|(n, ..)| *n == name).count(),
            1,
            "{name} must appear exactly once"
        );
    }
}

#[test]
fn each_tool_has_its_pinned_service_class_and_annotations() {
    let list: Value =
        serde_json::from_str(include_str!("../golden/tools_list.json")).expect("golden JSON");
    let listed = list["tools"].as_array().expect("tools array");
    for &(name, service, kind, idempotent) in TOOLS {
        assert_eq!(toolset::service_of(name), Some(service), "{name}: service");
        assert_eq!(
            toolset::is_read_only(name),
            kind == Read,
            "{name}: readOnly"
        );
        assert_eq!(
            toolset::is_destructive(name),
            kind == Destructive,
            "{name}: destructive"
        );
        assert_eq!(
            toolset::is_idempotent(name),
            idempotent,
            "{name}: idempotent"
        );

        let a = toolset::annotations_for(name);
        assert_eq!(a["readOnlyHint"], json!(kind == Read), "{name}");
        assert_eq!(a["destructiveHint"], json!(kind == Destructive), "{name}");
        assert_eq!(a["idempotentHint"], json!(idempotent), "{name}");
        assert_eq!(a["openWorldHint"], json!(true), "{name}");

        let def = listed
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("{name} missing from tools/list"));
        assert!(
            def["description"].as_str().is_some_and(|d| !d.is_empty()),
            "{name}: description"
        );
        assert_eq!(def["inputSchema"]["type"], "object", "{name}: inputSchema");
    }
}

#[test]
fn read_only_mode_enables_exactly_the_read_tools() {
    let ro = Toolset::parse(None, Some("1")).unwrap();
    for &(name, _, kind, _) in TOOLS {
        assert_eq!(ro.is_enabled(name), kind == Read, "{name}");
    }
    let all = Toolset::all();
    for &(name, ..) in TOOLS {
        assert!(all.is_enabled(name), "{name}");
        let without = Toolset::parse(Some(&format!("-{name}")), None).unwrap();
        assert!(!without.is_enabled(name), "{name}: GWCM_TOOLS=-{name}");
    }
}

#[tokio::test]
async fn each_tool_rejects_or_fails_cleanly_with_empty_arguments() {
    // The mock answers 404 to everything, so no tool can succeed, and no
    // request can leave the machine: endpoints point at the mock only.
    let server = MockServer::start().await;
    let ctx = Ctx::with_token(Endpoints::mock(&server.uri()), "test-token");
    for &(name, ..) in TOOLS {
        let res = tools::dispatch(&ctx, name, json!({})).await;
        assert!(
            res.is_err(),
            "{name} unexpectedly succeeded with empty arguments"
        );
    }
    // Write tools must reject empty arguments before any request: only
    // read-only list calls (which have no required parameters) reach the API.
    for req in server.received_requests().await.unwrap_or_default() {
        assert_eq!(
            req.method.as_str(),
            "GET",
            "a write was sent with empty arguments: {}",
            req.url.path()
        );
    }
}

#[tokio::test]
async fn read_only_mode_refuses_write_tools_before_any_request() {
    let server = MockServer::start().await;
    let ro = Toolset::parse(None, Some("1")).unwrap();
    let ctx =
        Arc::new(Ctx::with_token(Endpoints::mock(&server.uri()), "test-token").with_toolset(ro));
    for &(name, _, kind, _) in TOOLS {
        if kind == Read {
            continue;
        }
        let err = compact::dispatch(&ctx, "callTool", json!({ "name": name, "arguments": {} }))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("is disabled"), "{name}: {err}");
    }
    assert!(server
        .received_requests()
        .await
        .unwrap_or_default()
        .is_empty());
}

#[cfg(feature = "code-js")]
#[tokio::test]
async fn query_refuses_every_write_tool_and_exposes_every_read_tool() {
    let server = MockServer::start().await;
    let ctx = Arc::new(Ctx::with_token(
        Endpoints::mock(&server.uri()),
        "test-token",
    ));
    for &(name, service, kind, _) in TOOLS {
        let code = format!(
            "return [typeof gws.{service}.{name}, (function() {{ try {{ gws.call('{name}', {{}}); return 'called'; }} catch (e) {{ return String(e); }} }})()];"
        );
        let out = gworkspace_codemode::code_js::dispatch(
            Arc::clone(&ctx),
            "query",
            json!({ "code": code }),
        )
        .await
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        let v: Value = serde_json::from_str(&out).unwrap();
        if kind == Read {
            assert_eq!(v[0], "function", "{name} should be exposed to query");
        } else {
            assert_eq!(v[0], "undefined", "{name} must not be exposed to query");
            assert!(
                v[1].as_str().is_some_and(|s| s.contains("not read-only")),
                "{name}: {v}"
            );
        }
    }
    // Only read tools may have produced requests.
    for req in server.received_requests().await.unwrap_or_default() {
        assert_eq!(
            req.method.as_str(),
            "GET",
            "query sent a non-GET request: {}",
            req.url
        );
    }
}
