//! Contract test (audit class D-01…D-05): every option documented for a security
//! middleware must be read by the implementation, never accepted and dropped.

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// (middleware, options documented in docs/fullstack/security.md)
    const DOCUMENTED: &[(&str, &[&str])] = &[
        (
            "cors",
            &[
                "origin",
                "origins",
                "methods",
                "headers",
                "credentials",
                "path_prefix",
            ],
        ),
        (
            "rate_limit",
            &["max", "window", "window_secs", "path_prefix", "trust_proxy"],
        ),
        ("csrf", &["exempt"]),
        ("security_headers", &["csp", "hsts", "frame_options"]),
    ];

    #[test]
    fn documented_security_options_are_implemented() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let router = std::fs::read_to_string(root.join("src/runtime/router.rs")).unwrap();
        let docs = std::fs::read_to_string(root.join("docs/fullstack/security.md")).unwrap();
        let mut missing = Vec::new();
        for (mw, opts) in DOCUMENTED {
            assert!(
                docs.contains(&format!("router.{mw}")),
                "docs no longer mention router.{mw}"
            );
            for o in *opts {
                if !router.contains(&format!("\"{o}\"")) {
                    missing.push(format!(
                        "router.{mw}: option `{o}` is documented but never read"
                    ));
                }
            }
        }
        assert!(missing.is_empty(), "{}", missing.join("\n"));
    }
}
