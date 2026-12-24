<p align="center">
  <img src="assets/hero.svg" width="100%" alt="Animated example: gworkspace-codemode edits a Google Doc in place in a single Code Mode turn. The paragraph date October becomes September, the table cell 40k becomes 42k, and the link draft-spec-v2 becomes final-spec. A side panel labeled CODE MODE · 1 TURN lists the execute(js) to batchUpdate requests and ends with 200 OK, documentId unchanged, while the URL stays the same.">
</p>

<p align="center">
  <strong>gworkspace-codemode</strong> — a local Code Mode MCP server for Google Workspace, written in Rust.<br>
  One static binary (~10.3 MiB). <strong>3 MCP tools</strong> (`searchTools`, `query`, `execute`) backed by an embedded pure-Rust Boa JavaScript sandbox covering all <strong>131</strong> Google Workspace APIs.
</p>

<p align="center">
  <a href="https://github.com/Wagustin/gworkspace-codemode/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Wagustin/gworkspace-codemode/ci.yml?branch=main&style=flat-square&label=CI" alt="CI status"></a>
  <a href="https://github.com/Wagustin/gworkspace-codemode/releases/latest"><img src="https://img.shields.io/github/v/release/Wagustin/gworkspace-codemode?style=flat-square" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/license-MIT-1A1A1A?style=flat-square" alt="License: MIT">
  <img src="https://img.shields.io/badge/rust-stable-B5400F?style=flat-square" alt="Written in Rust, stable toolchain">
  <img src="https://img.shields.io/badge/MCP-stdio-1A1A1A?style=flat-square" alt="MCP transport: stdio">
  <img src="https://img.shields.io/badge/tools-3%20%E2%86%92%20131-1A1A1A?style=flat-square" alt="3 Code Mode tools covering 131 Workspace APIs">
  <img src="https://img.shields.io/badge/platforms-Linux%20%7C%20macOS%20%7C%20Windows-6B6964?style=flat-square" alt="Platforms: Linux, macOS, Windows">
</p>

