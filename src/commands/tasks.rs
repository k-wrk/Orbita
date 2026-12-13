use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Result;

use crate::manifest::Manifest;
use crate::style::Style;

/// The table `ob tasks` prints: one line per script, the names padded to the longest one.
pub fn format_tasks(scripts: &BTreeMap<String, String>) -> String {
    format_tasks_with(scripts, &Style::stdout())
}

/// `format_tasks` with the colors decided by the caller.
pub fn format_tasks_with(scripts: &BTreeMap<String, String>, st: &Style) -> String {
    if scripts.is_empty() {
        return "No scripts: add them under [scripts] in ob.toml, for example\n\n  [scripts]\n  dev = \"ob run src/main.tyl --watch\"\n".to_string();
    }
    let width = scripts.keys().map(|k| k.chars().count()).max().unwrap_or(0);
    let mut out = format!(
        "{}\n\n",
        st.bold("Scripts in ob.toml (run one with `ob run <name>`):")
    );
    for (name, command) in scripts {
        out.push_str(&format!(
            "  {}  {}\n",
            st.bold_cyan(format!("{name:<width$}")),
            st.dim(command)
        ));
    }
    // A blank line at the end keeps the next shell prompt away from the table.
    out.push('\n');
    out
}

/// `ob tasks`: lists the `[scripts]` of `ob.toml`.
pub fn tasks(cwd: &Path, json: bool) -> Result<()> {
    let manifest = Manifest::load(cwd)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&manifest.scripts)?);
    } else {
        print!("{}", format_tasks(&manifest.scripts));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_padded_and_sorted() {
        let mut s = BTreeMap::new();
        s.insert("test".to_string(), "ob test".to_string());
        s.insert(
            "compile".to_string(),
            "ob build src/main.tyl --compile".to_string(),
        );
        let text = format_tasks_with(&s, &Style::plain());
        assert!(
            text.contains("  compile  ob build src/main.tyl --compile\n"),
            "{text}"
        );
        assert!(text.contains("  test     ob test\n"), "{text}");
        assert!(
            text.ends_with("ob test\n\n"),
            "ends with a blank line: {text:?}"
        );
        assert!(text.find("compile").unwrap() < text.find("test").unwrap());
    }

    #[test]
    fn no_scripts_explains_how_to_add_one() {
        let text = format_tasks_with(&BTreeMap::new(), &Style::plain());
        assert!(
            text.contains("[scripts]") && text.contains("No scripts"),
            "{text}"
        );
    }
}
