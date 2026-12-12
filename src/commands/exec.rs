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
        if watch {
            watch::run_watch(cwd, &entry, permissions, args).await?;
        } else {
            let rt = OrbRuntime::new(cwd.to_path_buf(), permissions, None, args)?;
            rt.run_file(&entry).await?;
        }
    } else {
        let manifest = Manifest::load(cwd)?;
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

pub async fn test(
    cwd: &Path,
    path: Option<PathBuf>,
    database: Option<String>,
    reset: bool,
    filter: Option<String>,
    perms: PermissionFlags,
) -> Result<ExitCode> {
    // Tests run under the `test` profile unless the environment says otherwise, so a project's
    // config.test.toml applies without anyone remembering to set APP_ENV.
    crate::config::set_profile_default(Some(crate::test_isolation::TEST_PROFILE.to_string()));
    for warning in crate::test_isolation::isolation_warnings(cwd, database.is_some()) {
        eprintln!("warning: {warning}");
    }
    if let Some(url) = &database {
        if url.trim().is_empty() {
            anyhow::bail!(
                "--database needs a value (a SQLite path, postgres://... or mysql://...)"
            );
        }
        if reset && crate::config::AppConfig::load(cwd).is_prod() {
            anyhow::bail!(
                "--reset drops every table in the target database and is refused when APP_ENV is production"
            );
        }
        if reset {
            crate::test_isolation::check_reset_target(url)?;
        }
        crate::config::set_database_override(Some(url.clone()));
        println!(
            "Using database: {}",
            crate::config::redact_database_url(url)
        );
    }
    let passed = test_runner::run_tests(
        cwd,
        path.as_deref(),
        perms.resolve_with_manifest(cwd),
        reset,
        filter.as_deref().filter(|f| !f.trim().is_empty()),
    )
    .await?;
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
            println!();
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
            println!();
        }
        Some(cmd_name) => {
            let clean = cmd_name.trim().replace([':', '-'], "_");
            let candidates = [
                cmd_dir.join(format!("{clean}.tyl")),
                cmd_dir.join(format!("{clean}.lua")),
                cmd_dir.join(format!("{}.tyl", cmd_name.replace(':', "/"))),
            ];
            let target = candidates.into_iter().find(|p| p.is_file()).ok_or_else(|| {
                        anyhow::anyhow!(
                            "custom command '{cmd_name}' not found in src/commands/ (create one with `ob g command {cmd_name}`)"
                        )
                    })?;
            let p = permissions_or_allow_all(&perms);
            let rt = OrbRuntime::new(cwd.to_path_buf(), p, None, args)?;
            println!();
            let res = rt.run_file(&target).await;
            println!();
            res?;
        }
    }
    Ok(())
}
