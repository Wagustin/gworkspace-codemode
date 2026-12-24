use crate::auth;
use crate::error::Result;
use crate::mode::ServerMode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthOptions {
    pub profile: Option<String>,
    pub no_browser: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Serve { mode: Option<ServerMode> },
    Help,
    Version,
    Auth(AuthOptions),
}

pub fn parse_args<I, S>(args: I) -> std::result::Result<Command, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut iter = args.into_iter().map(Into::into);
    let Some(first) = iter.next() else {
        return Ok(Command::Serve { mode: None });
    };

    match first.as_str() {
        "--help" | "-h" => {
            if let Some(extra) = iter.next() {
                return Err(format!(
                    "Unexpected argument after {first}: {extra}\nRun `gworkspace-codemode --help` for usage."
                ));
            }
            Ok(Command::Help)
        }
        "--version" | "-V" => {
            if let Some(extra) = iter.next() {
                return Err(format!(
                    "Unexpected argument after {first}: {extra}\nRun `gworkspace-codemode --help` for usage."
                ));
            }
            Ok(Command::Version)
        }
        "auth" => parse_auth_args(iter),
        "--mode" => parse_serve_args(first, iter),
        _ if first.starts_with("--mode=") => parse_serve_args(first, iter),
        other => Err(format!(
            "Unknown argument: {other}\nRun `gworkspace-codemode --help` for usage."
        )),
    }
}

fn parse_serve_args(
    first: String,
    mut iter: impl Iterator<Item = String>,
) -> std::result::Result<Command, String> {
    let mut mode = None;
    let mut pending = Some(first);
    while let Some(arg) = pending.take().or_else(|| iter.next()) {
        match arg.as_str() {
            "--mode" => {
                let Some(value) = iter.next() else {
                    return Err("Missing value for --mode.".to_string());
                };
                mode = Some(ServerMode::parse(Some(&value)).map_err(|e| e.to_string())?);
            }
            _ if arg.starts_with("--mode=") => {
                let value = &arg["--mode=".len()..];
                mode = Some(ServerMode::parse(Some(value)).map_err(|e| e.to_string())?);
            }
            other => {
                return Err(format!(
                    "Unknown argument: {other}\nRun `gworkspace-codemode --help` for usage."
                ));
            }
        }
    }
    Ok(Command::Serve { mode })
}

fn parse_auth_args(mut iter: impl Iterator<Item = String>) -> std::result::Result<Command, String> {
    let mut opts = AuthOptions {
        profile: None,
        no_browser: false,
    };

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--help" | "-h" => return Ok(Command::Help),
            "--no-browser" => opts.no_browser = true,
            "--profile" => {
                let Some(value) = iter.next() else {
                    return Err("Missing value for --profile.".to_string());
                };
                validate_profile_flag(&value)?;
                opts.profile = Some(value);
            }
            _ if arg.starts_with("--profile=") => {
                let value = &arg["--profile=".len()..];
                validate_profile_flag(value)?;
                opts.profile = Some(value.to_string());
            }
            other => {
                return Err(format!(
                    "Unknown argument for auth: {other}\nRun `gworkspace-codemode --help` for usage."
                ));
            }
        }
    }

    Ok(Command::Auth(opts))
}

fn validate_profile_flag(value: &str) -> std::result::Result<(), String> {
    if !auth::is_valid_profile(value) {
        return Err(
            "Invalid --profile value: must contain only alphanumeric characters, hyphens, or underscores."
                .to_string(),
        );
    }
    Ok(())
}

pub fn print_version() {
    println!("gworkspace-codemode {}", env!("CARGO_PKG_VERSION"));
}

