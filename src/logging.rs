use std::sync::OnceLock;

fn parse_level(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.eq_ignore_ascii_case("debug"))
}

pub fn debug_enabled() -> bool {
    static DEBUG_ENABLED: OnceLock<bool> = OnceLock::new();
    *DEBUG_ENABLED
        .get_or_init(|| parse_level(crate::util::env_var("GWCM_LOG", "GWMCP_LOG").as_deref()))
}

#[macro_export]
macro_rules! debug_log {
    ($($arg:tt)*) => {
        if $crate::logging::debug_enabled() {
            eprintln!($($arg)*);
        }
    };
}

#[cfg(test)]
mod tests {
    use super::parse_level;

    #[test]
    fn parses_debug_log_level_exactly() {
        assert!(!parse_level(None));
        assert!(parse_level(Some("debug")));
        assert!(parse_level(Some("DEBUG")));
        assert!(!parse_level(Some("info")));
        assert!(!parse_level(Some("")));
    }
}
