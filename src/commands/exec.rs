use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::Result;

use crate::cli::*;
use crate::manifest::Manifest;
use crate::runtime::OrbRuntime;
use crate::{permissions, repl, runner, test_runner, watch};

pub async fn run_target(
    cwd: &Path,
    target: Option<String>,
    watch: bool,
    no_tui: bool,
    perms: PermissionFlags,
    args: Vec<String>,
) -> Result<ExitCode> {
    let Some(target) = target else {
        print_runnable_list(cwd);
        return Ok(ExitCode::SUCCESS);
    };

    let target_path = Path::new(&target);
    let is_lua_file = target.ends_with(".lua")
        || target.ends_with(".tyl")
        || target.ends_with(".luax")
        || target.ends_with(".tylx")
        || target_path.is_file();

    if is_lua_file {
        let entry = if target_path.is_absolute() {
            target_path.to_path_buf()
        } else {
            cwd.join(target_path)
        };
        let permissions = perms.resolve_with_manifest(cwd);
        // On a terminal, say what is running; a script piped to a file stays clean.
        if std::io::IsTerminal::is_terminal(&std::io::stdout()) {
            println!(
                "{}",
                crate::style::run_banner(&crate::style::Style::stdout(), cwd)
            );
        }
        if watch {
            watch::run_watch(cwd, &entry, permissions, args).await?;
        } else {
            let rt = OrbRuntime::new(cwd.to_path_buf(), permissions, None, args)?;
            rt.run_file(&entry).await?;
        }
    } else {
        let manifest_opt = Manifest::load(cwd).ok();
        if let Some(ref manifest) = manifest_opt
            && manifest.scripts.contains_key(&target)
        {
            #[cfg(feature = "tui")]
            if target == "dev" && !no_tui && crate::dev_panel::wanted() {
                let dir = cwd.to_path_buf();
                let script = manifest.scripts["dev"].clone();
                let code = tokio::task::spawn_blocking(move || {
                    crate::dev_panel::run(&dir, &script, &args)
                })
                .await??;
                return Ok(ExitCode::from((code & 0xff) as u8));
            }
            #[cfg(not(feature = "tui"))]
            let _ = no_tui;
            let code = runner::run_script(cwd, manifest, &target, &args).await?;
            return Ok(ExitCode::from((code & 0xff) as u8));
        }

        if let Some(cmd_path) = resolve_custom_command(cwd, &target) {
            let p = permissions_or_allow_all(cwd, &perms);
            let rt = OrbRuntime::new(cwd.to_path_buf(), p, None, args)?;
            rt.run_file(&cmd_path).await?;
            return Ok(ExitCode::SUCCESS);
        }

        let scripts: Vec<String> = manifest_opt
            .as_ref()
            .map(|m| m.scripts.keys().cloned().collect())
            .unwrap_or_default();
        let commands = discover_custom_commands(cwd);
        let suggestion = crate::style::did_you_mean(
            &target,
            scripts.iter().chain(commands.iter()).map(String::as_str),
        );
        let mut msg = format!(
            "'{target}' not found as a file, in [scripts] of ob.toml, or in src/commands/.{suggestion}"
        );
        if !scripts.is_empty() {
            msg.push_str(&format!("\n  available scripts: {}", scripts.join(", ")));
        }
        if !commands.is_empty() {
            msg.push_str(&format!("\n  available commands: {}", commands.join(", ")));
        }
        msg.push_str("\n  run `ob run` to list all scripts and commands, or `ob g command <name>` to create one.");
        anyhow::bail!("{msg}");
    }
    Ok(ExitCode::SUCCESS)
}

fn discover_custom_commands(cwd: &Path) -> Vec<String> {
    let cmd_dir = cwd.join("src/commands");
    if !cmd_dir.is_dir() {
        return Vec::new();
    }
    let mut found = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&cmd_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file()
                && let Some(ext) = p.extension().and_then(|e| e.to_str())
                && matches!(ext, "tyl" | "lua")
                && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
            {
                found.push(stem.to_string());
            }
        }
    }
    found.sort();
    found
}

fn resolve_custom_command(cwd: &Path, cmd_name: &str) -> Option<PathBuf> {
    let trimmed = cmd_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Reject path traversal, slashes, drive prefixes, and any non-identifier segment.
    for seg in trimmed.split(':') {
        if seg.is_empty()
            || !seg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return None;
        }
    }
    let cmd_dir = cwd.join("src/commands");
    let canon_dir = cmd_dir.canonicalize().ok()?;
    let clean = trimmed.replace([':', '-'], "_");
    let candidates = [
        cmd_dir.join(format!("{clean}.tyl")),
        cmd_dir.join(format!("{clean}.lua")),
        cmd_dir.join(format!("{}.tyl", trimmed.replace(':', "/"))),
        cmd_dir.join(format!("{}.lua", trimmed.replace(':', "/"))),
    ];
    candidates.into_iter().find(|p| {
        p.is_file()
            && p.canonicalize()
                .map(|c| c.starts_with(&canon_dir))
                .unwrap_or(false)
    })
}

