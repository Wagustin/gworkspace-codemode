# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- Tool diagnostics on stderr are written only when `GWMCP_LOG=debug` is set.

## [0.1.1] - 2026-12-17

### Added

- `GWMCP_TOOLS` and `GWMCP_READ_ONLY` limit which tools are listed and callable. With `GWMCP_READ_ONLY=1`, 35 of the 131 tools remain.
- Every tool in `tools/list` carries `readOnlyHint`, `destructiveHint` and `openWorldHint` annotations.
- Release workflow refuses a tag that does not match the `Cargo.toml` version; a workflow exercises the install scripts; `cargo audit` and Dependabot.
- crates.io package metadata and a minimum supported Rust version (1.88).

### Changed

- `getMessage` truncates the HTML body when a plain-text body is present (`body.htmlTruncated`).
- The server reports its name as `gworkspace-mcp`.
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

[0.1.0]: https://github.com/Wagustin/gworkspace-mcp/releases/tag/v0.1.0
[0.1.1]: https://github.com/Wagustin/gworkspace-mcp/compare/v0.1.0...v0.1.1
