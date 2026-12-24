# MCP Client Configuration

`gworkspace-codemode` runs as a local stdio MCP server when invoked with no arguments. Before configuring a client, complete [SETUP-GOOGLE.md](SETUP-GOOGLE.md) and run `gworkspace-codemode auth` so `token.json` exists in your configuration directory.

## Environment variables

Every client entry below passes the same environment variables to the server:

| Variable | Required | Purpose |
|---|---|---|
| `GWCM_MODE` | No | Server mode: `code` / `code-js` (default), `compact`, or `classic` (legacy alias: `GWMCP_MODE`) |
| `GWCM_TOOLS` | No | Comma-separated service/tool allow/deny filter, e.g. `gmail,calendar,-sendEmail` (legacy alias: `GWMCP_TOOLS`) |
| `GWCM_READ_ONLY` | No | Set to `1`/`true` to expose only the 35 read-only tools and omit `execute` (legacy alias: `GWMCP_READ_ONLY`) |
| `GWCM_MAX_CALLS` | No | Max tool calls per script (default `32`, range `1..=100`) |
| `GWCM_GMAIL_UNITS_PER_MIN` | No | Gmail quota units per minute this process may spend (default `5000`, range `200..=1200000`); use about `2500` each for two agents on one account and OAuth project |
| `GWCM_SCRIPT_TIMEOUT_SECS` | No | Max script runtime in seconds (default `60`, range `1..=300`) |
| `GWCM_MAX_OUTPUT_BYTES` | No | Max script output bytes (default `524288`, range `4096..=2097152`) |
| `GWCM_LOG` | No | Set to `debug` for stderr tool diagnostics (legacy alias: `GWMCP_LOG`) |
| `GOOGLE_CLIENT_ID` | Yes (unless using `credentials.json`) | Desktop OAuth client ID |
| `GOOGLE_CLIENT_SECRET` | Yes (unless using `credentials.json`) | Desktop OAuth client secret |
| `GOOGLE_MCP_PROFILE` | No | Selects a profile subdirectory under the config directory for multiple accounts |
| `GMAIL_ATTACHMENT_ROOTS` | Optional | Path-delimited list of absolute directories from which Gmail drafts may read attachments. Disabled when unset. |
| `GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS` | Optional | Path-delimited list of directories where Drive files and Gmail attachments may be saved. |

Path list delimiter:
- Linux and macOS: `:` (colon), for example `/path/to/attachments:/path/to/other`
- Windows: `;` (semicolon), for example `C:\path\to\attachments;C:\path\to\other`

Security notes for path variables (enforced in `src/guards.rs` and `src/tools/gmail_attach.rs`):
- Entries in `GMAIL_ATTACHMENT_ROOTS` must be absolute paths and must not equal or contain your home directory.
- For `downloadMessageAttachment`, `GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS` must be set explicitly to one or more absolute directories that do not equal or contain your home directory.
- For `downloadFile`, if `GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS` is unset, the server falls back to its working directory, provided that directory does not contain your home directory.

## Binary path note

If `gworkspace-codemode` is on your shell `PATH` but a desktop GUI client cannot find it (common on macOS and Windows), replace `"gworkspace-codemode"` with the full path to the binary, such as `/home/<user>/.local/bin/gworkspace-codemode` on Linux, `/Users/<user>/.local/bin/gworkspace-codemode` on macOS, or `C:\\Users\\<user>\\AppData\\Local\\Programs\\gworkspace-codemode\\gworkspace-codemode.exe` on Windows.

---

## Claude Desktop

Config file location:
- macOS: `~/Library/Application Support/Claude/claude_desktop_config.json`
- Linux: `~/.config/Claude/claude_desktop_config.json`
- Windows: `%APPDATA%\Claude\claude_desktop_config.json`

### Linux / macOS

```json
{
  "mcpServers": {
    "google-workspace": {
      "command": "gworkspace-codemode",
      "env": {
        "GOOGLE_CLIENT_ID": "<client-id>.apps.googleusercontent.com",
        "GOOGLE_CLIENT_SECRET": "<client-secret>",
        "GMAIL_ATTACHMENT_ROOTS": "/path/to/attachments",
        "GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS": "/path/to/downloads"
      }
    }
  }
}
```

### Windows

```json
{
  "mcpServers": {
    "google-workspace": {
      "command": "C:\\Users\\<user>\\AppData\\Local\\Programs\\gworkspace-codemode\\gworkspace-codemode.exe",
      "env": {
        "GOOGLE_CLIENT_ID": "<client-id>.apps.googleusercontent.com",
        "GOOGLE_CLIENT_SECRET": "<client-secret>",
        "GMAIL_ATTACHMENT_ROOTS": "C:\\Users\\<user>\\Documents\\mcp-attachments",
        "GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS": "C:\\Users\\<user>\\Downloads\\mcp-downloads"
      }
    }
  }
}
```

Restart Claude Desktop after saving the file.

---

## Claude Code

Claude Code stores user-scoped servers in `~/.claude.json` (or `%USERPROFILE%\.claude.json` on Windows) and project-scoped servers in `.mcp.json`.

