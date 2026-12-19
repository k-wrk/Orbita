use anyhow::Result;

use crate::pkg_cache::{GlobalCache, format_bytes};
use crate::style::Style;

pub fn cmd_cache_clean(dry_run: bool) -> Result<()> {
    let cache = GlobalCache::open()?;
    let report = cache.clean(dry_run)?;
    let st = Style::stdout();

    if report.dry_run {
        println!(
            "{} Cache at {}: {} package(s), {} file(s), {} would be freed.",
            st.yellow("[dry-run]"),
            st.cyan(report.root.display()),
            report.packages_count,
            report.files_count,
            format_bytes(report.bytes_freed)
        );
    } else {
        println!(
            "{} cache at {}: {} package(s), {} file(s), {} freed.",
            st.bold_green("Cleaned"),
            st.cyan(report.root.display()),
            report.packages_count,
            report.files_count,
            format_bytes(report.bytes_freed)
        );
    }

    Ok(())
}
