use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result, bail};

fn tailwind_asset_name() -> Result<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Ok("tailwindcss-macos-arm64"),
        ("macos", "x86_64") => Ok("tailwindcss-macos-x64"),
        ("linux", "x86_64") => Ok("tailwindcss-linux-x64"),
        ("linux", "aarch64") => Ok("tailwindcss-linux-arm64"),
        ("windows", "x86_64") => Ok("tailwindcss-windows-x64.exe"),
        (os, arch) => bail!("unsupported platform for standalone Tailwind CSS: {os}/{arch}"),
    }
}

pub fn tailwind_cache_path() -> Result<PathBuf> {
    let base = dirs::cache_dir()
        .or_else(dirs::home_dir)
        .context("could not resolve user cache directory")?;
    let bin_name = if cfg!(windows) {
        "tailwindcss.exe"
    } else {
        "tailwindcss"
    };
    Ok(base.join("ob").join("tools").join(bin_name))
}

/// Ensures the standalone Tailwind CSS v4 binary exists in `~/.cache/ob/tools/tailwindcss`,
/// downloading it on demand from GitHub Releases if missing, and runs it with `args`.
pub async fn run_tailwind(args: &[String]) -> Result<i32> {
    let bin_path = tailwind_cache_path()?;

    if !bin_path.is_file() {
        let asset = tailwind_asset_name()?;
        let url = format!(
            "https://github.com/tailwindlabs/tailwindcss/releases/latest/download/{asset}"
        );
        println!("[tailwind] Downloading standalone binary ({asset})...");
        if let Some(parent) = bin_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let resp = reqwest::get(&url)
            .await
            .with_context(|| format!("failed to download Tailwind CSS from '{url}'"))?;
        if !resp.status().is_success() {
            bail!(
                "failed to download Tailwind CSS: HTTP {} from '{url}'",
                resp.status()
            );
        }
        let bytes = resp.bytes().await?;
        let tmp_path = bin_path.with_extension("tmp");
        std::fs::write(&tmp_path, &bytes)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&tmp_path)?.permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&tmp_path, perms)?;
        }

        std::fs::rename(&tmp_path, &bin_path)?;
        println!("[tailwind] Cached at {}", bin_path.display());
    }

    let status = Command::new(&bin_path)
        .args(args)
        .status()
        .with_context(|| format!("failed to execute '{}'", bin_path.display()))?;

    Ok(status.code().unwrap_or(1))
}
