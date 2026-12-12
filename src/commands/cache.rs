use anyhow::Result;

use crate::pkg_cache::{GlobalCache, format_bytes};

pub fn cmd_cache_clean(dry_run: bool) -> Result<()> {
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
