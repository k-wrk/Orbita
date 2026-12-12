use std::path::Path;

use anyhow::Result;

use crate::cli::*;
use crate::runtime::OrbRuntime;
use crate::{migrations, permissions};

pub async fn db(cwd: &Path, command: DbCommands) -> Result<()> {
    match command {
        DbCommands::Migrate => {
            let applied = migrations::run_migrations(cwd)?;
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
            let rolled = migrations::rollback_migrations(cwd, steps)?;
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
                cwd.to_path_buf(),
                permissions::Permissions::allow_all(),
                None,
                Vec::new(),
            )?;
            rt.run_file(&seed_file).await?;
            println!("Database seeded via {}", seed_file.display());
        }
        DbCommands::Status => {
            let list = migrations::migration_status(cwd)?;
            if list.is_empty() {
                println!("No migrations found in migrations/.");
            } else {
                for m in list {
                    let tag = if m.applied { "applied" } else { "pending" };
                    println!("  [{tag}] {}", m.name);
                }
            }
        }
    }
    Ok(())
}
