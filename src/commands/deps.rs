use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result};
use tokio::task::JoinSet;

use crate::fetcher::Fetcher;
use crate::lockfile::{LockedPackage, Lockfile};
use crate::manifest::Manifest;
use crate::pkg_cache::{
    GlobalCache, format_bytes, materialize_package, prune_materialized, remove_materialized,
};
use crate::spec::{DependencySpec, PackageSpec};
use crate::{pkg_cache, runner};

pub async fn tree(cwd: &Path, json: bool) -> Result<()> {
    let manifest = Manifest::load(cwd)?;
    let lockfile = Lockfile::load_or_default(cwd)?;
    let cache = GlobalCache::open()?;
    runner::print_tree(cwd, &manifest, &lockfile, &cache, json);
    Ok(())
}

pub async fn cmd_add(project_dir: &Path, raw_spec: &str) -> Result<()> {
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
        "{} {} {}",
        crate::style::Style::stdout().bold_green("Added and synced dependency"),
        crate::style::Style::stdout().cyan(format!("'{}'", dep.alias)),
        crate::style::Style::stdout().dim(format!("({}).", dep.package))
    );
    Ok(())
}

pub fn cmd_remove(project_dir: &Path, alias: &str) -> Result<()> {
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

pub async fn cmd_sync(project_dir: &Path) -> Result<()> {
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
        crate::toolchain::record_in_lock(project_dir, false)?;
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
        let outcome = res.context("internal failure in a concurrent sync task")??;
        outcomes.push(outcome);
    }

    outcomes.sort_by(|a, b| a.locked.name.cmp(&b.locked.name));

    let mut downloaded_count = 0usize;
    let mut cached_count = 0usize;
    let mut total_bytes = 0u64;

    for outcome in outcomes {
        if outcome.from_cache {
            cached_count += 1;
            let st = crate::style::Style::stdout();
            println!(
                "  {} {} {} {} {}",
                st.cyan("[cache]"),
                st.bold(&outcome.locked.name),
                st.dim(format!(
                    "({}@{})",
                    outcome.locked.source, outcome.locked.requested
                )),
                st.dim(format!("sha256:{}", outcome.locked.short_sha256())),
                st.dim(format!(
                    "({} hardlinks, {} copies)",
                    outcome.hardlinked_files, outcome.copied_files
                ))
            );
        } else {
            downloaded_count += 1;
            total_bytes += outcome.downloaded_bytes;
            let st = crate::style::Style::stdout();
            println!(
                "  {} {} {} {} {} {}",
                st.green("[fetch]"),
                st.bold(&outcome.locked.name),
                st.dim(format!(
                    "({}@{})",
                    outcome.locked.source, outcome.locked.requested
                )),
                format_bytes(outcome.downloaded_bytes),
                st.dim(format!("sha256:{}", outcome.locked.short_sha256())),
                st.dim(format!(
                    "({} hardlinks, {} copies)",
                    outcome.hardlinked_files, outcome.copied_files
                ))
            );
        }
        lockfile.upsert(outcome.locked);
    }

    lockfile.retain_names(&active_aliases);
    lockfile.save(project_dir)?;
    crate::toolchain::record_in_lock(project_dir, false)?;

    let pruned = prune_materialized(project_dir, &active_aliases)?;
    for removed in pruned {
        println!(
            "  {} .ob/packages/{removed}/ removido",
            crate::style::Style::stdout().yellow("[prune]")
        );
    }

    let elapsed_ms = started.elapsed().as_millis();
    if downloaded_count > 0 {
        println!(
            "{} {}",
            crate::style::Style::stdout().bold_green(format!("Synced in {elapsed_ms}ms")),
            crate::style::Style::stdout().dim(format!(
                "({downloaded_count} fetched [{}], {cached_count} from cache).",
                format_bytes(total_bytes)
            ))
        );
    } else {
        println!(
            "{} {}",
            crate::style::Style::stdout().bold_green(format!("Synced in {elapsed_ms}ms")),
            crate::style::Style::stdout().dim(format!("({cached_count} from cache)."))
        );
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
            let mut locked_checked = locked.clone();
            let (stats, locked_checked) = tokio::task::spawn_blocking(move || -> Result<_> {
                // L-06: refuse a cache whose executable bits differ from the lock.
                locked_checked.verify_or_record_modes(pkg_cache::modes_digest(&pkg_dir)?)?;
                let stats = materialize_package(&pkg_dir, &project_dir, &alias_clone)?;
                Ok((stats, locked_checked))
            })
            .await
            .context("falha ao materializar pacote do cache")??;

            return Ok(SyncOutcome {
                locked: locked_checked,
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

    let previous_modes = locked_entry.as_ref().and_then(|l| l.modes_sha256.clone());
    let name_for_check = alias.clone();
    let (stats, modes_sha256) = tokio::task::spawn_blocking(move || -> Result<_> {
        let cached_dir = cache.store_extracted(&owner, &repo, &extracted_dir, &sha_for_store)?;
        let _ = std::fs::remove_dir_all(&staging_root);
        // L-06: executable bits must match what ob.lock recorded (recorded now if absent).
        let mut probe = LockedPackage {
            name: name_for_check,
            source: String::new(),
            requested: String::new(),
            resolved_rev: None,
            sha256: String::new(),
            modes_sha256: previous_modes,
        };
        probe.verify_or_record_modes(pkg_cache::modes_digest(&cached_dir)?)?;
        let stats = materialize_package(&cached_dir, &project_dir, &alias_for_mat)?;
        Ok((stats, probe.modes_sha256))
    })
    .await
    .context("falha ao armazenar e materializar pacote")??;

    let locked = LockedPackage {
        name: alias,
        source: spec.source(),
        requested: spec.reference,
        resolved_rev,
        sha256,
        modes_sha256,
    };

    Ok(SyncOutcome {
        locked,
        from_cache: false,
        downloaded_bytes,
        hardlinked_files: stats.hardlinked_files,
        copied_files: stats.copied_files,
    })
}
