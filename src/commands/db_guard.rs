//! The question `ob db` asks before it changes a database, and the rule for when nobody can answer:
//! with a terminal on stdin it asks; without one it refuses, unless `--yes` was given or `CI` is set
//! (a pipeline is not going to answer, and it is expected to run unattended).

use std::io::{BufRead, IsTerminal, Write};

use anyhow::Result;

fn in_ci() -> bool {
    std::env::var("CI").ok().is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

/// Prints what `command` is about to change in the database and gets permission to go on.
pub fn confirm(command: &str, target: &str, lines: &[String], yes: bool) -> Result<()> {
    println!("Target: {target}");
    for l in lines {
        println!("  {l}");
    }
    proceed(command, yes, "the database")
}

/// The same for a command that rewrites project files (`ob resource apply`).
pub fn confirm_files(command: &str, lines: &[String], yes: bool) -> Result<()> {
    for l in lines {
        println!("  {l}");
    }
    proceed(command, yes, "project files")
}

fn proceed(command: &str, yes: bool, what: &str) -> Result<()> {
    if yes || (in_ci() && !crate::agent_mode::active()) {
        return Ok(());
    }
    if std::io::stdin().is_terminal() {
        print!("Run `{command}`? [y/N] ");
        std::io::stdout().flush()?;
        let mut answer = String::new();
        std::io::stdin().lock().read_line(&mut answer)?;
        return if matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            Ok(())
        } else {
            anyhow::bail!("`{command}` was not confirmed; nothing was changed")
        };
    }
    anyhow::bail!(
        "`{command}` changes {what} and there is no terminal to ask; pass --yes to run it \
         unattended (CI is not set)"
    )
}
