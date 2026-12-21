//! Classification of the registered tools and the environment filter that
//! decides which of them an agent sees (`GWCM_TOOLS` / `GWMCP_TOOLS`,
//! `GWCM_READ_ONLY` / `GWMCP_READ_ONLY`).

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::tools::NAMES;

pub(crate) const SERVICES: &[(&str, &[&str])] = &[
    (
        "gmail",
        &[
            "listMessages",
            "getMessage",
            "listLabels",
            "triageInbox",
            "sendEmail",
            "createDraft",
            "downloadMessageAttachment",
            "trashMessage",
            "modifyMessageLabels",
            "listDrafts",
            "getDraft",
            "updateDraft",
            "sendDraft",
            "deleteDraft",
        ],
    ),
    (
        "calendar",
        &[
            "listEvents",
            "createEvent",
            "updateEvent",
            "deleteEvent",
            "quickAddEvent",
        ],
    ),
    (
        "drive",
        &[
            "searchDriveFiles",
            "listDriveFiles",
            "downloadFile",
            "createFolder",
            "renameFile",
            "setFilePermission",
            "listFolderContents",
            "getFolderInfo",
            "moveFile",
            "copyFile",
            "deleteFile",
            "createMarkdownFile",
            "readMarkdownFile",
            "updateMarkdownFile",
            "createDocumentFromTemplate",
        ],
    ),
    (
        "docs",
        &[
            "listDocuments",
            "getDocumentInfo",
            "createDocument",
            "readDocument",
            "replaceDocumentWithMarkdown",
            "appendMarkdown",
            "listTabs",
            "renameTab",
            "addTab",
            "appendText",
            "insertText",
            "deleteRange",
            "modifyText",
            "findAndReplace",
            "findElement",
            "listSuggestions",
            "manageSuggestions",
            "insertTable",
            "insertTableWithData",
            "insertPageBreak",
            "insertSectionBreak",
            "updateSectionStyle",
            "insertImage",
            "insertDateChip",
            "insertPerson",
            "insertRichLink",
            "listSmartChips",
            "cloneTable",
            "listDocumentTables",
            "getTableStructure",
            "findSectionsByHeading",
            "replaceTableRowData",
            "deleteTableRows",
            "applyTextStyle",
            "batchApplyTextStyle",
            "applyParagraphStyle",
            "updateTableCellStyle",
            "updateTableBorders",
            "updateTableColumnWidth",
            "updateTableRowStyle",
            "listComments",
            "getComment",
            "addComment",
            "replyToComment",
            "resolveComment",
            "deleteComment",
            "replaceRangeWithMarkdown",
            "searchDocuments",
        ],
    ),
    (
        "sheets",
        &[
            "listSpreadsheets",
            "getSpreadsheetInfo",
            "createSpreadsheet",
            "readSpreadsheet",
            "writeSpreadsheet",
            "batchWrite",
            "appendRows",
            "clearRange",
            "addSheet",
            "deleteSheet",
            "renameSheet",
            "duplicateSheet",
            "copySheetTo",
            "insertRows",
            "deleteRows",
            "formatCells",
            "readCellFormat",
            "copyFormatting",
            "freezeRowsAndColumns",
            "setColumnWidths",
            "autoResizeColumns",
            "autoResizeRows",
            "setRowHeights",
            "setCellBorders",
            "protectRange",
            "getConditionalFormatting",
            "deleteConditionalFormatting",
            "setDropdownValidation",
            "addConditionalFormatting",
            "groupRows",
            "ungroupAllRows",
            "createSheetsComment",
            "createSheetsCellNote",
            "listSheetsComments",
            "getSheetsComment",
            "replyToSheetsComment",
            "resolveSheetsComment",
            "deleteSheetsComment",
            "createTable",
            "listTables",
            "getTable",
            "deleteTable",
            "updateTableRange",
            "appendTableRows",
            "insertChart",
            "deleteChart",
        ],
    ),
    (
        "script",
        &[
            "createAppsScriptProject",
            "getAppsScriptContent",
            "updateAppsScriptContent",
        ],
    ),
];