fn print_runnable_list(cwd: &Path) {
    let st = crate::style::Style::stdout();
    let scripts = Manifest::load(cwd).map(|m| m.scripts).unwrap_or_default();
    let commands = discover_custom_commands(cwd);

    if scripts.is_empty() && commands.is_empty() {
        println!("No scripts in ob.toml and no custom commands in src/commands/.");
        println!();
        println!("  Add a script under [scripts] in ob.toml, or create a command with:");
        println!("    ob g command <name>");
        return;
    }

    if !scripts.is_empty() {
        let width = scripts.keys().map(|k| k.chars().count()).max().unwrap_or(0);
        println!(
            "{}\n",
            st.bold("Scripts in ob.toml (run with `ob run <name>`):")
        );
        for (name, command) in &scripts {
            println!(
                "  {}  {}",
                st.bold_cyan(format!("{name:<width$}")),
                st.dim(command)
            );
        }
        if !commands.is_empty() {
            println!();
        }
    }

    if !commands.is_empty() {
        let width = commands
            .iter()
            .map(|k| k.chars().count())
            .max()
            .unwrap_or(0);
        println!(
            "{}\n",
            st.bold("Custom commands in src/commands/ (run with `ob run <name> [flags]`):")
        );
        for name in &commands {
            println!(
                "  {}  {}",
                st.bold_cyan(format!("{name:<width$}")),
                st.dim(format!("src/commands/{name}.tyl"))
            );
        }
    }
}

pub async fn eval(cwd: &Path, code: String, perms: PermissionFlags) -> Result<()> {
    let p = perms.resolve_with_manifest(cwd);
    let rt = OrbRuntime::new(cwd.to_path_buf(), p, None, Vec::new())?;
    rt.eval_source(&code, "=eval").await?;
    Ok(())
}

pub struct TestCommand {
    pub path: Option<PathBuf>,
    pub database: Option<String>,
    pub reset: bool,
    pub filter: Option<String>,
    pub no_migrate: bool,
    pub watch: bool,
    pub coverage: bool,
    pub lcov: Option<PathBuf>,
    pub json: bool,
    pub perms: PermissionFlags,
}

pub async fn test(cwd: &Path, cmd: TestCommand) -> Result<ExitCode> {
    // Tests run under the `test` profile unless the environment says otherwise, so a project's
    // config.test.toml applies without anyone remembering to set APP_ENV.
    crate::config::set_profile_default(Some(crate::test_isolation::TEST_PROFILE.to_string()));
    for warning in crate::test_isolation::isolation_warnings(cwd, cmd.database.is_some()) {
        eprintln!("warning: {warning}");
    }
    if let Some(url) = &cmd.database {
        if url.trim().is_empty() {
            anyhow::bail!(
                "--database needs a value (a SQLite path, postgres://... or mysql://...)"
            );
        }
        if cmd.reset && crate::config::AppConfig::load(cwd).is_prod() {
            anyhow::bail!(
                "--reset drops every table in the target database and is refused when APP_ENV is production"
            );
        }
        if cmd.reset {
            crate::test_isolation::check_reset_target(url)?;
        }
        crate::config::set_database_override(Some(url.clone()));
        if !cmd.json {
            println!(
                "Using database: {}",
                crate::config::redact_database_url(url)
            );
        }
    }
    let permissions = cmd.perms.resolve_with_manifest(cwd);
    let opts = test_runner::TestOptions {
        reset: cmd.reset,
        no_migrate: cmd.no_migrate,
        filter: cmd.filter.as_deref().filter(|f| !f.trim().is_empty()),
        coverage: cmd.coverage || cmd.lcov.is_some(),
        lcov: cmd.lcov.as_deref(),
        json: cmd.json,
    };
    if cmd.watch {
        test_runner::watch_tests(cwd, cmd.path.as_deref(), permissions, opts).await?;
        return Ok(ExitCode::SUCCESS);
    }
    let passed = test_runner::run_tests(cwd, cmd.path.as_deref(), permissions, opts).await?;
    if !passed {
        return Ok(ExitCode::from(1));
    }
    Ok(ExitCode::SUCCESS)
}

/// `--allow-*` flags if any were given, otherwise unrestricted (console and custom commands).
/// In agent mode, always enforces the project's agent-mode sandbox.
fn permissions_or_allow_all(cwd: &Path, perms: &PermissionFlags) -> permissions::Permissions {
    if crate::agent_mode::active() {
        return crate::agent_mode::permissions(cwd);
    }
    if perms.allow_all
        || perms.allow_read.is_some()
        || perms.allow_write.is_some()
        || perms.allow_net.is_some()
        || perms.allow_env.is_some()
        || perms.allow_run.is_some()
    {
        perms.to_permissions()
    } else {
        permissions::Permissions::allow_all()
    }
}

pub async fn console(cwd: &Path, perms: PermissionFlags) -> Result<()> {
    repl::run_console(cwd, permissions_or_allow_all(cwd, &perms)).await?;
    Ok(())
}

pub async fn custom(
    cwd: &Path,
    name: Option<String>,
    perms: PermissionFlags,
    args: Vec<String>,
) -> Result<()> {
    match name {
        None => {
            let found = discover_custom_commands(cwd);
            if found.is_empty() {
                println!("No custom commands found in src/commands/.");
                println!("Create one with: ob g command <name>");
            } else {
                println!("Custom project commands (src/commands/):");
                for c in found {
                    println!("  ob cmd {c}");
                }
            }
        }
        Some(cmd_name) => {
            let target = resolve_custom_command(cwd, &cmd_name).ok_or_else(|| {
                let known = discover_custom_commands(cwd);
                anyhow::anyhow!(
                    "custom command '{cmd_name}' not found in src/commands/ (create one with `ob g command {cmd_name}`){}",
                    crate::style::did_you_mean(&cmd_name, known.iter().map(String::as_str))
                )
            })?;
            let p = permissions_or_allow_all(cwd, &perms);
            let rt = OrbRuntime::new(cwd.to_path_buf(), p, None, args)?;
            rt.run_file(&target).await?;
        }
    }
    Ok(())
}
