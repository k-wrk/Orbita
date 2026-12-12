//! Validation and display of the resolved configuration (`ob config show`, startup checks).
//!
//! Custom sections (`[features]`, `[billing]`, read with `config.get`) are allowed. What is
//! rejected is a mistake inside a **built-in** section (`[mail] hots = ...`), a value of the wrong
//! type (`port = "abc"`), and a file that is not valid TOML. The loader used to turn any of those
//! into silent defaults.

use std::path::Path;

use anyhow::{Result, bail};

use crate::config::{AppConfig, redact_database_url};

/// Keys accepted in a built-in section besides the ones `AppConfig` serialises.
const ALIASES: &[(&str, &str)] = &[("database", "url"), ("mongo", "path")];

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ConfigReport {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur.push((prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

fn closest<'a>(name: &str, candidates: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    candidates
        .map(|c| (levenshtein(name, c), c))
        .filter(|(d, c)| *d <= 2 && *d < name.len().max(c.len()))
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c)
}

/// The built-in sections and the keys each one accepts.
pub fn schema() -> Vec<(String, Vec<String>)> {
    let Ok(toml::Value::Table(root)) = toml::Value::try_from(AppConfig::default()) else {
        return Vec::new();
    };
    root.into_iter()
        .filter_map(|(section, v)| {
            let toml::Value::Table(t) = v else {
                return None;
            };
            let mut keys: Vec<String> = t.keys().cloned().collect();
            for (s, k) in ALIASES {
                if *s == section {
                    keys.push((*k).to_string());
                }
            }
            Some((section, keys))
        })
        .collect()
}

/// Every `config*.toml` next to the project, parsed on its own so a syntax error names the file.
fn syntax_errors(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("config") && n.ends_with(".toml") && n != "config.example.toml")
        .collect();
    names.sort();
    for n in names {
        if let Ok(raw) = std::fs::read_to_string(dir.join(&n))
            && let Err(e) = toml::from_str::<toml::Value>(&raw)
        {
            out.push(format!("{n}: invalid TOML: {}", e.message()));
        }
    }
    out
}

/// Checks the project's configuration without changing anything.
pub fn validate(project_dir: &Path) -> ConfigReport {
    let mut report = ConfigReport {
        errors: syntax_errors(project_dir),
        warnings: Vec::new(),
    };
    if !report.errors.is_empty() {
        // The merge skips unparsable files, so what follows would describe the wrong config.
        return report;
    }
    let merged = AppConfig::load_merged_toml(project_dir);
    let schema = schema();

    if let toml::Value::Table(top) = &merged {
        for (name, value) in top {
            let Some((_, keys)) = schema.iter().find(|(s, _)| s == name) else {
                if let Some(near) = closest(name, schema.iter().map(|(s, _)| s.as_str())) {
                    report.warnings.push(format!(
                        "section [{name}] looks like the built-in [{near}]; custom sections are allowed, so it is not an error"
                    ));
                }
                continue;
            };
            let toml::Value::Table(section) = value else {
                report.errors.push(format!(
                    "[{name}] must be a table, found {}",
                    value.type_str()
                ));
                continue;
            };
            for key in section.keys() {
                if keys.iter().any(|k| k == key) {
                    continue;
                }
                let hint = closest(key, keys.iter().map(String::as_str))
                    .map(|k| format!(" (did you mean `{k}`?)"))
                    .unwrap_or_default();
                report.errors.push(format!(
                    "unknown key `{key}` in [{name}]{hint}; accepted keys: {}",
                    keys.join(", ")
                ));
            }
        }
    }

    if report.errors.is_empty()
        && let Err(e) = merged.clone().try_into::<AppConfig>()
    {
        report
            .errors
            .push(format!("invalid value: {}", e.message()));
    }
    report
}

/// Fails with every problem listed. Run before commands that start the application.
pub fn enforce(project_dir: &Path) -> Result<()> {
    let report = validate(project_dir);
    for w in &report.warnings {
        eprintln!("config warning: {w}");
    }
    if report.errors.is_empty() {
        return Ok(());
    }
    let list: Vec<String> = report.errors.iter().map(|e| format!("  - {e}")).collect();
    bail!(
        "invalid configuration ({} problem(s)):\n{}\nFix the config files, or run `ob config show` to see what was resolved.",
        report.errors.len(),
        list.join("\n")
    )
}

fn sensitive_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    ["secret", "pass", "token", "key", "credential"]
        .iter()
        .any(|w| k.contains(w))
}