const READ_ONLY: &[&str] = &[
    "listMessages",
    "getMessage",
    "listLabels",
    "triageInbox",
    "listDrafts",
    "getDraft",
    "listEvents",
    "searchDriveFiles",
    "listDriveFiles",
    "listFolderContents",
    "getFolderInfo",
    "readMarkdownFile",
    "listDocuments",
    "getDocumentInfo",
    "readDocument",
    "searchDocuments",
    "listTabs",
    "findElement",
    "listSuggestions",
    "listSmartChips",
    "listDocumentTables",
    "getTableStructure",
    "findSectionsByHeading",
    "listComments",
    "getComment",
    "listSpreadsheets",
    "getSpreadsheetInfo",
    "readSpreadsheet",
    "readCellFormat",
    "getConditionalFormatting",
    "listSheetsComments",
    "getSheetsComment",
    "listTables",
    "getTable",
    "getAppsScriptContent",
];

const DESTRUCTIVE: &[&str] = &[
    "deleteEvent",
    "deleteRange",
    "deleteTableRows",
    "deleteComment",
    "deleteFile",
    "clearRange",
    "deleteSheet",
    "deleteRows",
    "deleteConditionalFormatting",
    "ungroupAllRows",
    "deleteSheetsComment",
    "deleteTable",
    "deleteChart",
    "trashMessage",
    "deleteDraft",
    "sendEmail",
    "sendDraft",
    "setFilePermission",
    "replaceDocumentWithMarkdown",
    "replaceRangeWithMarkdown",
    "replaceTableRowData",
    "updateAppsScriptContent",
    "updateMarkdownFile",
    "manageSuggestions",
    "writeSpreadsheet",
    "batchWrite",
    "findAndReplace",
    "updateEvent",
    "updateDraft",
];

/// Write tools for which a repeated call with the same arguments has no
/// additional effect (MCP `idempotentHint`). Read-only tools are idempotent
/// too. Tools that insert, append, create, toggle, send, notify or address
/// content by shifting indices are deliberately left out.
const IDEMPOTENT_WRITES: &[&str] = &[
    // gmail
    "trashMessage",
    "modifyMessageLabels",
    "updateDraft",
    "deleteDraft",
    // calendar
    "updateEvent",
    "deleteEvent",
    // drive
    "renameFile",
    "moveFile",
    "deleteFile",
    // docs
    "renameTab",
    "replaceDocumentWithMarkdown",
    "replaceTableRowData",
    "applyTextStyle",
    "batchApplyTextStyle",
    "applyParagraphStyle",
    "updateTableCellStyle",
    "updateTableBorders",
    "updateTableColumnWidth",
    "updateTableRowStyle",
    "resolveComment",
    "deleteComment",
    // sheets
    "writeSpreadsheet",
    "batchWrite",
    "clearRange",
    "deleteSheet",
    "renameSheet",
    "formatCells",
    "copyFormatting",
    "freezeRowsAndColumns",
    "setColumnWidths",
    "autoResizeColumns",
    "autoResizeRows",
    "setRowHeights",
    "setCellBorders",
    "setDropdownValidation",
    "ungroupAllRows",
    "createSheetsCellNote",
    "resolveSheetsComment",
    "deleteSheetsComment",
    "deleteTable",
    "updateTableRange",
    "deleteChart",
    // script
    "updateAppsScriptContent",
];

/// Service a tool belongs to, or `None` for an unknown name.
pub fn service_of(name: &str) -> Option<&'static str> {
    SERVICES
        .iter()
        .find(|(_, names)| names.contains(&name))
        .map(|(service, _)| *service)
}

pub fn is_read_only(name: &str) -> bool {
    READ_ONLY.contains(&name)
}

pub fn is_destructive(name: &str) -> bool {
    DESTRUCTIVE.contains(&name)
}

/// `true` if repeating the call with the same arguments has no additional
/// effect: every read-only tool, plus the writes in `IDEMPOTENT_WRITES`.
pub fn is_idempotent(name: &str) -> bool {
    is_read_only(name) || IDEMPOTENT_WRITES.contains(&name)
}

