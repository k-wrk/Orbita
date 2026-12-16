use std::path::Path;

use anyhow::Result;

use crate::cli::*;
use crate::runtime::OrbRuntime;
use crate::runtime::db::{collected_tables, set_collect_mode};
use crate::runtime::router;
use crate::{migrations, permissions, schema_diff};

use super::routes::resolve_entry;

/// The PostgreSQL and MySQL clients are synchronous and start a runtime of their own, which panics
/// on a thread that is driving async tasks. Every database call from a command goes through here.
fn blocking<T>(f: impl FnOnce() -> T) -> T {
    tokio::task::block_in_place(f)
}

pub async fn db(cwd: &Path, command: DbCommands) -> Result<()> {
    match command {
        DbCommands::Migrate {
            generate: true,
            name,
        } => {
            generate_from_models(cwd, name).await?;
        }
        DbCommands::Migrate { .. } => {
            let applied = blocking(|| migrations::run_migrations(cwd))?;
            if applied.is_empty() {
                println!("Database is up to date (no pending migrations).");
            } else {
                println!("Applied {} migration(s):", applied.len());
                for name in applied {
                    println!("  [{}] {name}", crate::style::Style::stdout().green("OK"));
                }
            }
        }
        DbCommands::Rollback { steps } => {
            let rolled = blocking(|| migrations::rollback_migrations(cwd, steps))?;
            if rolled.is_empty() {
                println!("Nothing to roll back.");
            } else {
                println!("Rolled back {} migration(s):", rolled.len());
                for name in rolled {
                    println!(
                        "  [{}] {name}",
                        crate::style::Style::stdout().yellow("DOWN")
                    );
                }
            }
        }
        DbCommands::Seed { path, only, force } => seed(cwd, path, only, force).await?,
        DbCommands::Prepare { no_seed } => prepare(cwd, no_seed).await?,
        DbCommands::Prune { dry_run } => prune_expired(cwd, dry_run).await?,
        DbCommands::Status => {
            let list = blocking(|| migrations::migration_status(cwd))?;
            if list.is_empty() {
                println!("No migrations found in migrations/.");
            } else {
                for m in list {
                    let st = crate::style::Style::stdout();
                    let tag = if m.applied {
                        st.green("applied")
                    } else {
                        st.yellow("pending")
                    };
                    println!("  [{tag}] {}", m.name);
                }
            }
            let seeds = blocking(|| migrations::seed_status(cwd))?;
            if !seeds.is_empty() {
                println!("Seeds:");
                for s in seeds {
                    let st = crate::style::Style::stdout();
                    let tag = match s.state {
                        migrations::SeedState::Applied => st.green("applied"),
                        migrations::SeedState::Pending => st.yellow("pending"),
                        migrations::SeedState::Changed => st.yellow("changed"),
                    };
                    println!("  [{tag}] {}", s.name);
                }
            }
        }
    }
    Ok(())
}

/// Files that conventionally declare models, loaded in addition to the entry point.
fn model_files(cwd: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut push_dir = |dir: std::path::PathBuf, only: Option<&str>| {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            return;
        };
        let mut files: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        files.sort();
        for p in files {
            let is_src = matches!(
                p.extension().and_then(|e| e.to_str()),
                Some("tyl") | Some("lua")
            );
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
            if p.is_file() && is_src && !stem.ends_with("_test") && only.is_none_or(|o| stem == o) {
                out.push(p);
            }
        }
    };
    push_dir(cwd.join("src/models"), None);
    if let Ok(rd) = std::fs::read_dir(cwd.join("src/apps")) {
        let mut apps: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        apps.sort();
        for app in apps {
            push_dir(app, Some("model"));
        }
    }
    out
}