pub fn print_help() {
    println!(
        "\
gworkspace-codemode {}
Code Mode MCP server for Google Workspace (Docs, Sheets, Drive, Gmail, Calendar, Apps Script)

Usage:
  gworkspace-codemode [--mode MODE]      Start the stdio MCP server
  gworkspace-codemode auth [OPTIONS]     Run interactive OAuth 2.0 loopback login
  gworkspace-codemode --help             Show this help message
  gworkspace-codemode --version          Show version information

Server options:
  --mode MODE       code / code-js (default), compact, or classic

Auth options:
  --profile NAME    Store token under a named profile subdirectory
  --no-browser      Print the consent URL without opening a browser

Environment variables (legacy GWMCP_* aliases still accepted):
  GWCM_MODE                     Default server mode (code, code-js, compact, classic)
  GWCM_TOOLS                    Comma-separated service/tool filter (supports -exclude)
  GWCM_READ_ONLY                Set to 1/true to expose only read-only tools
  GWCM_MAX_CALLS                Max tool calls per script (default 32, range 1..=100)
  GWCM_GMAIL_UNITS_PER_MIN      Gmail quota units per minute for this process (default 5000)
  GWCM_SCRIPT_TIMEOUT_SECS      Max script runtime in seconds (default 60, range 1..=300)
  GWCM_MAX_OUTPUT_BYTES         Max script output bytes (default 524288, range 4096..=2097152)
  GWCM_LOG                      Set to debug for stderr diagnostic logs
  GWCM_OOM_SCORE_ADJ            Linux oom_score_adj for the server (default 1000, 0 = inherit)
  GOOGLE_CLIENT_ID              OAuth 2.0 client ID (or use credentials.json)
  GOOGLE_CLIENT_SECRET          OAuth 2.0 client secret (or use credentials.json)
  GOOGLE_MCP_PROFILE            Default profile name
  GMAIL_ATTACHMENT_ROOTS        Allowed directories for Gmail attachments
  GOOGLE_DOCS_MCP_DOWNLOAD_ROOTS  Allowed directories for Drive downloads",
        env!("CARGO_PKG_VERSION")
    );
}

pub async fn run_auth(opts: AuthOptions) -> Result<()> {
    auth::run_oauth_login(opts.profile.as_deref(), opts.no_browser).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_args_handles_serve_help_version_and_auth_flags() {
        assert_eq!(
            parse_args::<[&str; 0], &str>([]).unwrap(),
            Command::Serve { mode: None }
        );
        assert_eq!(
            parse_args(["--mode", "compact"]).unwrap(),
            Command::Serve {
                mode: Some(ServerMode::Compact)
            }
        );
        assert_eq!(
            parse_args(["--mode=classic"]).unwrap(),
            Command::Serve {
                mode: Some(ServerMode::Classic)
            }
        );
        assert_eq!(parse_args(["--help"]).unwrap(), Command::Help);
        assert_eq!(parse_args(["-h"]).unwrap(), Command::Help);
        assert_eq!(parse_args(["auth", "--help"]).unwrap(), Command::Help);
        assert_eq!(parse_args(["--version"]).unwrap(), Command::Version);
        assert_eq!(parse_args(["-V"]).unwrap(), Command::Version);

        assert_eq!(
            parse_args(["auth"]).unwrap(),
            Command::Auth(AuthOptions {
                profile: None,
                no_browser: false,
            })
        );
        assert_eq!(
            parse_args(["auth", "--profile", "work", "--no-browser"]).unwrap(),
            Command::Auth(AuthOptions {
                profile: Some("work".to_string()),
                no_browser: true,
            })
        );
        assert_eq!(
            parse_args(["auth", "--no-browser", "--profile=personal_1"]).unwrap(),
            Command::Auth(AuthOptions {
                profile: Some("personal_1".to_string()),
                no_browser: true,
            })
        );
    }

    #[test]
    fn parse_args_rejects_invalid_flags_and_profiles() {
        assert!(parse_args(["--unknown"]).is_err());
        assert!(parse_args(["serve"]).is_err());
        assert!(parse_args(["--version", "extra"]).is_err());
        assert!(parse_args(["auth", "--profile"]).is_err());
        assert!(parse_args(["auth", "--profile="]).is_err());
        assert!(parse_args(["auth", "--profile", "../bad"]).is_err());
        assert!(parse_args(["auth", "--bogus"]).is_err());
    }
}
