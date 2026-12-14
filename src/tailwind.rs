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

/// SHA-256 of a file, lowercase hex.
fn sha256_file(path: &std::path::Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut file = std::fs::File::open(path)
        .with_context(|| format!("failed to open '{}' for hashing", path.display()))?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    Ok(hex::encode(hasher.finalize()))
}

/// SHA-256 of a byte slice, lowercase hex.
fn sha256_bytes(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Extracts the expected checksum for `asset` from a `sha256sums.txt` body.
///
/// The file has one `<hex>  <filename>` line per asset.
fn expected_checksum(sumfile: &str, asset: &str) -> Option<String> {
    for line in sumfile.lines() {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        if name == asset {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Ensures the standalone Tailwind CSS v4 binary exists in `~/.cache/ob/tools/tailwindcss`,
/// downloading it on demand from GitHub Releases if missing, and runs it with `args`.
///
/// The download is **verified against the release's `sha256sums.txt`** before the
/// binary is made executable, and the cached binary is re-verified on every run
/// against the checksum recorded next to it.
pub async fn run_tailwind(args: &[String]) -> Result<i32> {
    let bin_path = tailwind_cache_path()?;
    let mut sum_name = bin_path.file_name().unwrap_or_default().to_os_string();
    sum_name.push(".sha256");
    let sum_path = bin_path.with_file_name(sum_name);

    if !bin_path.is_file() {
        let asset = tailwind_asset_name()?;
        let base = "https://github.com/tailwindlabs/tailwindcss/releases/latest/download";
        let url = format!("{base}/{asset}");
        let sums_url = format!("{base}/sha256sums.txt");
        println!("[tailwind] Downloading standalone binary ({asset})...");
        if let Some(parent) = bin_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(15))
            .timeout(std::time::Duration::from_secs(300))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= 10 {
                    return attempt.error("too many redirects");
                }
                if attempt.url().scheme() != "https" {
                    return attempt.error("refusing non-HTTPS redirect");
                }
                attempt.follow()
            }))
            .build()
            .context("failed to build HTTP client for Tailwind CSS download")?;

        let resp = client
            .get(&url)
            .send()
            .await
            .with_context(|| format!("failed to download Tailwind CSS from '{url}'"))?;
        if !resp.status().is_success() {
            bail!(
                "failed to download Tailwind CSS: HTTP {} from '{url}'",
                resp.status()
            );
        }
        let bytes = resp.bytes().await?;

        // Fetch the published checksums and verify before touching the file
        // system: a binary that is never written cannot be executed.
        let sums_resp = client
            .get(&sums_url)
            .send()
            .await
            .with_context(|| format!("failed to download '{sums_url}'"))?;
        if !sums_resp.status().is_success() {
            bail!(
                "failed to download the Tailwind CSS checksums: HTTP {} from '{sums_url}'",
                sums_resp.status()
            );
        }
        let sums = sums_resp.text().await?;
        let expected = expected_checksum(&sums, asset).ok_or_else(|| {
            anyhow::anyhow!(
                "the Tailwind CSS release does not publish a checksum for '{asset}' — refusing to install an unverified binary"
            )
        })?;
        let actual = sha256_bytes(&bytes);
        if actual != expected {
            bail!(
                "Tailwind CSS checksum mismatch for '{asset}': expected {expected}, got {actual} — refusing to install"
            );
        }
        println!("[tailwind] Verified SHA-256 {actual}");

        let pid = std::process::id();
        let mut bin_tmp_name = bin_path.file_name().unwrap_or_default().to_os_string();
        bin_tmp_name.push(format!(".{pid}.tmp"));
        let tmp_path = bin_path.with_file_name(bin_tmp_name);

        let mut sum_tmp_name = sum_path.file_name().unwrap_or_default().to_os_string();
        sum_tmp_name.push(format!(".{pid}.tmp"));
        let sum_tmp_path = sum_path.with_file_name(sum_tmp_name);

        std::fs::write(&tmp_path, &bytes)?;
        std::fs::write(&sum_tmp_path, format!("{actual}\n"))?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&tmp_path)?.permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&tmp_path, perms)?;
        }

        std::fs::rename(&tmp_path, &bin_path)?;
        std::fs::rename(&sum_tmp_path, &sum_path)?;
        println!("[tailwind] Cached at {}", bin_path.display());
    } else {
        // Re-verify the cached binary against the checksum recorded when it was
        // downloaded, so a tampered or unverified cache is never executed.
        let recorded = std::fs::read_to_string(&sum_path).with_context(|| {
            format!(
                "missing checksum file '{}' for cached Tailwind CSS binary — delete '{}' to download it again",
                sum_path.display(),
                bin_path.display()
            )
        })?;
        let expected = recorded.trim().to_ascii_lowercase();
        if expected.len() != 64 || !expected.chars().all(|c| c.is_ascii_hexdigit()) {
            bail!(
                "invalid checksum in '{}' — delete '{}' to download Tailwind CSS again",
                sum_path.display(),
                bin_path.display()
            );
        }
        let actual = sha256_file(&bin_path)?;
        if actual != expected {
            bail!(
                "the cached Tailwind CSS binary does not match its recorded checksum (expected {expected}, got {actual}) — delete '{}' to download it again",
                bin_path.display()
            );
        }
    }

    let status = Command::new(&bin_path)
        .args(args)
        .status()
        .with_context(|| format!("failed to execute '{}'", bin_path.display()))?;

    Ok(status.code().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_expected_checksum_from_a_sha256sums_file() {
        let sums = "abc123  tailwindcss-linux-x64\ndef456  tailwindcss-macos-arm64\n";
        assert_eq!(
            expected_checksum(sums, "tailwindcss-linux-x64"),
            Some("abc123".to_string())
        );
        assert_eq!(
            expected_checksum(sums, "tailwindcss-macos-arm64"),
            Some("def456".to_string())
        );
        assert_eq!(expected_checksum(sums, "tailwindcss-linux-arm64"), None);
    }

    #[test]
    fn hashes_bytes_deterministically() {
        // Known SHA-256 of the empty input.
        assert_eq!(
            sha256_bytes(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(sha256_bytes(b"orbita").len(), 64);
        assert_eq!(sha256_bytes(b"orbita"), sha256_bytes(b"orbita"));
        assert_ne!(sha256_bytes(b"orbita"), sha256_bytes(b"orbita!"));
    }
}
