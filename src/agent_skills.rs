//! The agent skills of a project (`.agents/skills/*/SKILL.md`) against the ones this `ob` carries.
//!
//! A skill is the project's own file: `ob agent skills` only shows what differs and replaces a
//! file after a yes (or with `--yes`). The first lines of a skill carry the Orbita version that
//! wrote it, as `orbita-version: X`.

use std::path::Path;

use anyhow::Result;

const STAMP: &str = "orbita-version:";

/// `body` with the version that writes it, as the last line of the front matter.
pub fn stamped(body: &str) -> String {
    let version = env!("CARGO_PKG_VERSION");
    match body
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
    {
        Some((front, text)) => format!("---\n{front}\n{STAMP} {version}\n---\n{text}"),
        None => body.to_string(),
    }
}

/// The text without the stamp: what is compared.
fn unstamped(text: &str) -> String {
    text.lines()
        .filter(|l| !l.starts_with(STAMP))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The version recorded in a skill, when it has one.
pub fn recorded_version(text: &str) -> Option<&str> {
    text.lines()
        .find_map(|l| l.strip_prefix(STAMP))
        .map(str::trim)
}

/// A line diff (`-` removed, `+` added, two spaces for context left out) of `old` against `new`.
pub fn line_diff(old: &str, new: &str) -> Vec<String> {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let mut table = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            table[i][j] = if a[i] == b[j] {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            i += 1;
            j += 1;
        } else if j < b.len() && (i == a.len() || table[i][j + 1] >= table[i + 1][j]) {
            out.push(format!("+ {}", b[j]));
            j += 1;
        } else {
            out.push(format!("- {}", a[i]));
            i += 1;
        }
    }
    out
}

/// What a skill of the project looks like next to the one this `ob` carries.
#[derive(Debug, PartialEq, Eq)]
pub enum State {
    Same,
    Missing,
    Changed(Vec<String>),
}

pub fn compare(current: Option<&str>, shipped: &str) -> State {
    match current {
        None => State::Missing,
        Some(text) => {
            let (old, new) = (unstamped(text), unstamped(shipped));
            if old.trim_end() == new.trim_end() {
                State::Same
            } else {
                State::Changed(line_diff(&old, &new))
            }
        }
    }
}

/// `ob agent skills [--update] [--yes]`.
pub fn run(cwd: &Path, update: bool, yes: bool) -> Result<()> {
    let mut to_write = Vec::new();
    for (name, body) in crate::generator::agent_skills() {
        let path = cwd.join(format!(".agents/skills/{name}/SKILL.md"));
        let current = std::fs::read_to_string(&path).ok();
        match compare(current.as_deref(), body) {
            State::Same => println!("  same     {name}"),
            State::Missing => {
                println!("  missing  {name}  (new in {})", env!("CARGO_PKG_VERSION"));
                to_write.push((path, stamped(body)));
            }
            State::Changed(diff) => {
                let from = current
                    .as_deref()
                    .and_then(recorded_version)
                    .map_or(String::from("an unknown version"), |v| {
                        format!("Orbita {v}")
                    });
                println!("  changed  {name}  (yours is from {from}; - is yours, + is this ob's)");
                for line in diff {
                    println!("      {line}");
                }
                to_write.push((path, stamped(body)));
            }
        }
    }
    if to_write.is_empty() {
        println!("The skills of this project are up to date.");
        return Ok(());
    }
    if !update {
        println!(
            "\n{} skill(s) differ. Run `ob agent skills --update` to replace them (your copy of a changed skill is kept as SKILL.md.bak).",
            to_write.len()
        );
        return Ok(());
    }
    let lines: Vec<String> = to_write
        .iter()
        .map(|(p, _)| format!("write {}", p.strip_prefix(cwd).unwrap_or(p).display()))
        .collect();
    crate::commands::db_guard::confirm_files("ob agent skills --update", &lines, yes)?;
    for (path, text) in to_write {
        if path.exists() {
            std::fs::copy(&path, path.with_extension("md.bak"))?;
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, text)?;
    }
    println!("Skills updated.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SKILL: &str = "---\nname: x\ndescription: d\n---\n\n# X\n\none\ntwo\n";

    #[test]
    fn the_stamp_goes_in_the_front_matter_and_is_ignored_by_the_comparison() {
        let s = stamped(SKILL);
        assert!(
            s.starts_with("---\nname: x\ndescription: d\norbita-version: "),
            "{s}"
        );
        assert_eq!(recorded_version(&s), Some(env!("CARGO_PKG_VERSION")));
        assert_eq!(compare(Some(&s), SKILL), State::Same);
        assert_eq!(compare(Some(SKILL), &s), State::Same);
    }

    #[test]
    fn a_changed_skill_shows_what_was_removed_and_added() {
        let old = SKILL.replace("two", "three");
        match compare(Some(&old), SKILL) {
            State::Changed(d) => assert_eq!(d, ["- three", "+ two"]),
            other => panic!("{other:?}"),
        }
        assert_eq!(compare(None, SKILL), State::Missing);
    }

    #[test]
    fn the_diff_keeps_order_for_added_and_removed_lines() {
        let d = line_diff("a\nb\nc\n", "a\nc\nd\n");
        assert_eq!(d, ["- b", "+ d"]);
    }
}