[![M8ven Score](https://m8ven.ai/badge/mcp/wagustin-gworkspace-mcp-6avqgm?v=1b715f0c91ed15c0d1cf412301b377ee)](https://m8ven.ai/mcp/wagustin-gworkspace-mcp-6avqgm?s=readme)

## What it is

`gworkspace-codemode` gives AI agents working access to Google Docs, Sheets, Drive, Gmail, Calendar and Apps Script through the [Model Context Protocol](https://modelcontextprotocol.io/) — without dumping 148 KB of JSON schemas into every conversation or dragging raw email bodies and multi-page documents through the model's context window.

Your MCP client spawns a single local Rust binary over stdio. Instead of 131 separate tool definitions, the default **Code Mode** exposes just 3 tools:

- **`searchTools`** — discover enabled Workspace tools with compact TypeScript-style declarations (`format: "ts"`, default) or raw JSON schemas (`format: "json"`).
- **`query`** — run sandboxed read-only JavaScript (embedded pure-Rust [Boa](https://boajs.dev/) engine) that filters, joins, and summarizes data across Gmail, Drive, Docs, Sheets, Calendar and Apps Script in one turn.
- **`execute`** — run sandboxed read+write JavaScript pipelines (automatically omitted when `GWCM_READ_ONLY=1` is set).

No Node.js runtime. No hosted proxy or relay. Requests go straight from your machine to Google over HTTPS with your own OAuth token.

### Why 3 tools instead of 131 (or 2)?

- **Why 3 instead of 131:** sending 131 JSON schemas costs `148.7 KB` (~37k–48k tokens) every session before the first message. Code Mode collapses the MCP surface to 3 tools (`3.5 KB`, **−97.7%**) while keeping **all 131 APIs** callable inside the local JS sandbox.
- **Why 3 instead of 2 (`search` + `execute`):** splitting **`query`** (`readOnlyHint: true`, strictly limited to the 35 read-only APIs) from **`execute`** (`destructiveHint: true`, all 131 APIs) preserves MCP client permission UX — clients can auto-approve read-only scripts while still prompting before sending emails, editing Docs/Sheets, or deleting files.

> Upstream attribution: tool names and input schemas match [`@a-bonus/google-docs-mcp`](https://www.npmjs.com/package/@a-bonus/google-docs-mcp) v2.1.2 (131 tools). Existing tokens at `google-docs-mcp/token.json` keep working automatically with zero re-authentication.

<p align="center">
  <img src="assets/flow.svg" width="100%" alt="Diagram: on your machine, your agent (any MCP client) spawns the gworkspace-codemode binary and talks to it over stdio with JSON-RPC. The binary embeds a Rust + Boa JS sandbox exposing searchTools, query, and execute over 131 Google Workspace APIs, keeps token.json locally, and calls Google APIs over HTTPS with your OAuth credentials.">
</p>

## Measured benchmarks

<p align="center">
  <img src="assets/footprint.svg" width="100%" alt="Bar chart comparing Classic 131-tool MCP with gworkspace-codemode v0.2.0: tools/list context 148.7 KB vs 3.5 KB (−97.7%), Gmail triage context 185.6 KB vs 5.5 KB (−97.0%), Gmail triage wall time 399 ms vs 138 ms (2.9× faster), Drive+Docs to Sheets context 160.1 KB vs 4.9 KB (−96.9%), peak RSS memory 7.3 MB vs 3.8 MB (−48%).">
</p>

Head-to-head benchmark measured via `tests/code_mode_bench.rs` on the real `--release` binary over stdio against a local `wiremock` Google API server (median of 3 runs for W1/W2, 5 runs for W3; measured after `initialize` + `tools/list` warmup). Release binary size on macOS arm64: **10,753,120 bytes (10.3 MiB)**.

`tools/list` payload shrinks by **97.7%** (`148,725 B` in classic → `3,493 B` in Code Mode).

### 30 ms mock Google API RTT

| Workflow | Mode | Turns | HTTP | `tools/list` (B) | Req (B) | Resp (B) | Total Ctx (B) | Wall (ms) |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| **W1: Gmail triage** (15 listed, 10 full ~2.5 KB emails, return 3 `[URGENT]`) | `classic` | 11 | 26 | 148,725 | 773 | 36,148 | 185,646 | 399.30 |
| | `compact` | 2 | 26 | 3,498 | 1,598 | 16,125 | 21,221 | 399.96 |
| | `code` (seq JS) | 1 | 26 | 3,493 | 1,119 | 574 | 5,186 | 402.39 |
| | **`code-batch`** (`gws.batch`) | **1** | 26 | **3,493** | 1,418 | **574** | **5,485** | **137.93** |
| **W2: Drive + Docs → Sheets** (5 files, 3 docs ~3.5 KB, extract 6 `ACTION:` lines, append) | `classic` | 5 | 5 | 148,725 | 656 | 10,715 | 160,096 | 164.66 |
| | `compact` | 3 | 5 | 3,498 | 898 | 1,447 | 5,843 | 168.30 |
| | `code` (seq JS) | 1 | 5 | 3,493 | 1,205 | 85 | 4,783 | 166.39 |
| | **`code-batch`** (`gws.batch`) | **1** | 5 | **3,493** | 1,355 | **85** | **4,933** | **99.70** |
| **W3: Single call** (`listEvents`, 5 events) | `classic` | 1 | 1 | 148,725 | 51 | 3,919 | 152,695 | 33.28 |
| | `compact` | 1 | 1 | 3,498 | 83 | 3,919 | 7,500 | 32.74 |
| | `code` | 1 | 1 | 3,493 | 91 | 3,919 | 7,503 | 34.84 |

### 0 ms mock Google API delay (pure engine + IPC overhead)

| Workflow | Mode | Turns | Total Ctx (B) | Wall (ms) |
|---|---|---:|---:|---:|
| **W1: Gmail triage** | `classic` / `compact` / `code` / **`code-batch`** | 11 / 2 / 1 / **1** | 185,646 / 21,221 / 5,186 / **5,485** | 19.04 / 21.34 / 20.37 / **9.00** |
| **W2: Drive + Docs → Sheets** | `classic` / `compact` / `code` / **`code-batch`** | 5 / 3 / 1 / **1** | 160,096 / 5,843 / 4,783 / **4,933** | 7.10 / 7.04 / 7.60 / **4.85** |
| **W3: Single call** | `classic` / `compact` / `code` | 1 / 1 / 1 | 152,695 / 7,500 / 7,503 | 1.41 / 1.48 / 1.67 |

Reproduce anytime:

```bash
cargo test --release --test code_mode_bench --features mock-endpoints -- --ignored --nocapture
```

## One-turn JavaScript examples

**Google Sheets: read, compute totals, write back, and bold the summary row** (`execute`):

```js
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
```

**Gmail triage with parallel `gws.batch`** (`query`, up to 8 concurrent calls):

```js
const list = gws.callJson("listMessages", { maxResults: 15 });
const fetched = gws.batch(
  list.messages.slice(0, 10).map(m => ({ tool: "getMessage", args: { messageId: m.id, format: "full" } }))
);
return fetched
  .filter(r => r.ok)
  .map(r => JSON.parse(r.value))
  .filter(msg => (msg.headers.subject || "").includes("[URGENT]"))
  .map(msg => ({ id: msg.id, from: msg.headers.from, subject: msg.headers.subject, snippet: msg.snippet }));
```

**Drive + Docs → Sheets pipeline** (`execute`):

```js
const found = gws.callJson("searchDriveFiles", { query: "Notes" });
const docs = gws.batch(
  found.files
    .filter(f => f.mimeType === "application/vnd.google-apps.document")
    .map(f => ({ tool: "readDocument", args: { documentId: f.id } }))
);
const rows = [];
for (const item of docs) {
  if (!item.ok) continue;
  for (const line of item.value.split("\n")) {
    if (line.trim().startsWith("ACTION:")) rows.push([line.trim()]);
  }
}
return gws.sheets.appendRows({ spreadsheetId: "sheet_123", range: "Actions!A1", values: rows });
```

## Quickstart

You need a **Desktop app** OAuth client in your own Google Cloud project ([docs/SETUP-GOOGLE.md](docs/SETUP-GOOGLE.md)).

**1. Install**

Linux and macOS:

```bash
curl -fsSL https://raw.githubusercontent.com/Wagustin/gworkspace-codemode/main/scripts/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://raw.githubusercontent.com/Wagustin/gworkspace-codemode/main/scripts/install.ps1 | iex
```

From source:

```bash
cargo install --git https://github.com/Wagustin/gworkspace-codemode --locked gworkspace-codemode
```

See [docs/INSTALL.md](docs/INSTALL.md) for manual downloads, checksum verification, and macOS Gatekeeper notes.

**2. Authorize your Google account** (skip if migrating from `gworkspace-mcp` or `@a-bonus/google-docs-mcp` — existing `google-docs-mcp/token.json` files are loaded automatically):

```bash
export GOOGLE_CLIENT_ID="<client-id>.apps.googleusercontent.com"
export GOOGLE_CLIENT_SECRET="<client-secret>"
gworkspace-codemode auth
```

**3. Configure your MCP client** (more clients in [docs/CLIENTS.md](docs/CLIENTS.md)):

```json
{
  "mcpServers": {
    "google-workspace": {
      "command": "gworkspace-codemode",
      "env": {
        "GOOGLE_CLIENT_ID": "<client-id>.apps.googleusercontent.com",
        "GOOGLE_CLIENT_SECRET": "<client-secret>"
      }
    }
  }
}
```

### Modes

| Mode | Flag / Env | Tools exposed |
|---|---|---|
| **Code Mode (default)** | `--mode code` / `GWCM_MODE=code-js` | `searchTools`, `query`, `execute` (omits `execute` when read-only) |
| **Compact** | `--mode compact` / `GWCM_MODE=compact` | `searchTools`, `callTool`, `runBatch` |
| **Classic** | `--mode classic` / `GWCM_MODE=classic` | All 131 individual Google Workspace tools |

### Zero-reauth migration

`gworkspace-codemode` reads tokens from `<config_dir>/gworkspace-codemode[/<profile>]/token.json` first and seamlessly falls back (read-only, without moving or modifying) to `<config_dir>/google-docs-mcp[/<profile>]/token.json`. All legacy `GWMCP_*` environment variables (`GWMCP_MODE`, `GWMCP_TOOLS`, `GWMCP_READ_ONLY`, `GWMCP_LOG`, `GWMCP_API_BASE`) are still accepted as fallbacks when the corresponding `GWCM_*` variable is unset.

## Configuration & security

| Variable | Default | Purpose |
|---|---|---|
| `GWCM_MODE` | `code-js` | `code` / `code-js`, `compact`, or `classic` (legacy alias: `GWMCP_MODE`) |
| `GWCM_TOOLS` | all 131 | Comma-separated allow/deny filter, e.g. `gmail,calendar,-sendEmail` (`GWMCP_TOOLS`) |
| `GWCM_READ_ONLY` | unset | Set to `1`/`true` to expose only the 35 read-only tools and omit `execute` (`GWMCP_READ_ONLY`) |
| `GWCM_MAX_CALLS` | `32` | Max tool calls per script (`1..=100`) |
| `GWCM_GMAIL_UNITS_PER_MIN` | `5000` | Gmail quota budget of this process (`200..=1200000`). Google allows 6,000 units per minute, user and project: split it between processes that share an account and OAuth project |
| `GWCM_SCRIPT_TIMEOUT_SECS` | `60` | Max wall-clock runtime per script (`1..=300`) |
| `GWCM_MAX_OUTPUT_BYTES` | `524288` | Max script output bytes, UTF-8 safe (`4096..=2097152`) |
| `GWCM_LOG` | unset | Set to `debug` for stderr diagnostic logs (`GWMCP_LOG`) |
| `GMAIL_ATTACHMENT_ROOTS` | unset (off) | Absolute directory allow-list for Gmail attachment uploads |
| `GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS` | cwd / off | Absolute directory allow-list for Drive/Gmail downloads |

Every JavaScript call runs inside a fresh Boa context (`loop_iteration_limit = 100_000`, `recursion_limit = 32`, `stack_size_limit = 256`) on a dedicated blocking thread with no filesystem, OS, or network APIs. `query` rejects any mutating or destructive tool (including inside `gws.batch` before a single call is sent). See [docs/SECURITY-MODEL.md](docs/SECURITY-MODEL.md) for the full threat model and guard details.

## All 131 tools

<p align="center">
  <img src="assets/tools.svg" width="100%" alt="Tool count overview across Docs, Sheets, Drive, Gmail, Calendar and Apps Script.">
</p>

See [docs/TOOLS.md](docs/TOOLS.md) for the full list of tools across Docs (48), Sheets (46), Drive (15), Gmail (14), Calendar (5), and Apps Script (3).

## License

MIT — see [LICENSE](LICENSE). Upstream license and attribution are in [LICENSE-UPSTREAM](LICENSE-UPSTREAM) and [NOTICE](NOTICE).
