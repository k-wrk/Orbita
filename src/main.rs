//! `ob` — the Orbita command line. All logic lives in the `orbita` library.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::Parser;

use orbita::cli::{CacheCommands, Cli, Commands, SelfCommands};
use orbita::commands::{
    build, cache, config, db, deps, doctor, exec, generate, init, queue, resource, routes, tasks,
    toolchain,
};
use orbita::runtime::OrbRuntime;
use orbita::{bundler, docs_cli, error_fmt, fmt_lint, lsp, repl, tailwind};

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(code) => code,
        Err(err) => {
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            eprint!(
                "{}",
                error_fmt::format_terminal_error(&format!("{err:#}"), &cwd, None)
            );
            ExitCode::from(1)
        }
    }
}

async fn run() -> Result<ExitCode> {
    let cwd = std::env::current_dir().context("failed to determine current working directory")?;

    // A binary produced by `ob build --compile` runs its embedded app directly.
    if let Some(bundle) = bundler::try_load_embedded_bundle()? {
        let script_args: Vec<String> = std::env::args().skip(1).collect();
        let rt = OrbRuntime::new(
            cwd,
            bundle.meta.permissions,
            Some(bundle.files),
            script_args,
        )?;
        rt.run_embedded_entry(&bundle.meta.entry).await?;
        return Ok(ExitCode::SUCCESS);
    }

    let command = Cli::parse().command;
    // A project that pins an Orbita version runs on that version. `install` and `self` are what
    // fix a mismatch, so they never hand over; `doctor` reports a missing version instead of
    // refusing.
    if !matches!(command, Commands::Install { .. } | Commands::SelfCmd { .. }) {
        orbita::toolchain::dispatch_if_needed(&cwd, matches!(command, Commands::Doctor { .. }))?;
    }
    // Commands that start the application refuse a configuration that would silently fall back
    // to defaults. `doctor` and `config show` report instead of refusing.
    if matches!(
        command,
        Commands::Run { .. }
            | Commands::Test { .. }
            | Commands::Db { .. }
            | Commands::Routes { .. }
            | Commands::Worker { .. }
            | Commands::Queue { .. }
            | Commands::Console { .. }
            | Commands::Cmd { .. }
    ) {
        orbita::config_check::enforce(&cwd)?;
    }

    match command {
        Commands::Init {
            name,
            web,
            api,
            cli,
            agent_init,
        } => init::init(&cwd, name, web, api, cli, agent_init)?,
        Commands::Generate { kind } => generate::generate(&cwd, kind)?,
        Commands::Resource { command } => resource::resource(&cwd, command)?,
        Commands::Db { command } => db::db(&cwd, command).await?,
        Commands::Add { spec } => deps::cmd_add(&cwd, &spec).await?,
        Commands::Remove { alias } => deps::cmd_remove(&cwd, &alias)?,
        Commands::Sync => deps::cmd_sync(&cwd).await?,
        Commands::Tree => deps::tree(&cwd).await?,
        Commands::Run {
            target,
            watch,
            perms,
            args,
        } => {
            return exec::run_target(&cwd, target, watch, perms, args).await;
        }
        Commands::Config { command } => config::config(&cwd, command)?,
        Commands::Tasks { json } => tasks::tasks(&cwd, json)?,
        Commands::Doctor { json, strict } => return doctor::doctor(&cwd, json, strict).await,
        Commands::Routes { file, json, perms } => routes::routes(&cwd, file, json, perms).await?,
        Commands::Worker {
            file,
            queue: queues,
            concurrency,
            max_jobs,
            max_time,
            sleep,
            stop_when_empty,
            grace,
            perms,
        } => {
            queue::worker(
                &cwd,
                file,
                queue::WorkerArgs {
                    queues,
                    concurrency,
                    max_jobs,
                    max_time,
                    sleep,
                    stop_when_empty,
                    grace,
                },
                perms,
            )
            .await?
        }
        Commands::Queue { args, perms } => queue::command(&cwd, args, perms)?,
        Commands::Eval { code, perms } => exec::eval(&cwd, code, perms).await?,
        Commands::Test {
            path,
            database,
            reset,
            filter,
            perms,
        } => return exec::test(&cwd, path, database, reset, filter, perms).await,
        Commands::Repl { perms } => repl::run_repl(&cwd, perms.resolve_with_manifest(&cwd)).await?,
        Commands::Console { perms } => exec::console(&cwd, perms).await?,
        Commands::Cmd { name, perms, args } => exec::custom(&cwd, name, perms, args).await?,
        Commands::Build {
            entry,
            compile,
            target,
            output,
            embed,
            perms,
        } => build::cmd_build(&cwd, &entry, compile, target, output, &embed, perms)?,
        Commands::Install { version, yes } => toolchain::install(&cwd, version, yes).await?,
        Commands::SelfCmd { command } => match command {
            SelfCommands::List => toolchain::list(&cwd)?,
        },
        Commands::Cache { command } => match command {
            CacheCommands::Clean { dry_run } => cache::cmd_cache_clean(dry_run)?,
        },
        Commands::Fmt { check, paths } => fmt_lint::run_fmt(&paths, check)?,
        Commands::Lint { paths } => fmt_lint::run_lint(&paths)?,
        Commands::Lsp => lsp::run_lsp_stdio()?,
        Commands::Docs { topic } => docs_cli::print_docs(topic.as_deref())?,
        Commands::Search { query } => docs_cli::search_docs(&query)?,
        Commands::Tailwind { args } => {
            let code = tailwind::run_tailwind(&args).await?;
            if code != 0 {
                return Ok(ExitCode::from(code as u8));
            }
        }
    }

    Ok(ExitCode::SUCCESS)
}