/// `ob db migrate --generate`: loads the models without touching the database, diffs them
/// against the live schema and writes the difference as a new migration. Nothing is applied.
async fn generate_from_models(cwd: &Path, name: Option<String>) -> Result<()> {
    let pending: Vec<_> = blocking(|| migrations::migration_status(cwd))?
        .into_iter()
        .filter(|m| !m.applied)
        .collect();
    if !pending.is_empty() {
        anyhow::bail!(
            "{} migration(s) are still pending (first: {}). Run `ob db migrate` first, so the \
             diff is taken against an up-to-date database.",
            pending.len(),
            pending[0].name
        );
    }

    set_collect_mode(true);
    router::set_dump_mode(true);
    let loaded = load_models(cwd).await;
    router::set_dump_mode(false);
    set_collect_mode(false);
    loaded?;

    let models = collected_tables();
    if models.is_empty() {
        anyhow::bail!(
            "no models found. Declare tables with `conn:table(name, columns)` in src/models/*.tyl, \
             src/apps/<app>/model.tyl, or in a file that src/main.tyl requires."
        );
    }

    let (dialect, live) = blocking(|| migrations::live_schema(cwd))?;
    let plan = schema_diff::diff(&models, &live, dialect);

    for note in &plan.notes {
        println!("  {} {note}", crate::style::Style::stdout().yellow("note:"));
    }
    if plan.is_empty() {
        if plan.notes.is_empty() {
            println!(
                "The database already matches {} model table(s); nothing to generate.",
                models.len()
            );
        } else {
            println!("No safe change to generate; see the notes above.");
        }
        return Ok(());
    }
    let path = migrations::generate_migration_with_sql(
        cwd,
        name.as_deref().unwrap_or("schema_sync"),
        &plan.up.join("\n\n"),
        &plan.down.join("\n"),
    )?;
    println!("Wrote {} ({} statement(s)).", path.display(), plan.up.len());
    println!("Review it, then apply it with `ob db migrate`.");
    Ok(())
}

async fn load_models(cwd: &Path) -> Result<()> {
    let rt = OrbRuntime::new(
        cwd.to_path_buf(),
        permissions::Permissions::allow_all(),
        None,
        Vec::new(),
    )?;
    if let Ok(entry) = resolve_entry(cwd, None) {
        rt.run_file(&entry)
            .await
            .map_err(|e| anyhow::anyhow!("while loading {}: {e:#}", entry.display()))?;
    }
    for file in model_files(cwd) {
        rt.run_file(&file)
            .await
            .map_err(|e| anyhow::anyhow!("while loading {}: {e:#}", file.display()))?;
    }
    Ok(())
}

/// The seed script: the one given, or `seeds/seed.tyl`, or `database/seed.tyl`.
fn seed_path(cwd: &Path, given: Option<std::path::PathBuf>) -> std::path::PathBuf {
    if let Some(p) = given {
        return if p.is_absolute() { p } else { cwd.join(p) };
    }
    let c1 = cwd.join("seeds/seed.tyl");
    if c1.is_file() {
        c1
    } else {
        cwd.join("database/seed.tyl")
    }
}

/// `ob db seed`: runs the seeds that have not run, in name order, and records each one with the
/// checksum of its file. A seed whose file changed after it ran is reported and left alone;
/// `--force` runs the selected seeds again. A path runs that one script and records nothing.
async fn seed(
    cwd: &Path,
    path: Option<std::path::PathBuf>,
    only: Option<String>,
    force: bool,
) -> Result<()> {
    if path.is_some() {
        let seed_file = seed_path(cwd, path);
        if !seed_file.is_file() {
            anyhow::bail!(
                "seed script not found (expected '{}' or pass a path to `ob db seed <path>`)",
                seed_file.display()
            );
        }
        run_seed(cwd, &seed_file).await?;
        println!("Database seeded via {}", seed_file.display());
        return Ok(());
    }
    let files = migrations::seed_files(cwd)?;
    if files.is_empty() {
        anyhow::bail!(
            "seed script not found (expected seeds/*.tyl, '{}' or pass a path to `ob db seed <path>`)",
            cwd.join("database/seed.tyl").display()
        );
    }
    if let Some(name) = &only
        && !files.iter().any(|f| &f.name == name)
    {
        let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
        anyhow::bail!("no seed named '{name}' (seeds: {})", names.join(", "));
    }
    let ran = run_recorded(cwd, &files, only.as_deref(), force, true).await?;
    match ran.as_slice() {
        [] => println!("Nothing to seed."),
        [one] => println!("Database seeded via {}", one.path.display()),
        many => println!("Database seeded: {} seed(s).", many.len()),
    }
    Ok(())
}

/// Runs the seeds that are due (all, or `only`), recording each one. `verbose` prints a line per seed.
macro_rules! say {
    ($verbose:expr, $($arg:tt)*) => {
        if $verbose {
            println!($($arg)*);
        }
    };
}

