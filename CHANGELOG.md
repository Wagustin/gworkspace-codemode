# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

<!-- nothing yet -->

## [0.1.1] - unreleased

### Added

- crates.io package metadata.

### Changed

- `insertImage` validates local files before anything is uploaded or shared.
- The release workflow publishes only when every build succeeded.

### Removed

- Unused `insta` dev-dependency.

### Fixed

- Line endings are normalized in table and text edits.
- `mailto:` links for email autolinks.
- Sheet names are quoted in A1 ranges.
- Calendar authentication errors.
- Auth and download guards.
- Install paths and steps in the docs and the Windows installer.

## [0.1.0] - 2026-12-09

Initial release: Rust port of @a-bonus/google-docs-mcp 2.1.2 with 131 tools, prebuilt binaries for Linux, macOS and Windows, install scripts.

[0.1.0]: https://github.com/Wagustin/gworkspace-mcp/releases/tag/v0.1.0
[0.1.1]: https://github.com/Wagustin/gworkspace-mcp/compare/v0.1.0...main
