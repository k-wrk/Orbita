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

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Context, Result};
use clap::Parser;
use tokio::task::JoinSet;

use crate::cli::{BuildTarget, CacheCommands, Cli, Commands, DbCommands, GenerateKind};
use crate::fetcher::Fetcher;
use crate::lockfile::{LockedPackage, Lockfile};
use crate::manifest::{Manifest, init_project};
use crate::pkg_cache::{
    GlobalCache, format_bytes, materialize_package, prune_materialized, remove_materialized,
};
use crate::runtime::OrbRuntime;
use crate::spec::{DependencySpec, PackageSpec};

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

    // Fase 3: Se este binário for um executável compilado com `orb build --compile`,
    // executa diretamente o app embutido em memória!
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

    let cli = Cli::parse();

    match cli.command {
        Commands::Init {
            name,
            web,
            api,
            cli,
            agent_init,
        } => {
            if agent_init && !web && !api && !cli && name.is_none() {
                let path = docs_cli::generate_agents_md(&cwd)?;
                let rel = path.strip_prefix(&cwd).unwrap_or(&path);
                println!("Generated AI agent guide:\n  + {}", rel.display());
            } else {
                if web {
                    let files = generator::init_web_project(&cwd, name)?;
                    println!("Initialized Orbita web project ({} file(s)):", files.len());
                    for f in files {
                        let rel = f.strip_prefix(&cwd).unwrap_or(&f);
                        println!("  + {}", rel.display());
                    }
                    println!("\nRun `ob run dev` to start the server with live reload.");
                } else if api {
                    let files = generator::init_api_project(&cwd, name)?;
                    println!("Initialized Orbita API project ({} file(s)):", files.len());
                    for f in files {
                        let rel = f.strip_prefix(&cwd).unwrap_or(&f);
                        println!("  + {}", rel.display());
                    }
                    println!(
                        "\nRun `ob run dev` to start the JSON API server (or `ob test` to run tests)."
                    );
                } else if cli {
                    let files = generator::init_cli_project(&cwd, name)?;
                    println!("Initialized Orbita CLI project ({} file(s)):", files.len());
                    for f in files {
                        let rel = f.strip_prefix(&cwd).unwrap_or(&f);
                        println!("  + {}", rel.display());
                    }
                    println!(
                        "\nRun `ob run src/main.tyl -- greet --name Orbita` or `ob run build` for a single binary."
                    );
                } else {
                    cmd_init(&cwd, name)?;
                }
                if agent_init {
                    let path = docs_cli::generate_agents_md(&cwd)?;
                    let rel = path.strip_prefix(&cwd).unwrap_or(&path);
                    println!("  + {} (AI agent guide)", rel.display());
                }
            }
        }
        Commands::Generate { kind } => match kind {
            GenerateKind::App { name } => {
                let files = generator::generate_app(&cwd, &name)?;
                println!("Generated app '{name}' ({} file(s)):", files.len());
                for f in files {
                    let rel = f.strip_prefix(&cwd).unwrap_or(&f);
                    println!("  + {}", rel.display());
                }
                println!(
                    "\nMount it in src/server.tyl:\n  :mount(\"/{name}\", \"src/apps/{name}/routes\")"
                );
            }
            GenerateKind::Route { spec } => {
                let files = generator::generate_route(&cwd, &spec)?;
                println!("Generated route '{spec}' ({} file(s)):", files.len());
                for f in files {
                    let rel = f.strip_prefix(&cwd).unwrap_or(&f);
                    println!("  + {}", rel.display());
                }
            }
            GenerateKind::Component { spec } => {
                let files = generator::generate_component(&cwd, &spec)?;
                println!("Generated component '{spec}' ({} file(s)):", files.len());
                for f in files {
                    let rel = f.strip_prefix(&cwd).unwrap_or(&f);
                    println!("  + {}", rel.display());
                }
            }
            GenerateKind::Migration { name } => {
                let path = migrations::generate_migration(&cwd, &name)?;
                let rel = path.strip_prefix(&cwd).unwrap_or(&path);
                println!("Generated migration:\n  + {}", rel.display());
            }
            GenerateKind::Auth => {
                let files = generator::generate_auth(&cwd)?;
                println!("Generated Auth module ({} file(s)):", files.len());
                for f in files {
                    let rel = f.strip_prefix(&cwd).unwrap_or(&f);
                    println!("  + {}", rel.display());
                }
            }
            GenerateKind::Command { name } => {
                let path = generator::generate_command(&cwd, &name)?;
                let rel = path.strip_prefix(&cwd).unwrap_or(&path);
                println!("Generated custom command:\n  + {}", rel.display());
            }
        },
        Commands::Db { command } => match command {
            DbCommands::Migrate => {
                let applied = migrations::run_migrations(&cwd)?;
                if applied.is_empty() {
                    println!("Database is up to date (no pending migrations).");
                } else {
                    println!("Applied {} migration(s):", applied.len());
                    for name in applied {
                        println!("  [OK] {name}");
                    }
                }
            }
            DbCommands::Rollback { steps } => {
                let rolled = migrations::rollback_migrations(&cwd, steps)?;
                if rolled.is_empty() {
                    println!("Nothing to roll back.");
                } else {
                    println!("Rolled back {} migration(s):", rolled.len());
                    for name in rolled {
                        println!("  [DOWN] {name}");
                    }
                }
            }
            DbCommands::Seed { path } => {
                let seed_file = if let Some(p) = path {
                    if p.is_absolute() { p } else { cwd.join(p) }
                } else {
                    let c1 = cwd.join("seeds/seed.tyl");
                    let c2 = cwd.join("database/seed.tyl");
                    if c1.is_file() { c1 } else { c2 }
                };
                if !seed_file.is_file() {
                    anyhow::bail!(
                        "seed script not found (expected '{}' or pass a path to `ob db seed <path>`)",
                        seed_file.display()
                    );
                }
                let rt = OrbRuntime::new(
                    cwd.clone(),
                    permissions::Permissions::allow_all(),
                    None,
                    Vec::new(),
                )?;
                rt.run_file(&seed_file).await?;
                println!("Database seeded via {}", seed_file.display());
            }
            DbCommands::Status => {
                let list = migrations::migration_status(&cwd)?;
                if list.is_empty() {
                    println!("No migrations found in migrations/.");
                } else {
                    for m in list {
                        let tag = if m.applied { "applied" } else { "pending" };
                        println!("  [{tag}] {}", m.name);
                    }
                }
            }
        },
        Commands::Add { spec } => {
            cmd_add(&cwd, &spec).await?;
        }
        Commands::Remove { alias } => {
            cmd_remove(&cwd, &alias)?;
        }
        Commands::Sync => {
            cmd_sync(&cwd).await?;
        }
        Commands::Run {
            target,
            watch,
            perms,
            args,
        } => {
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
                let permissions = perms.resolve_with_manifest(&cwd);
                if watch {
                    watch::run_watch(&cwd, &entry, permissions, args).await?;
                } else {
                    let rt = OrbRuntime::new(cwd, permissions, None, args)?;
                    rt.run_file(&entry).await?;
                }
            } else {
                let manifest = Manifest::load(&cwd)?;
                let code = runner::run_script(&cwd, &manifest, &target, &args).await?;
                return Ok(ExitCode::from((code & 0xff) as u8));
            }
        }
        Commands::Eval { code, perms } => {
            let p = perms.resolve_with_manifest(&cwd);
            let rt = OrbRuntime::new(cwd, p, None, Vec::new())?;
            rt.eval_source(&code, "=eval").await?;
        }
        Commands::Test { path, perms } => {
            let passed =
                test_runner::run_tests(&cwd, path.as_deref(), perms.resolve_with_manifest(&cwd))
                    .await?;
            if !passed {
                return Ok(ExitCode::from(1));
            }
        }
        Commands::Repl { perms } => {
            repl::run_repl(&cwd, perms.resolve_with_manifest(&cwd)).await?;
        }
        Commands::Console { perms } => {
            let p = if perms.allow_all
                || perms.allow_read.is_some()
                || perms.allow_write.is_some()
                || perms.allow_net.is_some()
                || perms.allow_env.is_some()
                || perms.allow_run.is_some()
            {
                perms.to_permissions()
            } else {
                permissions::Permissions::allow_all()
            };
            repl::run_console(&cwd, p).await?;
        }
        Commands::Build {
            entry,
            compile,
            target,
            output,
            embed,
            perms,
        } => {
            cmd_build(&cwd, &entry, compile, target, output, &embed, perms)?;
        }
        Commands::Tree => {
            let manifest = Manifest::load(&cwd)?;
            let lockfile = Lockfile::load_or_default(&cwd)?;
            let cache = GlobalCache::open()?;
            runner::print_tree(&cwd, &manifest, &lockfile, &cache);
        }
        Commands::Cache { command } => match command {
            CacheCommands::Clean { dry_run } => {
                cmd_cache_clean(dry_run)?;
            }
        },
        Commands::Fmt { check, paths } => {
            fmt_lint::run_fmt(&paths, check)?;
        }
        Commands::Lint { paths } => {
            fmt_lint::run_lint(&paths)?;
        }
        Commands::Lsp => {
            lsp::run_lsp_stdio()?;
        }
        Commands::Cmd { name, perms, args } => {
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
                    let p = if perms.allow_all
                        || perms.allow_read.is_some()
                        || perms.allow_write.is_some()
                        || perms.allow_net.is_some()
                        || perms.allow_env.is_some()
                        || perms.allow_run.is_some()
                    {
                        perms.to_permissions()
                    } else {
                        permissions::Permissions::allow_all()
                    };
                    let rt = OrbRuntime::new(cwd.clone(), p, None, args)?;
                    println!();
                    let res = rt.run_file(&target).await;
                    println!();
                    res?;
                }
            }
        }
        Commands::Docs { topic } => {
            docs_cli::print_docs(topic.as_deref())?;
        }
        Commands::Search { query } => {
            docs_cli::search_docs(&query)?;
        }
        Commands::Tailwind { args } => {
            let code = tailwind::run_tailwind(&args).await?;
            if code != 0 {
                return Ok(ExitCode::from(code as u8));
            }
        }
    }

    Ok(ExitCode::SUCCESS)
}

