# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Security

- Code Mode scripts now stop on the blocking thread at the script deadline; before, nested loops across function calls kept burning CPU after the timeout error.
- On Linux the server raises its own `oom_score_adj` (default `1000`, `GWCM_OOM_SCORE_ADJ=0` keeps the inherited value) so a script that exhausts memory gets this process killed rather than its parent agent or system services.
- Google API paths with a `.` or `..` segment (also percent-encoded) are refused instead of being resolved to another API path.
- HTTP redirects are followed only to HTTPS `*.googleapis.com`, `*.googleusercontent.com` and `*.google.com` hosts (at most 5 hops).
- CI checkouts no longer persist the `GITHUB_TOKEN` in `.git/config`.

### Added

- Gmail quota limiter: at most `GWCM_GMAIL_UNITS_PER_MIN` units per minute (default 5,000 of the 6,000 Google allows) and 8 simultaneous Gmail requests per process. Reads leave a tenth of the budget for writes, and writes skip the pause that follows a rejection.

### Fixed

- A script that returned or passed an `undefined` value crashed the whole server.
- Google quota rejections (HTTP 403 with a quota reason, and 429) are reported as `[RATE_LIMITED]` with a retry hint instead of "Permission denied", in every service.
- A full Drive is reported as `[STORAGE_FULL]` instead of "Permission denied".
- `GET`, `PUT` and `DELETE` requests rejected with a 403 quota reason are retried with backoff.
- `listMessages` and `listDrafts` keep the items they fetched when some fetches fail, and list the rest under `incomplete`.
- `triageInbox` returns an error when every message fetch fails instead of an empty success, and marks partial results with `incomplete`.
- Incomplete results also add a separate text block to the MCP response, so a script cannot hide them.

### Changed

- `triageInbox` with `bodyExcerptLength: 0` fetches `metadata` instead of `full` messages, a third of the quota per message.
- Every tool in every mode carries explicit `readOnlyHint`, `destructiveHint`, `idempotentHint` and `openWorldHint` booleans.

## [0.2.0] - 2026-12-20

### Added

- **Rebranded to `gworkspace-codemode`** with Code Mode (`code-js`, powered by embedded pure-Rust Boa) enabled by default: exposes 3 tools (`searchTools`, `query`, `execute`) instead of 131 (`~98%` smaller `tools/list`).
- TypeScript-style declarations by default in `searchTools` (`format: "ts"` | `"json"`).
- JS host ergonomics: `gws.<service>.<tool>(args)`, `gws.call(name, args)` (with schema hints on validation errors), `gws.callJson(name, args)`, and parallel `gws.batch([...])` (alias `gws.all`) with up to 8 concurrent calls, upfront validation, and exact order preservation.
- Compact mode (`--mode compact` / `GWCM_MODE=compact`: `searchTools`, `callTool`, `runBatch`) and Classic mode (`--mode classic` / `GWCM_MODE=classic`: all 131 tools).
- Configurable sandbox limits: `GWCM_MAX_CALLS` (1..=100, default 32), `GWCM_SCRIPT_TIMEOUT_SECS` (1..=300, default 60), `GWCM_MAX_OUTPUT_BYTES` (4096..=2097152, default 524288).
- `GWCM_*` environment variables with backwards-compatible `GWMCP_*` fallback aliases (`GWCM_MODE`, `GWCM_TOOLS`, `GWCM_READ_ONLY`, `GWCM_LOG`, `GWCM_API_BASE`).
- Zero-migration token compatibility: primary config dir is `gworkspace-codemode/` with automatic read-only fallback to legacy `google-docs-mcp/token.json` (and profile subdirectories).

### Changed

- Tool diagnostics on stderr are written only when `GWCM_LOG=debug` (or legacy `GWMCP_LOG=debug`) is set.
- `Cargo.toml` package/binary renamed to `gworkspace-codemode`, version bumped to `0.2.0`.

## [0.1.1] - 2026-12-17

### Added

- `GWCM_TOOLS` and `GWCM_READ_ONLY` limit which tools are listed and callable. With `GWCM_READ_ONLY=1`, 35 of the 131 tools remain.
- Every tool in `tools/list` carries `readOnlyHint`, `destructiveHint` and `openWorldHint` annotations.
- Release workflow refuses a tag that does not match the `Cargo.toml` version; a workflow exercises the install scripts; `cargo audit` and Dependabot.
- crates.io package metadata and a minimum supported Rust version (1.88).

### Changed

- `getMessage` truncates the HTML body when a plain-text body is present (`body.htmlTruncated`).
- The server reports its name as `gworkspace-codemode`.
- HTTP 429 responses honor `Retry-After` (capped at 10 s) and back off longer.
- `insertImage` validates local files before anything is uploaded or shared.
- The release workflow publishes only when every build succeeded.

### Removed

- Unused `insta` dev-dependency; `libc` is now Unix-only.

### Fixed

- `downloadFile` never overwrites an existing file.
- `GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS` entries that contain the home directory are rejected.
- Secrets no longer appear in `Debug` output.
- Line endings are normalized in table and text edits.
- `mailto:` links for email autolinks.
- Sheet names are quoted in A1 ranges.
- Calendar authentication errors.
- Auth and download guards.
- Install paths and steps in the docs and the Windows installer.

## [0.1.0] - 2026-12-09

Initial release: Rust port of @a-bonus/google-docs-mcp 2.1.2 with 131 tools, prebuilt binaries for Linux, macOS and Windows, install scripts.

[0.1.0]: https://github.com/Wagustin/gworkspace-codemode/releases/tag/v0.1.0
[0.1.1]: https://github.com/Wagustin/gworkspace-codemode/compare/v0.1.0...v0.1.1
[0.2.0]: https://github.com/Wagustin/gworkspace-codemode/compare/v0.1.1...v0.2.0