fn redact(value: &mut toml::Value, key: &str) {
    match value {
        toml::Value::Table(t) => {
            for (k, v) in t.iter_mut() {
                redact(v, k);
            }
        }
        toml::Value::Array(a) => a.iter_mut().for_each(|v| redact(v, key)),
        toml::Value::String(s) => {
            if sensitive_key(key) && !s.is_empty() {
                *s = "***".into();
            } else if s.contains("://") && s.contains('@') {
                *s = redact_database_url(s);
            }
        }
        _ => {}
    }
}

/// The fully resolved configuration (files merged, `${VAR:default}` filled in, environment
/// overrides applied), with secrets masked.
pub fn show(project_dir: &Path, json: bool) -> Result<String> {
    let resolved = AppConfig::load(project_dir);
    let mut tree = AppConfig::load_merged_toml(project_dir);
    // Built-in sections come from the typed config, so env overrides (HOST, PORT, DATABASE_URL...)
    // appear exactly as the runtime sees them; custom sections stay as written.
    if let (toml::Value::Table(dst), Ok(toml::Value::Table(src))) =
        (&mut tree, toml::Value::try_from(&resolved))
    {
        for (k, v) in src {
            dst.insert(k, v);
        }
    }
    redact(&mut tree, "");
    if json {
        return Ok(serde_json::to_string_pretty(&tree)? + "\n");
    }
    let mut out = format!(
        "# Orbita resolved configuration (APP_ENV={}). Secrets are masked.\n\n",
        resolved.app.env
    );
    out.push_str(&toml::to_string_pretty(&tree)?);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[(&str, &str)]) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let d = std::env::temp_dir().join(format!(
            "ob-cfgcheck-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for (n, c) in files {
            std::fs::write(d.join(n), c).unwrap();
        }
        d
    }

    #[test]
    fn a_clean_config_and_custom_sections_pass() {
        let d = project(&[(
            "config.toml",
            "[server]\nport = 4000\n[database]\nurl = \"x.db\"\n[features]\nbeta = true\n",
        )]);
        assert_eq!(validate(&d), ConfigReport::default());
    }

    #[test]
    fn an_unknown_key_in_a_built_in_section_is_an_error_with_a_suggestion() {
        let d = project(&[("config.toml", "[mail]\nhots = \"smtp.example.com\"\n")]);
        let r = validate(&d);
        assert_eq!(r.errors.len(), 1, "{r:?}");
        assert!(
            r.errors[0].contains("unknown key `hots` in [mail]"),
            "{r:?}"
        );
        assert!(r.errors[0].contains("did you mean `host`?"), "{r:?}");
    }

    #[test]
    fn a_wrong_type_is_an_error_instead_of_silent_defaults() {
        let d = project(&[("config.toml", "[server]\nport = \"abc\"\n")]);
        let r = validate(&d);
        assert!(
            r.errors.iter().any(|e| e.contains("invalid value")),
            "{r:?}"
        );
    }

    #[test]
    fn a_broken_file_is_named_and_a_near_miss_section_only_warns() {
        let d = project(&[("config.local.toml", "[server\nport = 1")]);
        let r = validate(&d);
        assert!(
            r.errors[0].starts_with("config.local.toml: invalid TOML"),
            "{r:?}"
        );

        let d = project(&[("config.toml", "[databse]\npath = \"x\"\n")]);
        let r = validate(&d);
        assert!(r.errors.is_empty(), "{r:?}");
        assert!(r.warnings[0].contains("[databse]") && r.warnings[0].contains("[database]"));
    }

    #[test]
    fn show_masks_secrets_and_credentials_but_keeps_custom_sections() {
        let d = project(&[(
            "config.toml",
            "[app]\nsecret = \"hunter2-hunter2\"\n[database]\nurl = \"postgres://u:pw@db.local/app\"\n[mail]\npass = \"p4ss\"\n[billing]\nstripe_key = \"sk_live_x\"\nplan = \"pro\"\n",
        )]);
        let text = show(&d, false).unwrap();
        for leaked in ["hunter2", "u:pw", "p4ss", "sk_live_x"] {
            assert!(!text.contains(leaked), "{leaked} leaked:\n{text}");
        }
        assert!(text.contains("postgres://db.local/app"), "{text}");
        assert!(text.contains("plan = \"pro\""), "{text}");
        assert!(show(&d, true).unwrap().contains("\"plan\": \"pro\""));
    }

    #[test]
    fn typo_suggestions_need_a_close_match() {
        assert_eq!(closest("hots", ["host", "port"].into_iter()), Some("host"));
        assert_eq!(closest("zzzzzz", ["host", "port"].into_iter()), None);
        assert_eq!(levenshtein("kitten", "sitting"), 3);
    }
}