/// The set of tools exposed by `tools/list` and callable through `tools/call`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toolset {
    enabled: BTreeSet<&'static str>,
}

impl Toolset {
    pub fn all() -> Self {
        Self {
            enabled: NAMES.iter().copied().collect(),
        }
    }

    pub fn is_enabled(&self, name: &str) -> bool {
        self.enabled.contains(name)
    }

    pub fn len(&self) -> usize {
        self.enabled.len()
    }

    pub fn is_empty(&self) -> bool {
        self.enabled.is_empty()
    }

    /// Returns `true` if at least one enabled tool can mutate state.
    pub fn has_write_tools(&self) -> bool {
        self.enabled.iter().any(|name| !is_read_only(name))
    }

    /// Returns `true` if at least one enabled tool is classified as destructive.
    pub fn has_destructive_tools(&self) -> bool {
        self.enabled.iter().any(|name| is_destructive(name))
    }

    /// Builds a toolset from the raw values of `GWMCP_TOOLS` and `GWMCP_READ_ONLY`.
    pub fn parse(tools: Option<&str>, read_only: Option<&str>) -> Result<Self> {
        let tokens: Vec<&str> = tools
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .collect();

        let (excluded, included): (Vec<&str>, Vec<&str>) =
            tokens.iter().copied().partition(|t| t.starts_with('-'));
        let excluded: Vec<&str> = excluded.into_iter().map(|t| &t[1..]).collect();

        let mut enabled = BTreeSet::new();
        if included.is_empty() {
            enabled.extend(NAMES.iter().copied());
        } else {
            for token in &included {
                enabled.extend(expand(token)?);
            }
        }
        for token in &excluded {
            for name in expand(token)? {
                enabled.remove(name);
            }
        }

        if let Some(value) = read_only {
            let value = value.trim();
            if value.eq_ignore_ascii_case("1")
                || value.eq_ignore_ascii_case("true")
                || value.eq_ignore_ascii_case("yes")
            {
                enabled.retain(|name| is_read_only(name));
            } else if !(value.is_empty()
                || value.eq_ignore_ascii_case("0")
                || value.eq_ignore_ascii_case("false")
                || value.eq_ignore_ascii_case("no"))
            {
                return Err(Error::User(format!(
                    "GWMCP_READ_ONLY: expected 1, true, yes, 0, false, no or empty; got \"{value}\"."
                )));
            }
        }

        if enabled.is_empty() {
            return Err(Error::User(
                "GWMCP_TOOLS and GWMCP_READ_ONLY leave no tools enabled.".to_string(),
            ));
        }
        Ok(Self { enabled })
    }

    pub fn from_env() -> Result<Self> {
        let tools = crate::util::env_var("GWCM_TOOLS", "GWMCP_TOOLS");
        let read_only = crate::util::env_var("GWCM_READ_ONLY", "GWMCP_READ_ONLY");
        Self::parse(tools.as_deref(), read_only.as_deref())
    }
}

/// Expands `all`, a service name or an exact tool name into tool names.
fn expand(token: &str) -> Result<Vec<&'static str>> {
    if token == "all" {
        return Ok(NAMES.to_vec());
    }
    let by_service: Vec<&'static str> = NAMES
        .iter()
        .copied()
        .filter(|name| service_of(name) == Some(token))
        .collect();
    if !by_service.is_empty() {
        return Ok(by_service);
    }
    match NAMES.iter().copied().find(|name| *name == token) {
        Some(name) => Ok(vec![name]),
        None => Err(Error::User(format!(
            "GWMCP_TOOLS: unknown service or tool \"{token}\". Services: gmail, calendar, drive, docs, sheets, script."
        ))),
    }
}

