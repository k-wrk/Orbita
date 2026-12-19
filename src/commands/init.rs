use std::path::Path;

use anyhow::Result;

use crate::manifest::init_project;
use crate::{docs_cli, generator};

#[allow(clippy::too_many_arguments)]
pub fn init(
    cwd: &Path,
    name: Option<String>,
    web: bool,
    api: bool,
    cli: bool,
    agent: bool,
    no_agent: bool,
    legacy_agent_init: bool,
) -> Result<()> {
    if legacy_agent_init {
        anyhow::bail!("`ob init --agent-init` was removed in 0.9.20: use `ob init --agent`");
    }
    let asked = agent;
    // A new project gets AGENTS.md unless `--no-agent`; `--agent` alone in an existing project
    // writes only that file.
    let agent_init = !no_agent;
    if asked && !web && !api && !cli && name.is_none() {
        if cwd.join("AGENTS.md").exists() {
            println!("AGENTS.md already exists: kept as it is.");
            return Ok(());
        }
        let path = docs_cli::generate_agents_md(cwd)?;
        let rel = path.strip_prefix(cwd).unwrap_or(&path);
        println!(
            "{}",
            crate::style::heading(format!("Generated AI agent guide:\n  + {}", rel.display()))
        );
    } else {
        if web {
            let files = generator::init_web_project(cwd, name)?;
            println!(
                "{}",
                crate::style::heading(format!(
                    "Initialized Orbita web project ({} file(s)):",
                    files.len()
                ))
            );
            for f in files {
                let rel = f.strip_prefix(cwd).unwrap_or(&f);
                crate::style::created(rel.display());
            }
            println!(
                "\n{}",
                crate::style::hint("Run `ob run dev` to start the server with live reload.")
            );
        } else if api {
            let files = generator::init_api_project(cwd, name)?;
            println!(
                "{}",
                crate::style::heading(format!(
                    "Initialized Orbita API project ({} file(s)):",
                    files.len()
                ))
            );
            for f in files {
                let rel = f.strip_prefix(cwd).unwrap_or(&f);
                crate::style::created(rel.display());
            }
            println!(
                "\nRun `ob run dev` to start the JSON API server (or `ob test` to run tests)."
            );
        } else if cli {
            let files = generator::init_cli_project(cwd, name)?;
            println!(
                "{}",
                crate::style::heading(format!(
                    "Initialized Orbita CLI project ({} file(s)):",
                    files.len()
                ))
            );
            for f in files {
                let rel = f.strip_prefix(cwd).unwrap_or(&f);
                crate::style::created(rel.display());
            }
            println!(
                "
{}",
                crate::style::hint(
                    "Run `ob run src/main.tyl -- greet --name Orbita` or `ob run build` for a single binary."
                )
            );
        } else {
            cmd_init(cwd, name)?;
        }
        if agent_init {
            let existed = cwd.join("AGENTS.md").exists();
            let path = docs_cli::generate_agents_md(cwd)?;
            if existed {
                crate::style::kept("AGENTS.md", "(kept: it already exists)");
                return Ok(());
            }
            let rel = path.strip_prefix(cwd).unwrap_or(&path);
            println!("  + {} (AI agent guide)", rel.display());
        }
    }
    Ok(())
}

fn cmd_init(project_dir: &Path, name: Option<String>) -> Result<()> {
    let (manifest_path, gitignore_updated) = init_project(project_dir, name)?;
    println!(
        "{} {}",
        crate::style::Style::stdout().bold_green("Created manifest at"),
        crate::style::Style::stdout().cyan(manifest_path.display())
    );
    if gitignore_updated {
        println!("Added '.ob/' entry to .gitignore");
    }

    let entry_path = project_dir.join("src").join("main.tyl");
    if !entry_path.exists() {
        if let Some(parent) = entry_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(
            &entry_path,
            "-- Orbita Project (TypeLua)\nlocal function greet(name: string): string\n    return \"Hello from Orbita, \" .. name .. \"!\"\nend\n\nprint(greet(\"world\"))\n",
        )?;
        println!(
            "{} {}",
            crate::style::Style::stdout().bold_green("Created entry file at"),
            crate::style::Style::stdout().cyan(entry_path.display())
        );
    }

    Ok(())
}
