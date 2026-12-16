//! `ob agent ignore`: the list of files an agent should leave alone, written for the tools whose
//! ignore file is documented, and as text to paste for the ones that are settings.
//!
//! The list is data (`templates/agent_ignore.txt`). A file that exists is never overwritten.

use std::path::Path;

use anyhow::Result;

const LIST: &str = include_str!("../templates/agent_ignore.txt");

/// Tools with a gitignore-style ignore file in the project root, checked in their own documentation:
/// Gemini CLI (`.geminiignore`) and Aider (`.aiderignore`).
const FILES: &[(&str, &str)] = &[("Gemini CLI", ".geminiignore"), ("Aider", ".aiderignore")];

/// The patterns, without comments and blank lines.
pub fn patterns() -> Vec<&'static str> {
    LIST.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect()
}

/// The `permissions.deny` rules for Claude Code's `.claude/settings.json`.
pub fn claude_snippet() -> String {
    let rules: Vec<String> = patterns()
        .iter()
        .map(|p| {
            let glob = if let Some(dir) = p.strip_suffix('/') {
                format!("{dir}/**")
            } else if p.contains('*') {
                format!("**/{p}")
            } else {
                p.to_string()
            };
            format!("    \"Read(./{})\"", glob.trim_start_matches("./"))
        })
        .collect();
    format!(
        "{{\n  \"permissions\": {{\n    \"deny\": [\n{}\n    ]\n  }}\n}}",
        rules.join(",\n")
    )
}

/// The paths for GitHub Copilot's content exclusion setting (repository settings, not a file).
pub fn copilot_paths() -> String {
    patterns()
        .iter()
        .map(|p| {
            let glob = if let Some(dir) = p.strip_suffix('/') {
                format!("/{dir}/**")
            } else if p.contains('*') {
                p.to_string()
            } else {
                format!("/{p}")
            };
            format!("- \"{glob}\"")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Writes the ignore files that do not exist yet and prints the text to paste for the rest.
pub fn run(cwd: &Path) -> Result<()> {
    for (tool, file) in FILES {
        let path = cwd.join(file);
        if path.exists() {
            println!("  kept     {file}  ({tool}: it already exists, not changed)");
        } else {
            std::fs::write(&path, LIST)?;
            println!("  wrote    {file}  ({tool})");
        }
    }
    println!(
        "\nClaude Code: add this to .claude/settings.json (merge it by hand; `ob` does not write that file):\n\n{}",
        claude_snippet()
    );
    println!(
        "\nGitHub Copilot: it has no file for this. Paste these into the repository's Settings > Copilot > Content exclusion:\n\n{}",
        copilot_paths()
    );
    println!(
        "\nNot covered: Cursor, Windsurf and Antigravity (their ignore files could not be confirmed from official documentation)."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_has_the_data_and_the_secrets() {
        let p = patterns();
        for needle in ["storage/", "*.db", ".env", ".env.*", "config.local.toml"] {
            assert!(p.contains(&needle), "{needle}");
        }
    }

    #[test]
    fn the_claude_snippet_is_valid_json_with_read_rules() {
        let v: serde_json::Value = serde_json::from_str(&claude_snippet()).unwrap();
        let deny: Vec<&str> = v["permissions"]["deny"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap())
            .collect();
        assert!(deny.contains(&"Read(./storage/**)"), "{deny:?}");
        assert!(
            deny.contains(&"Read(./.env)") && deny.contains(&"Read(./**/.env.*)"),
            "{deny:?}"
        );
        assert!(deny.contains(&"Read(./**/*.db)"), "{deny:?}");
    }

    #[test]
    fn copilot_paths_are_quoted_list_entries() {
        let t = copilot_paths();
        assert!(
            t.contains("- \"/storage/**\"")
                && t.contains("- \"/.env\"")
                && t.contains("- \"*.db\""),
            "{t}"
        );
    }
}
