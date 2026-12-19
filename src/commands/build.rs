use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::cli::*;
use crate::pkg_cache::format_bytes;
use crate::{bundler, js_compiler, luax};

pub fn cmd_build(
    project_dir: &Path,
    entry: &Path,
    compile: bool,
    target: BuildTarget,
    output: Option<PathBuf>,
    embed: &[String],
    perms: crate::cli::PermissionFlags,
) -> Result<()> {
    let started = std::time::Instant::now();
    let entry_path = if entry.is_absolute() {
        entry.to_path_buf()
    } else {
        project_dir.join(entry)
    };

    if compile {
        if let Ok(n) = js_compiler::compile_project_islands(project_dir)
            && n > 0
        {
            println!(
                "{} {n} island module(s) into {}",
                crate::style::ok("Compiled"),
                crate::style::Style::stdout().cyan("public/islands/")
            );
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
        let st = crate::style::Style::stdout();
        println!(
            "{} {} {}",
            st.bold_green("Compiled executable"),
            st.cyan(report.output_path.display()),
            st.dim(format!(
                "({}, {} script(s), {} embedded asset(s), {})",
                format_bytes(report.total_bytes),
                report.script_files,
                report.embedded_assets,
                elapsed(started)
            ))
        );
        return Ok(());
    }

    let raw = std::fs::read_to_string(&entry_path).map_err(|e| {
        anyhow::anyhow!(
            "failed to read '{}': {e}{}",
            entry_path.display(),
            crate::style::missing_file_hint(&entry_path)
        )
    })?;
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
            let size = js.len() as u64;
            std::fs::write(&out_path, js)?;
            let st = crate::style::Style::stdout();
            println!(
                "{} {} {}",
                st.bold_green("JavaScript"),
                st.cyan(out_path.display()),
                st.dim(format!("({}, {})", format_bytes(size), elapsed(started)))
            );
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
            let size = transpiled.len() as u64;
            std::fs::write(&out_path, transpiled)?;
            let st = crate::style::Style::stdout();
            println!(
                "{} {} {}",
                st.bold_green("Luau"),
                st.cyan(out_path.display()),
                st.dim(format!("({}, {})", format_bytes(size), elapsed(started)))
            );
        }
    }

    Ok(())
}

/// `1.2s` or `340ms`: how long a build took.
fn elapsed(started: std::time::Instant) -> String {
    let d = started.elapsed();
    if d.as_secs() >= 1 {
        format!("{:.1}s", d.as_secs_f64())
    } else {
        format!("{}ms", d.as_millis())
    }
}