fn cmd_init(project_dir: &Path, name: Option<String>) -> Result<()> {
    let (manifest_path, gitignore_updated) = init_project(project_dir, name)?;
    println!("Created manifest at {}", manifest_path.display());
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
        println!("Created entry file at {}", entry_path.display());
    }

    Ok(())
}

fn cmd_build(
    project_dir: &Path,
    entry: &Path,
    compile: bool,
    target: BuildTarget,
    output: Option<PathBuf>,
    embed: &[String],
    perms: crate::cli::PermissionFlags,
) -> Result<()> {
    let entry_path = if entry.is_absolute() {
        entry.to_path_buf()
    } else {
        project_dir.join(entry)
    };

    if compile {
        if let Ok(n) = js_compiler::compile_project_islands(project_dir)
            && n > 0
        {
            println!("Compiled {n} island module(s) into public/islands/.");
        }
        let out_path = output.unwrap_or_else(|| {
            let stem = entry_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("app");
            let filename = if cfg!(windows) {
                format!("{stem}.exe")
            } else {
                stem.to_string()
            };
            project_dir.join("dist").join(filename)
        });

        let report = bundler::compile_single_executable(
            project_dir,
            &entry_path,
            &out_path,
            perms.resolve_with_manifest(project_dir),
            embed,
        )?;
        println!(
            "Compiled executable at {} ({}, {} script(s), {} embedded asset(s)).",
            report.output_path.display(),
            format_bytes(report.total_bytes),
            report.script_files,
            report.embedded_assets
        );
        return Ok(());
    }

    let raw = std::fs::read_to_string(&entry_path)
        .with_context(|| format!("failed to read '{}'", entry_path.display()))?;
    let entry_str = entry_path.to_string_lossy();

    match target {
        BuildTarget::Js => {
            let js = js_compiler::compile_to_js(&raw, &entry_str)?;
            let out_path = output.unwrap_or_else(|| {
                let stem = entry_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("bundle");
                project_dir.join("dist").join(format!("{stem}.js"))
            });
            if let Some(parent) = out_path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&out_path, js)?;
            println!("JavaScript generated at {}", out_path.display());
        }
        BuildTarget::Luau => {
            let transpiled = if luax::is_luax_extension(&entry_str) {
                luax::transpile_luax(&raw)?
            } else {
                raw
            };
            let out_path = output.unwrap_or_else(|| {
                let stem = entry_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("bundle");
                project_dir.join("dist").join(format!("{stem}.lua"))
            });
            if let Some(parent) = out_path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&out_path, transpiled)?;
            println!("Luau output generated at {}", out_path.display());
        }
    }

    Ok(())
}

