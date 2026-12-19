use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::Result;

use crate::cli::*;
use crate::manifest::Manifest;
use crate::runtime::OrbRuntime;
use crate::{permissions, repl, runner, test_runner, watch};

pub async fn run_target(
    cwd: &Path,
    target: String,
    watch: bool,
    no_tui: bool,
    perms: PermissionFlags,
    args: Vec<String>,
) -> Result<ExitCode> {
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
        let manifest = Manifest::load(cwd)?;
        #[cfg(feature = "tui")]
        if target == "dev"
            && !no_tui
            && manifest.scripts.contains_key("dev")
            && crate::dev_panel::wanted()
        {
            let dir = cwd.to_path_buf();
            let script = manifest.scripts["dev"].clone();
            let code =
                tokio::task::spawn_blocking(move || crate::dev_panel::run(&dir, &script, &args))
                    .await??;
            return Ok(ExitCode::from((code & 0xff) as u8));
        }
        #[cfg(not(feature = "tui"))]
        let _ = no_tui;
        let code = runner::run_script(cwd, &manifest, &target, &args).await?;
        return Ok(ExitCode::from((code & 0xff) as u8));
    }
    Ok(ExitCode::SUCCESS)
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
fn permissions_or_allow_all(perms: &PermissionFlags) -> permissions::Permissions {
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
    repl::run_console(cwd, permissions_or_allow_all(&perms)).await?;
    Ok(())
}

pub async fn custom(
    cwd: &Path,
    name: Option<String>,
    perms: PermissionFlags,
    args: Vec<String>,
) -> Result<()> {
    let cmd_dir = cwd.join("src/commands");
    match name {
        None => {
            if !cmd_dir.is_dir() {
                println!("No custom commands found in src/commands/.");
                println!("Create one with: ob g command <name>");
            } else {
                let mut found = Vec::new();
                for entry in std::fs::read_dir(&cmd_dir)?.flatten() {
                    let p = entry.path();
                    if p.is_file()
                        && let Some(ext) = p.extension().and_then(|e| e.to_str())
                        && matches!(ext, "tyl" | "lua")
                        && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
                    {
                        found.push(stem.to_string());
                    }
                }
                found.sort();
                if found.is_empty() {
                    println!("No custom commands found in src/commands/.");
                } else {
                    println!("Custom project commands (src/commands/):");
                    for c in found {
                        println!("  ob cmd {c}");
                    }
                }
            }
        }
        Some(cmd_name) => {
            let clean = cmd_name.trim().replace([':', '-'], "_");
            let candidates = [
                cmd_dir.join(format!("{clean}.tyl")),
                cmd_dir.join(format!("{clean}.lua")),
                cmd_dir.join(format!("{}.tyl", cmd_name.replace(':', "/"))),
            ];
            let target = candidates.into_iter().find(|p| p.is_file()).ok_or_else(|| {
                        let known: Vec<String> = std::fs::read_dir(&cmd_dir)
                            .into_iter()
                            .flatten()
                            .flatten()
                            .filter_map(|e| {
                                e.path().file_stem().and_then(|s| s.to_str()).map(String::from)
                            })
                            .collect();
                        anyhow::anyhow!(
                            "custom command '{cmd_name}' not found in src/commands/ (create one with `ob g command {cmd_name}`){}",
                            crate::style::did_you_mean(&cmd_name, known.iter().map(String::as_str))
                        )
                    })?;
            let p = permissions_or_allow_all(&perms);
            let rt = OrbRuntime::new(cwd.to_path_buf(), p, None, args)?;
            rt.run_file(&target).await?;
        }
    }
    Ok(())
}
