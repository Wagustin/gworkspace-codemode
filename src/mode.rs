use crate::error::{Error, Result};

/// Tool-exposure and execution mode for the MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ServerMode {
    /// Exposes `searchTools`, `query`, and `execute` backed by Boa (JavaScript).
    #[cfg_attr(feature = "code-js", default)]
    CodeJs,
    /// Exposes `searchTools`, `callTool`, and `runBatch`.
    #[cfg_attr(not(feature = "code-js"), default)]
    Compact,
    /// Exposes all enabled Google Workspace tools individually.
    Classic,
}

impl ServerMode {
    /// Parses a mode string from `--mode`, `GWCM_MODE`, or legacy `GWMCP_MODE`
    /// (case-insensitive).
    pub fn parse(value: Option<&str>) -> Result<Self> {
        let raw = value.unwrap_or("").trim();
        if raw.is_empty() {
            return Ok(Self::default());
        }
        if raw.eq_ignore_ascii_case("code") || raw.eq_ignore_ascii_case("code-js") {
            #[cfg(feature = "code-js")]
            {
                return Ok(Self::CodeJs);
            }
            #[cfg(not(feature = "code-js"))]
            {
                return Err(Error::User(format!(
                    "Mode \"{raw}\" requires gworkspace-codemode to be built with the `code-js` feature."
                )));
            }
        }
        if raw.eq_ignore_ascii_case("compact") {
            return Ok(Self::Compact);
        }
        if raw.eq_ignore_ascii_case("classic") {
            return Ok(Self::Classic);
        }
        Err(Error::User(format!(
            "Invalid mode \"{raw}\". Valid modes: code, code-js, compact, classic."
        )))
    }

    /// Reads and parses `GWCM_MODE` (falling back to legacy `GWMCP_MODE`).
    pub fn from_env() -> Result<Self> {
        let raw = crate::util::env_var("GWCM_MODE", "GWMCP_MODE");
        Self::parse(raw.as_deref())
    }

    /// Canonical mode name for display and diagnostics.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CodeJs => "code-js",
            Self::Compact => "compact",
            Self::Classic => "classic",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_defaults_compact_and_classic() {
        assert_eq!(ServerMode::parse(None).unwrap(), ServerMode::default());
        assert_eq!(ServerMode::parse(Some("")).unwrap(), ServerMode::default());
        assert_eq!(
            ServerMode::parse(Some("  CLASSIC ")).unwrap(),
            ServerMode::Classic
        );
        assert_eq!(
            ServerMode::parse(Some("compact")).unwrap(),
            ServerMode::Compact
        );
        assert_eq!(
            ServerMode::parse(Some("Compact")).unwrap(),
            ServerMode::Compact
        );
    }

    #[test]
    fn parse_code_mode_respects_feature() {
        let code_res = ServerMode::parse(Some("code"));
        let js_res = ServerMode::parse(Some("CODE-JS"));
        #[cfg(feature = "code-js")]
        {
            assert_eq!(code_res.unwrap(), ServerMode::CodeJs);
            assert_eq!(js_res.unwrap(), ServerMode::CodeJs);
        }
        #[cfg(not(feature = "code-js"))]
        {
            assert!(code_res.unwrap_err().to_string().contains("code-js"));
            assert!(js_res.unwrap_err().to_string().contains("code-js"));
        }
    }

    #[test]
    fn parse_rejects_unknown_mode() {
        let err = ServerMode::parse(Some("python")).unwrap_err().to_string();
        assert!(err.contains("Invalid mode"));
        assert!(err.contains("code"));
        assert!(err.contains("code-js"));
        assert!(err.contains("compact"));
        assert!(err.contains("classic"));

        let rhai_err = ServerMode::parse(Some("code-rhai"))
            .unwrap_err()
            .to_string();
        assert!(rhai_err.contains("Invalid mode"));
    }
}