async fn cmd_add(project_dir: &Path, raw_spec: &str) -> Result<()> {
    let dep = DependencySpec::parse(raw_spec)?;
    let mut manifest = Manifest::load(project_dir)?;
    let previous_manifest = manifest.clone();

    manifest.set_dependency(dep.alias.clone(), &dep.package);
    manifest.save(project_dir)?;

    if let Err(err) = sync_project(project_dir).await {
        let _ = previous_manifest.save(project_dir);
        return Err(err);
    }

    println!(
        "Added and synced dependency '{}' ({}).",
        dep.alias, dep.package
    );
    Ok(())
}

fn cmd_remove(project_dir: &Path, alias: &str) -> Result<()> {
    let mut manifest = Manifest::load(project_dir)?;
    let removed_spec = manifest.remove_dependency(alias)?;
    manifest.save(project_dir)?;

    let mut lockfile = Lockfile::load_or_default(project_dir)?;
    if lockfile.remove(alias) && Lockfile::path_in(project_dir).exists() {
        lockfile.save(project_dir)?;
    }

    let removed_dir = remove_materialized(project_dir, alias)?;

    println!("Removed dependency '{alias}' ({removed_spec}) from ob.toml.");
    if removed_dir {
        println!("Removed .ob/packages/{alias}/ directory.");
    }
    Ok(())
}

