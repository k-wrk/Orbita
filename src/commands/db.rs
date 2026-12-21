use std::path::Path;

use anyhow::Result;

use crate::cli::*;
use crate::runtime::OrbRuntime;
use crate::runtime::db::{collected_tables, set_collect_mode};
use crate::runtime::router;
use crate::{migrations, permissions, schema_diff};

use super::db_guard;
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
            ..
        } => {
            generate_from_models(cwd, name).await?;
        }
        DbCommands::Migrate {
            dry_run,
            yes,
            no_backup,
            ..
        } => migrate(cwd, dry_run, yes, no_backup)?,
        DbCommands::Rollback {
            steps,
            dry_run,
            yes,
            no_backup,
        } => rollback(cwd, steps, dry_run, yes, no_backup)?,
        DbCommands::Seed {
            path,
            only,
            force,
            yes,
        } => seed(cwd, path, only, force, yes).await?,
        DbCommands::Prepare {
            no_seed,
            dry_run,
            yes,
            no_backup,
        } => prepare(cwd, no_seed, dry_run, yes, no_backup).await?,
        DbCommands::Backup => backup(cwd)?,
        DbCommands::Prune { dry_run } => prune_expired(cwd, dry_run).await?,
        DbCommands::Status { json: true } => {
            let list = blocking(|| migrations::migration_status(cwd))?;
            let seeds = blocking(|| migrations::seed_status(cwd))?;
            let mut items: Vec<serde_json::Value> = list
                .iter()
                .map(|m| {
                    serde_json::json!({
                        "name": m.name,
                        "status": if m.applied { "applied" } else { "pending" },
                        "message": "migration",
                    })
                })
                .collect();
            items.extend(seeds.iter().map(|s| {
                serde_json::json!({
                    "name": s.name,
                    "status": match s.state {
                        migrations::SeedState::Applied => "applied",
                        migrations::SeedState::Pending => "pending",
                        migrations::SeedState::Changed => "changed",
                    },
                    "message": "seed",
                })
            }));
            let pending = items.iter().filter(|i| i["status"] != "applied").count();
            println!(
                "{}",
                serde_json::json!({
                    "ok": pending == 0,
                    "items": items,
                    "summary": {
                        "verified": [format!("{} migration(s) and {} seed(s) compared with the database", list.len(), seeds.len())],
                        "not_verified": ["the data in the tables; only the history tables were read"],
                    },
                })
            );
        }
        DbCommands::Status { json: false } => {
            let list = blocking(|| migrations::migration_status(cwd))?;
            if list.is_empty() {
                println!(
                    "{}",
                    crate::style::warn("No migrations found in migrations/.")
                );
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
                println!("{}", crate::style::heading("Seeds:"));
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

/// Copies a SQLite database to `storage/backups/` before a change; other databases have no copy to make.
fn keep_backup(cwd: &Path, no_backup: bool) -> Result<()> {
    if no_backup {
        return Ok(());
    }
    if let Some(path) = blocking(|| migrations::backup_sqlite(cwd))? {
        println!(
            "Backup: {}",
            path.strip_prefix(cwd).unwrap_or(&path).display()
        );
    }
    Ok(())
}

fn migrate(cwd: &Path, dry_run: bool, yes: bool, no_backup: bool) -> Result<()> {
    let plan = blocking(|| migrations::migration_plan(cwd))?;
    if plan.pending.is_empty() {
        println!(
            "{}",
            crate::style::Style::stdout().green("Database is up to date (no pending migrations).")
        );
        return Ok(());
    }
    let target = migrations::describe_target(cwd);
    let lines: Vec<String> = plan.pending.iter().map(|n| format!("apply: {n}")).collect();
    if dry_run {
        dry_run_report(&target, &lines);
        return Ok(());
    }
    db_guard::confirm("ob db migrate", &target, &lines, yes)?;
    keep_backup(cwd, no_backup)?;
    let applied = blocking(|| migrations::run_migrations(cwd))?;
    println!(
        "{}",
        crate::style::heading(format!("Applied {} migration(s):", applied.len()))
    );
    for name in applied {
        println!("  [{}] {name}", crate::style::Style::stdout().green("OK"));
    }
    Ok(())
}

fn rollback(cwd: &Path, steps: usize, dry_run: bool, yes: bool, no_backup: bool) -> Result<()> {
    let plan = blocking(|| migrations::migration_plan(cwd))?;
    let names: Vec<&String> = plan.applied.iter().rev().take(steps).collect();
    if names.is_empty() || steps == 0 {
        println!("{}", crate::style::ok("Nothing to roll back."));
        return Ok(());
    }
    let target = migrations::describe_target(cwd);
    let lines: Vec<String> = names.iter().map(|n| format!("roll back: {n}")).collect();
    if dry_run {
        dry_run_report(&target, &lines);
        return Ok(());
    }
    db_guard::confirm("ob db rollback", &target, &lines, yes)?;
    keep_backup(cwd, no_backup)?;
    let rolled = blocking(|| migrations::rollback_migrations(cwd, steps))?;
    println!(
        "{}",
        crate::style::heading(format!("Rolled back {} migration(s):", rolled.len()))
    );
    for name in rolled {
        println!(
            "  [{}] {name}",
            crate::style::Style::stdout().yellow("DOWN")
        );
    }
    Ok(())
}

fn dry_run_report(target: &str, lines: &[String]) {
    println!(
        "{} {}",
        crate::style::heading("Target:"),
        crate::style::Style::stdout().cyan(target)
    );
    for l in lines {
        println!("  {l}");
    }
    println!("{}", crate::style::warn("Dry run: nothing was changed."));
}

/// `ob db backup`: a SQLite file is copied with SQLite's online backup, which also keeps the rows
/// that are still in the WAL file; a plain `cp` of a live database loses them.
fn backup(cwd: &Path) -> Result<()> {
    let target = crate::config::AppConfig::load(cwd).database.path;
    if crate::runtime::db::DbDialect::from_target(&target) != crate::runtime::db::DbDialect::Sqlite
    {
        anyhow::bail!(
            "ob db backup supports SQLite files only; for {} use pg_dump (PostgreSQL) or mysqldump (MySQL)",
            migrations::describe_target(cwd)
        );
    }
    match blocking(|| migrations::backup_sqlite(cwd))? {
        Some(path) => println!(
            "Backup written to {}",
            path.strip_prefix(cwd).unwrap_or(&path).display()
        ),
        None => println!(
            "{}",
            crate::style::warn("Nothing to back up: the SQLite database does not exist yet.")
        ),
    }
    Ok(())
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
                "{}",
                crate::style::ok(format!(
                    "The database already matches {} model table(s); nothing to generate.",
                    models.len()
                ))
            );
        } else {
            println!(
                "{}",
                crate::style::warn("No safe change to generate; see the notes above.")
            );
        }
        return Ok(());
    }
    let path = migrations::generate_migration_with_sql(
        cwd,
        name.as_deref().unwrap_or("schema_sync"),
        &plan.up.join("\n\n"),
        &plan.down.join("\n"),
    )?;
    println!(
        "{} {} {}",
        crate::style::ok("Wrote"),
        crate::style::Style::stdout().cyan(path.display()),
        crate::style::Style::stdout().dim(format!("({} statement(s))", plan.up.len()))
    );
    println!(
        "{}",
        crate::style::hint("Review it, then apply it with `ob db migrate`.")
    );
    Ok(())
}