### Linux / macOS

```bash
claude mcp add google-workspace \
  --env GOOGLE_CLIENT_ID="<client-id>.apps.googleusercontent.com" \
  --env GOOGLE_CLIENT_SECRET="<client-secret>" \
  --env GMAIL_ATTACHMENT_ROOTS="/path/to/attachments" \
  --env GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS="/path/to/downloads" \
  -- gworkspace-codemode
```

### Windows (PowerShell)

```powershell
claude mcp add google-workspace `
  --env GOOGLE_CLIENT_ID="<client-id>.apps.googleusercontent.com" `
  --env GOOGLE_CLIENT_SECRET="<client-secret>" `
  --env GMAIL_ATTACHMENT_ROOTS="C:\Users\<user>\Documents\mcp-attachments" `
  --env GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS="C:\Users\<user>\Downloads\mcp-downloads" `
  -- C:\Users\<user>\AppData\Local\Programs\gworkspace-codemode\gworkspace-codemode.exe
```

If you installed with `-AddToPath`, you can use `-- gworkspace-codemode.exe` instead of the full path. Omit the `--env GMAIL_ATTACHMENT_ROOTS=...` or `--env GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS=...` flags if you do not need local attachment reads or downloads.

---

## Cursor

Config file location:
- Linux / macOS (global): `~/.cursor/mcp.json` (or `.cursor/mcp.json` in a project)
- Windows (global): `%USERPROFILE%\.cursor\mcp.json` (or `.cursor\mcp.json` in a project)

### Linux / macOS

```json
{
  "mcpServers": {
    "google-workspace": {
      "command": "gworkspace-codemode",
      "env": {
        "GOOGLE_CLIENT_ID": "<client-id>.apps.googleusercontent.com",
        "GOOGLE_CLIENT_SECRET": "<client-secret>",
        "GMAIL_ATTACHMENT_ROOTS": "/path/to/attachments",
        "GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS": "/path/to/downloads"
      }
    }
  }
}
```

### Windows

```json
{
  "mcpServers": {
    "google-workspace": {
      "command": "C:\\Users\\<user>\\AppData\\Local\\Programs\\gworkspace-codemode\\gworkspace-codemode.exe",
      "env": {
        "GOOGLE_CLIENT_ID": "<client-id>.apps.googleusercontent.com",
        "GOOGLE_CLIENT_SECRET": "<client-secret>",
        "GMAIL_ATTACHMENT_ROOTS": "C:\\Users\\<user>\\Documents\\mcp-attachments",
        "GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS": "C:\\Users\\<user>\\Downloads\\mcp-downloads"
      }
    }
  }
}
```

---

## VS Code

Config file location:
- Workspace: `.vscode/mcp.json`
- Linux (user): `~/.config/Code/User/mcp.json`
- macOS (user): `~/Library/Application Support/Code/User/mcp.json`
- Windows (user): `%APPDATA%\Code\User\mcp.json`

VS Code uses `"servers"` as the top-level key and `"type": "stdio"`.

### Linux / macOS

```json
{
  "servers": {
    "google-workspace": {
      "type": "stdio",
      "command": "gworkspace-codemode",
      "env": {
        "GOOGLE_CLIENT_ID": "<client-id>.apps.googleusercontent.com",
        "GOOGLE_CLIENT_SECRET": "<client-secret>",
        "GMAIL_ATTACHMENT_ROOTS": "/path/to/attachments",
        "GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS": "/path/to/downloads"
      }
    }
  }
}
```

### Windows

```json
{
  "servers": {
    "google-workspace": {
      "type": "stdio",
      "command": "C:\\Users\\<user>\\AppData\\Local\\Programs\\gworkspace-codemode\\gworkspace-codemode.exe",
      "env": {
        "GOOGLE_CLIENT_ID": "<client-id>.apps.googleusercontent.com",
        "GOOGLE_CLIENT_SECRET": "<client-secret>",
        "GMAIL_ATTACHMENT_ROOTS": "C:\\Users\\<user>\\Documents\\mcp-attachments",
        "GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS": "C:\\Users\\<user>\\Downloads\\mcp-downloads"
      }
    }
  }
}
```

---

## Codex CLI

Config file location:
- Linux / macOS: `~/.codex/config.toml`
- Windows: `%USERPROFILE%\.codex\config.toml`

### Linux / macOS

```toml
[mcp_servers.google-workspace]
command = "gworkspace-codemode"

[mcp_servers.google-workspace.env]
GOOGLE_CLIENT_ID = "<client-id>.apps.googleusercontent.com"
GOOGLE_CLIENT_SECRET = "<client-secret>"
GMAIL_ATTACHMENT_ROOTS = "/path/to/attachments"
GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS = "/path/to/downloads"
```

### Windows

```toml
[mcp_servers.google-workspace]
command = "C:\\Users\\<user>\\AppData\\Local\\Programs\\gworkspace-codemode\\gworkspace-codemode.exe"