async fn cmd_sync(project_dir: &Path) -> Result<()> {
    sync_project(project_dir).await
}

struct SyncOutcome {
    locked: LockedPackage,
    from_cache: bool,
    downloaded_bytes: u64,
    hardlinked_files: usize,
    copied_files: usize,
}

async fn sync_project(project_dir: &Path) -> Result<()> {
    let started = Instant::now();
    let manifest = Manifest::load(project_dir)?;
    let mut lockfile = Lockfile::load_or_default(project_dir)?;
    let cache = GlobalCache::open()?;
    let fetcher = Fetcher::new()?;

    let deps = manifest.parsed_dependencies()?;
    let active_aliases: HashSet<String> = deps.iter().map(|(alias, _)| alias.clone()).collect();

    if deps.is_empty() {
        lockfile.retain_names(&active_aliases);
        if Lockfile::path_in(project_dir).exists() {
            lockfile.save(project_dir)?;
        }
        let pruned = prune_materialized(project_dir, &active_aliases)?;
        if !pruned.is_empty() {
            println!("Pruned orphaned packages: {}", pruned.join(", "));
        }
        println!("No dependencies declared in ob.toml.");
        return Ok(());
    }

    let mut tasks: JoinSet<Result<SyncOutcome>> = JoinSet::new();

    for (alias, spec) in deps {
        let locked_entry = lockfile
            .get(&alias)
            .filter(|entry| entry.matches_spec(&spec.source(), &spec.reference))
            .cloned();

        let cache_clone = cache.clone();
        let fetcher_clone = fetcher.clone();
        let project_dir_clone = project_dir.to_path_buf();

        tasks.spawn(async move {
            sync_single_dependency(
                alias,
                spec,
                locked_entry,
                cache_clone,
                fetcher_clone,
                project_dir_clone,
            )
            .await
        });
    }

    let mut outcomes = Vec::new();
    while let Some(res) = tasks.join_next().await {
        let outcome = res.context("falha interna em tarefa concorrente de sincronização")??;
        outcomes.push(outcome);
    }

    outcomes.sort_by(|a, b| a.locked.name.cmp(&b.locked.name));

    let mut downloaded_count = 0usize;
    let mut cached_count = 0usize;
    let mut total_bytes = 0u64;

    for outcome in outcomes {
        if outcome.from_cache {
            cached_count += 1;
            println!(
                "  [cache] {} ({}@{}) sha256:{} ({} hardlinks, {} cópias)",
                outcome.locked.name,
                outcome.locked.source,
                outcome.locked.requested,
                outcome.locked.short_sha256(),
                outcome.hardlinked_files,
                outcome.copied_files
            );
        } else {
            downloaded_count += 1;
            total_bytes += outcome.downloaded_bytes;
            println!(
                "  [fetch] {} ({}@{}) {} sha256:{} ({} hardlinks, {} cópias)",
                outcome.locked.name,
                outcome.locked.source,
                outcome.locked.requested,
                format_bytes(outcome.downloaded_bytes),
                outcome.locked.short_sha256(),
                outcome.hardlinked_files,
                outcome.copied_files
            );
        }
        lockfile.upsert(outcome.locked);
    }

    lockfile.retain_names(&active_aliases);
    lockfile.save(project_dir)?;

    let pruned = prune_materialized(project_dir, &active_aliases)?;
    for removed in pruned {
        println!("  [prune] .ob/packages/{removed}/ removido");
    }

    let elapsed_ms = started.elapsed().as_millis();
    if downloaded_count > 0 {
        println!(
            "Synced in {elapsed_ms}ms ({downloaded_count} fetched [{}], {cached_count} from cache).",
            format_bytes(total_bytes)
        );
    } else {
        println!("Synced in {elapsed_ms}ms ({cached_count} from cache).");
    }

    Ok(())
}