async fn load_models(cwd: &Path) -> Result<()> {
    let rt = OrbRuntime::new(
        cwd.to_path_buf(),
        db_runtime_permissions(cwd),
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
    yes: bool,
) -> Result<()> {
    if path.is_some() {
        let seed_file = seed_path(cwd, path);
        if !seed_file.is_file() {
            anyhow::bail!(
                "seed script not found (expected '{}' or pass a path to `ob db seed <path>`)",
                seed_file.display()
            );
        }
        let lines = [format!("run: {}", seed_file.display())];
        db_guard::confirm("ob db seed", &migrations::describe_target(cwd), &lines, yes)?;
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
    let due: Vec<String> = blocking(|| migrations::seed_status(cwd))?
        .into_iter()
        .filter(|s| only.as_ref().is_none_or(|o| &s.name == o))
        .filter(|s| force || s.state == migrations::SeedState::Pending)
        .map(|s| format!("seed: {}", s.name))
        .collect();
    if !due.is_empty() {
        db_guard::confirm("ob db seed", &migrations::describe_target(cwd), &due, yes)?;
    }
    let ran = run_recorded(cwd, &files, only.as_deref(), force, true).await?;
    match ran.as_slice() {
        [] => println!("{}", crate::style::warn("Nothing to seed.")),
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

fn db_runtime_permissions(cwd: &Path) -> permissions::Permissions {
    if crate::agent_mode::active() {
        crate::agent_mode::permissions(cwd)
    } else {
        permissions::Permissions::allow_all()
    }
}

async fn run_seed(cwd: &Path, seed_file: &Path) -> Result<()> {
    let rt = OrbRuntime::new(
        cwd.to_path_buf(),
        db_runtime_permissions(cwd),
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
        println!(
            "{}",
            crate::style::warn("No resource has an expires_in field: nothing to prune.")
        );
        return Ok(());
    }
    let rt = OrbRuntime::new(
        cwd.to_path_buf(),
        db_runtime_permissions(cwd),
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
async fn prepare(
    cwd: &Path,
    no_seed: bool,
    dry_run: bool,
    yes: bool,
    no_backup: bool,
) -> Result<()> {
    let plan = blocking(|| migrations::migration_plan(cwd))?;
    let was_fresh = plan.applied.is_empty();
    let files = migrations::seed_files(cwd)?;
    let will_seed = was_fresh && !plan.pending.is_empty() && !no_seed && !files.is_empty();
    if !plan.pending.is_empty() {
        let mut lines: Vec<String> = plan.pending.iter().map(|n| format!("apply: {n}")).collect();
        if will_seed {
            lines.extend(files.iter().map(|f| format!("seed: {}", f.name)));
        }
        let target = migrations::describe_target(cwd);
        if dry_run {
            dry_run_report(&target, &lines);
            return Ok(());
        }
        db_guard::confirm("ob db prepare", &target, &lines, yes)?;
        keep_backup(cwd, no_backup)?;
    } else if dry_run {
        println!("Dry run: the database is up to date and nothing would be seeded.");
        return Ok(());
    }
    let applied = blocking(|| migrations::run_migrations(cwd))?;
    if applied.is_empty() {
        println!(
            "{} {}",
            crate::style::heading("Migrations:"),
            crate::style::ok("up to date.")
        );
    } else {
        println!("Migrations: applied {}.", applied.len());
        for name in &applied {
            println!("  [{}] {name}", crate::style::Style::stdout().green("OK"));
        }
    }

    // Seed only a database this run just initialised; never reseed one that already has data.
    if was_fresh && !applied.is_empty() {
        if no_seed {
            println!(
                "{} {}",
                crate::style::heading("Seed:"),
                crate::style::Style::stdout().dim("skipped (--no-seed).")
            );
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
        println!(
            "{} {}",
            crate::style::heading("Seed:"),
            crate::style::Style::stdout().dim("skipped (database already initialised).")
        );
    }
    println!(
        "{}",
        crate::style::Style::stdout().bold_green("Database is ready.")
    );
    Ok(())
}