async fn run_recorded<'a>(
    cwd: &Path,
    files: &'a [migrations::SeedFile],
    only: Option<&str>,
    force: bool,
    verbose: bool,
) -> Result<Vec<&'a migrations::SeedFile>> {
    let st = crate::style::Style::stdout();
    let mut session = blocking(|| migrations::SeedSession::open(cwd))?;
    let mut ran: Vec<&migrations::SeedFile> = Vec::new();
    let mut failure = None;
    for f in files.iter().filter(|f| only.is_none_or(|o| f.name == o)) {
        match (session.state(f), force) {
            (migrations::SeedState::Applied, false) => {
                say!(
                    verbose,
                    "  [{}] {} (already ran)",
                    st.yellow("skip"),
                    f.name
                );
                continue;
            }
            (migrations::SeedState::Changed, false) => {
                say!(
                    verbose,
                    "  [{}] {} changed since it ran; `ob db seed --only {} --force` runs it again",
                    st.yellow("changed"),
                    f.name,
                    f.name
                );
                continue;
            }
            _ => {}
        }
        if let Err(e) = run_seed(cwd, &f.path).await {
            failure = Some(e.context(format!("seed '{}' failed", f.name)));
            break;
        }
        if let Err(e) = blocking(|| session.record(f)) {
            failure = Some(e);
            break;
        }
        say!(verbose, "  [{}] {}", st.green("OK"), f.name);
        ran.push(f);
    }
    blocking(|| drop(session));
    match failure {
        Some(e) => Err(e),
        None => Ok(ran),
    }
}

async fn run_seed(cwd: &Path, seed_file: &Path) -> Result<()> {
    let rt = OrbRuntime::new(
        cwd.to_path_buf(),
        permissions::Permissions::allow_all(),
        None,
        Vec::new(),
    )?;
    rt.run_file(seed_file).await?;
    Ok(())
}

/// `ob db prune`: calls `prune_expired()` (or counts `expired()` with `--dry-run`) on the model of
/// every resource that declares an `expires_in` field.
async fn prune_expired(cwd: &Path, dry_run: bool) -> Result<()> {
    let mut targets = Vec::new();
    for name in crate::generator::resource_names(cwd)? {
        let r = crate::generator::load_resource(cwd, &name)?;
        if r.expiry().is_some() {
            targets.push(r.name.clone());
        }
    }
    if targets.is_empty() {
        println!("No resource has an expires_in field: nothing to prune.");
        return Ok(());
    }
    let rt = OrbRuntime::new(
        cwd.to_path_buf(),
        permissions::Permissions::allow_all(),
        None,
        Vec::new(),
    )?;
    for name in targets {
        let script = if dry_run {
            format!(
                "local Model = require(\"@src/apps/{name}/model\")\nprint(\"{name}: \" .. tostring(Model:expired():count()) .. \" expired row(s)\")\n"
            )
        } else {
            format!(
                "local Model = require(\"@src/apps/{name}/model\")\nprint(\"{name}: \" .. tostring(Model:prune_expired() or 0) .. \" expired row(s) removed\")\n"
            )
        };
        rt.eval_source(&script, "@db_prune").await?;
    }
    Ok(())
}

/// `ob db prepare`: apply pending migrations and, when the database had none applied before
/// (a fresh one), run the seed script. Running it again changes nothing.
async fn prepare(cwd: &Path, no_seed: bool) -> Result<()> {
    let was_fresh = !blocking(|| migrations::migration_status(cwd))?
        .iter()
        .any(|m| m.applied);
    let applied = blocking(|| migrations::run_migrations(cwd))?;
    if applied.is_empty() {
        println!("Migrations: up to date.");
    } else {
        println!("Migrations: applied {}.", applied.len());
        for name in &applied {
            println!("  [{}] {name}", crate::style::Style::stdout().green("OK"));
        }
    }

    let files = migrations::seed_files(cwd)?;
    // Seed only a database this run just initialised; never reseed one that already has data.
    if was_fresh && !applied.is_empty() {
        if no_seed {
            println!("Seed: skipped (--no-seed).");
        } else if files.is_empty() {
            println!("Seed: no seed script (seeds/seed.tyl or database/seed.tyl).");
        } else {
            let ran = run_recorded(cwd, &files, None, false, false).await?;
            match ran.as_slice() {
                [one] => println!("Seed: ran {}.", one.path.display()),
                many => println!("Seed: ran {} seed(s).", many.len()),
            }
        }
    } else {
        println!("Seed: skipped (database already initialised).");
    }
    println!("Database is ready.");
    Ok(())
}