async fn sync_single_dependency(
    alias: String,
    spec: PackageSpec,
    locked_entry: Option<LockedPackage>,
    cache: GlobalCache,
    fetcher: Fetcher,
    project_dir: PathBuf,
) -> Result<SyncOutcome> {
    if let Some(ref locked) = locked_entry {
        let cache_for_verify = cache.clone();
        let owner = spec.owner.clone();
        let repo = spec.repo.clone();
        let expected_sha = locked.sha256.clone();

        let valid_in_cache = tokio::task::spawn_blocking(move || {
            cache_for_verify.verify_package(&owner, &repo, &expected_sha)
        })
        .await
        .context("falha ao verificar integridade no cache")??;

        if valid_in_cache {
            let pkg_dir = cache.package_dir(&spec.owner, &spec.repo, &locked.sha256);
            let alias_clone = alias.clone();
            let stats = tokio::task::spawn_blocking(move || {
                materialize_package(&pkg_dir, &project_dir, &alias_clone)
            })
            .await
            .context("falha ao materializar pacote do cache")??;

            return Ok(SyncOutcome {
                locked: locked.clone(),
                from_cache: true,
                downloaded_bytes: 0,
                hardlinked_files: stats.hardlinked_files,
                copied_files: stats.copied_files,
            });
        }
    }

    let fetched = fetcher.fetch_to_staging(&spec, &cache).await?;

    if let Some(ref locked) = locked_entry
        && let Err(err) = locked.verify_sha256(&fetched.sha256)
    {
        fetched.cleanup();
        return Err(err.into());
    }

    let sha256 = fetched.sha256.clone();
    let resolved_rev = fetched
        .resolved_rev
        .clone()
        .or_else(|| locked_entry.as_ref().and_then(|l| l.resolved_rev.clone()));
    let downloaded_bytes = fetched.downloaded_bytes;
    let staging_root = fetched.staging_root.clone();
    let extracted_dir = fetched.extracted_dir.clone();

    let owner = spec.owner.clone();
    let repo = spec.repo.clone();
    let sha_for_store = sha256.clone();
    let alias_for_mat = alias.clone();

    let stats = tokio::task::spawn_blocking(move || -> Result<pkg_cache::MaterializeStats> {
        let cached_dir = cache.store_extracted(&owner, &repo, &extracted_dir, &sha_for_store)?;
        let _ = std::fs::remove_dir_all(&staging_root);
        let stats = materialize_package(&cached_dir, &project_dir, &alias_for_mat)?;
        Ok(stats)
    })
    .await
    .context("falha ao armazenar e materializar pacote")??;

    let locked = LockedPackage {
        name: alias,
        source: spec.source(),
        requested: spec.reference,
        resolved_rev,
        sha256,
    };

    Ok(SyncOutcome {
        locked,
        from_cache: false,
        downloaded_bytes,
        hardlinked_files: stats.hardlinked_files,
        copied_files: stats.copied_files,
    })
}

fn cmd_cache_clean(dry_run: bool) -> Result<()> {
    let cache = GlobalCache::open()?;
    let report = cache.clean(dry_run)?;

    if report.dry_run {
        println!(
            "[dry-run] Cache at {}: {} package(s), {} file(s), {} would be freed.",
            report.root.display(),
            report.packages_count,
            report.files_count,
            format_bytes(report.bytes_freed)
        );
    } else {
        println!(
            "Cleaned cache at {}: {} package(s), {} file(s), {} freed.",
            report.root.display(),
            report.packages_count,
            report.files_count,
            format_bytes(report.bytes_freed)
        );
    }

    Ok(())
}