/// MCP tool annotations. All four hints are always explicit (the MCP
/// defaults are `readOnlyHint: false`, `destructiveHint: true`,
/// `idempotentHint: false`, `openWorldHint: true`), so clients never have to
/// guess. Every tool talks to Google APIs, hence `openWorldHint: true`.
pub fn annotations_for(name: &str) -> Value {
    json!({
        "readOnlyHint": is_read_only(name),
        "destructiveHint": is_destructive(name),
        "idempotentHint": is_idempotent(name),
        "openWorldHint": true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_has_exactly_one_service() {
        for name in NAMES {
            assert!(service_of(name).is_some(), "no service for {name}");
        }
        let count = |svc: &str| NAMES.iter().filter(|n| service_of(n) == Some(svc)).count();
        assert_eq!(count("gmail"), 14);
        assert_eq!(count("calendar"), 5);
        assert_eq!(count("drive"), 15);
        assert_eq!(count("docs"), 48);
        assert_eq!(count("sheets"), 46);
        assert_eq!(count("script"), 3);
        assert_eq!(SERVICES.iter().map(|(_, n)| n.len()).sum::<usize>(), 131);
    }

    #[test]
    fn read_only_and_destructive_sets() {
        assert_eq!(NAMES.iter().filter(|n| is_read_only(n)).count(), 35);
        assert_eq!(NAMES.iter().filter(|n| is_destructive(n)).count(), 29);
        for name in NAMES {
            assert!(
                !(is_read_only(name) && is_destructive(name)),
                "{name} is both read-only and destructive"
            );
        }
    }

    #[test]
    fn idempotent_writes_are_known_write_tools() {
        for name in IDEMPOTENT_WRITES {
            assert!(NAMES.contains(name), "{name} is not a registered tool");
            assert!(!is_read_only(name), "{name} is read-only; list only writes");
        }
        for name in [
            "sendEmail",
            "sendDraft",
            "appendRows",
            "insertText",
            "deleteRows",
        ] {
            assert!(!is_idempotent(name), "{name} must not be idempotent");
        }
    }

    #[test]
    fn parse_defaults_to_all() {
        assert_eq!(Toolset::parse(None, None).unwrap(), Toolset::all());
        assert_eq!(
            Toolset::parse(Some(" , "), Some("")).unwrap(),
            Toolset::all()
        );
    }

    #[test]
    fn parse_tools_grammar() {
        assert_eq!(
            Toolset::parse(Some("gmail,calendar"), None).unwrap().len(),
            19
        );
        let minus = Toolset::parse(Some("all,-sendEmail,-setFilePermission"), None).unwrap();
        assert_eq!(minus.len(), 129);
        assert!(!minus.is_enabled("sendEmail"));
        assert_eq!(Toolset::parse(Some("-sendEmail"), None).unwrap().len(), 130);
        assert_eq!(
            Toolset::parse(Some("docs,readSpreadsheet"), None)
                .unwrap()
                .len(),
            49
        );
    }

    #[test]
    fn parse_read_only() {
        let ro = Toolset::parse(None, Some("1")).unwrap();
        assert_eq!(ro.len(), 35);
        assert!(!ro.is_enabled("sendEmail"));
        assert_eq!(
            Toolset::parse(Some("gmail"), Some("true")).unwrap().len(),
            6
        );
        assert_eq!(Toolset::parse(None, Some("0")).unwrap(), Toolset::all());
    }

    #[test]
    fn parse_errors() {
        assert!(Toolset::parse(Some("bogus"), None).is_err());
        assert!(Toolset::parse(None, Some("maybe")).is_err());
        assert!(Toolset::parse(Some("sendEmail"), Some("1")).is_err());
    }

    #[test]
    fn annotations_shape() {
        assert_eq!(
            annotations_for("listMessages"),
            json!({
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": true
            })
        );
        assert_eq!(annotations_for("sendEmail")["idempotentHint"], false);
        assert_eq!(annotations_for("renameFile")["idempotentHint"], true);
        for name in NAMES {
            let a = annotations_for(name);
            for hint in [
                "readOnlyHint",
                "destructiveHint",
                "idempotentHint",
                "openWorldHint",
            ] {
                assert!(a[hint].is_boolean(), "{name}: {hint} must be explicit");
            }
        }
        assert_eq!(annotations_for("sendEmail")["destructiveHint"], true);
        assert_eq!(annotations_for("createFolder")["destructiveHint"], false);
        assert_eq!(annotations_for("createFolder")["readOnlyHint"], false);
    }
}
