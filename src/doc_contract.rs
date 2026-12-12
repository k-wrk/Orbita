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

    /// Concatenates every `.rs` file under `dir`, recursively.
    fn read_dir_sources(dir: &Path) -> String {
        let mut out = String::new();
        let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().collect();
        entries.sort_by_key(|e| e.path());
        for e in entries {
            let p = e.path();
            if p.is_dir() {
                out.push_str(&read_dir_sources(&p));
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push_str(&std::fs::read_to_string(&p).unwrap());
            }
        }
        out
    }

    #[test]
    fn documented_security_options_are_implemented() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let router = read_dir_sources(&root.join("src/runtime/router"));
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

    /// Everything documented for the data and service modules must exist in the implementation:
    /// `(doc file, source path, names)`. Each name must appear in the doc AND as a string literal
    /// in the source, so the list cannot rot silently in either direction.
    const MODULE_CONTRACTS: &[(&str, &str, &[&str])] = &[
        (
            "docs/stdlib/cache.md",
            "src/runtime/cache",
            &[
                "get",
                "set",
                "has",
                "delete",
                "delete_prefix",
                "clear",
                "remember",
                "configure",
                "stats",
                "use",
                "driver",
                "path",
                "url",
                "max_entries",
            ],
        ),
        (
            "docs/stdlib/storage.md",
            "src/runtime/storage.rs",
            &[
                "put",
                "get",
                "delete",
                "exists",
                "content_type",
                "root",
                "bucket",
                "region",
                "endpoint",
                "force_path_style",
                "driver",
                "default",
            ],
        ),
        (
            "docs/stdlib/mail.md",
            "src/runtime/mail.rs",
            &["driver", "host", "port", "encryption", "from", "send"],
        ),
        (
            "docs/stdlib/db.md",
            "src/runtime/db",
            &[
                "integer",
                "text",
                "real",
                "boolean",
                "datetime",
                "blob",
                "primary_key",
                "auto_increment",
                "not_null",
                "unique",
                "default",
                "default_now",
                "where",
                "select",
                "order_by",
                "limit",
                "offset",
                "join",
                "left_join",
                "where_like",
                "where_or_like",
                "first",
                "all",
                "count",
                "create",
                "find",
                "find_by",
                "destroy",
                "toggle",
                "exists",
                "update",
                "delete",
            ],
        ),
    ];

    #[test]
    fn documented_module_apis_are_implemented() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut problems = Vec::new();
        for (doc, src, names) in MODULE_CONTRACTS {
            let docs = std::fs::read_to_string(root.join(doc)).unwrap();
            let path = root.join(src);
            let code = if path.is_dir() {
                read_dir_sources(&path)
            } else {
                std::fs::read_to_string(&path).unwrap()
            };
            for name in *names {
                if !docs.contains(name) {
                    problems.push(format!(
                        "{doc}: contract lists `{name}` but the doc no longer mentions it"
                    ));
                }
                if !code.contains(&format!("\"{name}\"")) {
                    problems.push(format!(
                        "{src}: `{name}` is documented in {doc} but never used as a name"
                    ));
                }
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }
}