[mcp_servers.google-workspace.env]
GOOGLE_CLIENT_ID = "<client-id>.apps.googleusercontent.com"
GOOGLE_CLIENT_SECRET = "<client-secret>"
GMAIL_ATTACHMENT_ROOTS = "C:\\Users\\<user>\\Documents\\mcp-attachments"
GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS = "C:\\Users\\<user>\\Downloads\\mcp-downloads"
```

---

## Gemini CLI

Config file location:
- Linux / macOS (global): `~/.gemini/settings.json` (or `.gemini/settings.json` in a project)
- Windows (global): `%USERPROFILE%\.gemini\settings.json` (or `.gemini\settings.json` in a project)

### Linux / macOS

```json
{
  "mcpServers": {
    "google-workspace": {
      "command": "gworkspace-codemode",
      "env": {
        "GOOGLE_CLIENT_ID": "<client-id>.apps.googleusercontent.com",
        "GOOGLE_CLIENT_SECRET": "<client-secret>",
        "GMAIL_ATTACHMENT_ROOTS": "/path/to/attachments",
        "GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS": "/path/to/downloads"
      }
    }
  }
}
```

### Windows

```json
{
  "mcpServers": {
    "google-workspace": {
      "command": "C:\\Users\\<user>\\AppData\\Local\\Programs\\gworkspace-codemode\\gworkspace-codemode.exe",
      "env": {
        "GOOGLE_CLIENT_ID": "<client-id>.apps.googleusercontent.com",
        "GOOGLE_CLIENT_SECRET": "<client-secret>",
        "GMAIL_ATTACHMENT_ROOTS": "C:\\Users\\<user>\\Documents\\mcp-attachments",
        "GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS": "C:\\Users\\<user>\\Downloads\\mcp-downloads"
      }
    }
  }
}
```

---

## Generic stdio client

For any MCP client that launches a local stdio server with a command, argument list, and environment map:

### Linux / macOS

```json
{
  "command": "gworkspace-codemode",
  "args": [],
  "env": {
    "GOOGLE_CLIENT_ID": "<client-id>.apps.googleusercontent.com",
    "GOOGLE_CLIENT_SECRET": "<client-secret>",
    "GOOGLE_MCP_PROFILE": "",
    "GMAIL_ATTACHMENT_ROOTS": "/path/to/attachments",
    "GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS": "/path/to/downloads"
  }
}
```

### Windows

```json
{
  "command": "C:\\Users\\<user>\\AppData\\Local\\Programs\\gworkspace-codemode\\gworkspace-codemode.exe",
  "args": [],
  "env": {
    "GOOGLE_CLIENT_ID": "<client-id>.apps.googleusercontent.com",
    "GOOGLE_CLIENT_SECRET": "<client-secret>",
    "GOOGLE_MCP_PROFILE": "",
    "GMAIL_ATTACHMENT_ROOTS": "C:\\Users\\<user>\\Documents\\mcp-attachments",
    "GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS": "C:\\Users\\<user>\\Downloads\\mcp-downloads"
  }
}
```

Omit `GOOGLE_MCP_PROFILE` (or leave it empty) to use the default profile, and omit `GMAIL_ATTACHMENT_ROOTS` / `GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS` if you do not want to allow local attachment or download paths.

### Manual JSON-RPC stdio check

The server speaks newline-delimited JSON-RPC 2.0 over stdin/stdout (supported MCP protocol versions: `2024-11-05`, `2025-03-26`, `2025-06-18`). You can verify handshake and tool registration by piping these lines to `gworkspace-codemode`:

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"manual-check","version":"0.1.0"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"ping"}
{"jsonrpc":"2.0","id":3,"method":"tools/list"}
```

## Limiting the tools an agent sees

Two optional environment variables control which tools `tools/list` advertises and `tools/call` accepts. Leave both unset to expose all 131 tools, which is the default.

- `GWCM_TOOLS`: comma-separated list. Each item is `all`, a service name, or an exact tool name. An item prefixed with `-` removes tools instead. If the list has no positive item, the server starts from all tools. Unknown items stop the server at startup.
- `GWCM_READ_ONLY`: `1`, `true` or `yes` keeps only read-only tools. `0`, `false`, `no` or an empty value does nothing.
- `GWCM_LOG=debug`: enables tool diagnostic messages on stderr.

Service names and their tool counts:

| Service | Tools | Notes |
| --- | --- | --- |
| `gmail` | 14 | |
| `calendar` | 5 | |
| `drive` | 15 | |
| `docs` | 48 | Includes `listDocuments`, `getDocumentInfo`, `createDocument` and `searchDocuments` |
| `sheets` | 46 | Includes `listSpreadsheets` |
| `script` | 3 | Apps Script projects |

Read-only example (no writes, sends or deletions):

```json
"env": { "GWCM_READ_ONLY": "1" }
```

Gmail and Calendar only:

```json
"env": { "GWCM_TOOLS": "gmail,calendar" }
```

Everything except sending email, sending drafts and changing sharing:

```json
"env": { "GWCM_TOOLS": "-sendEmail,-sendDraft,-setFilePermission" }
```

Every tool carries MCP `annotations` with all four hints set explicitly (`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint`). Clients that respect them ask for confirmation before running destructive tools.
