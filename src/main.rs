// Style lints that the codebase accepts on purpose (large Lua-binding signatures).
#![allow(
    clippy::too_many_arguments,
    clippy::type_complexity,
    clippy::enum_variant_names,
    clippy::needless_range_loop,
    clippy::match_like_matches_macro,
    clippy::explicit_counter_loop,
    clippy::unnecessary_sort_by
)]
mod bundler;
mod cli;
mod commands;
mod config;
mod doc_contract;
mod docs_cli;
mod error_fmt;
mod fetcher;
mod fmt_lint;
mod generator;
mod js_compiler;
mod lockfile;
mod lsp;
mod luax;
mod manifest;
mod migrations;
mod permissions;
mod pkg_cache;
mod repl;
mod runner;
mod runtime;
mod spec;
mod tailwind;
mod template;
mod test_runner;
mod watch;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::Parser;

use crate::cli::{CacheCommands, Cli, Commands};
use crate::commands::{build, cache, db, deps, exec, generate, init};
use crate::runtime::OrbRuntime;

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

    match Cli::parse().command {
        Commands::Init {
            name,
            web,
            api,
            cli,
            agent_init,
        } => init::init(&cwd, name, web, api, cli, agent_init)?,
        Commands::Generate { kind } => generate::generate(&cwd, kind)?,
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
        Commands::Eval { code, perms } => exec::eval(&cwd, code, perms).await?,
        Commands::Test { path, perms } => return exec::test(&cwd, path, perms).await,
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
