//! `ob install`: downloads a release, checks it against `SHA256SUMS`, installs it side by side.

use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use semver::Version;
use sha2::{Digest, Sha256};

use super::{archive, binary_name, version_binary, versions_dir};

/// Where releases are downloaded from. `ORBITA_RELEASE_URL` replaces it (a mirror, or a test).
pub const DEFAULT_RELEASE_URL: &str = "https://github.com/k-wrk/Orbita/releases/download";
pub const RELEASE_URL_ENV: &str = "ORBITA_RELEASE_URL";

/// The archive of this platform in a release.
pub fn asset_name() -> Result<&'static str> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "musl"))]
    return Ok("ob-linux-x64-musl.tar.gz");
    #[allow(unreachable_code)]
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Ok("ob-linux-x64.tar.gz"),
        ("linux", "aarch64") => Ok("ob-linux-arm64.tar.gz"),
        ("macos", "aarch64") => Ok("ob-macos-arm64.tar.gz"),
        ("macos", "x86_64") => Ok("ob-macos-x64.tar.gz"),
        ("windows", "x86_64") => Ok("ob-windows-x64.zip"),
        ("windows", "aarch64") => Ok("ob-windows-arm64.zip"),
        (os, arch) => bail!("there is no Orbita release for {os}/{arch}"),
    }
}

fn base_url() -> String {
    std::env::var(RELEASE_URL_ENV)
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_RELEASE_URL.to_string())
        .trim_end_matches('/')
        .to_string()
}

/// The hash `SHA256SUMS` lists for `asset`.
pub fn expected_hash(sums: &str, asset: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let file = parts.next()?.trim_start_matches('*');
        (file == asset).then(|| hash.to_lowercase())
    })
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// The client for release downloads and listings: timeouts, and redirects only over HTTPS.
pub(crate) fn http_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(concat!("ob-install/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(600))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 10 {
                return attempt.error("too many redirects");
            }
            if attempt.url().scheme() != "https" {
                return attempt.error("refusing non-HTTPS redirect");
            }
            attempt.follow()
        }))
        .build()?)
}

/// Enforces HTTPS on release/API URLs, allowing plaintext HTTP only for local loopback test servers.
pub(crate) fn validate_release_url(url: &str) -> Result<()> {
    let parsed = reqwest::Url::parse(url).with_context(|| format!("invalid URL '{url}'"))?;
    match parsed.scheme() {
        "https" => Ok(()),
        "http" => {
            let is_loopback = matches!(
                parsed.host_str(),
                Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
            );
            if is_loopback {
                Ok(())
            } else {
                bail!("refusing plaintext HTTP URL '{url}'; release URLs must use https://");
            }
        }
        other => bail!("unsupported URL scheme '{other}' in '{url}'; expected https://"),
    }
}

async fn fetch(client: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    validate_release_url(url)?;
    let resp = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("could not download {url}"))?;
    if !resp.status().is_success() {
        bail!("could not download {url}: HTTP {}", resp.status());
    }
    Ok(resp.bytes().await?.to_vec())
}

pub(crate) fn confirm(question: &str) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        bail!(
            "this needs a confirmation and there is no terminal: run the command again with --yes"
        );
    }
    eprint!("{question} [y/N] ");
    std::io::stderr().flush().ok();
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}

/// Installs `version`. Returns the path of the binary.
pub async fn install(version: &Version, yes: bool) -> Result<PathBuf> {
    let bin = version_binary(version)
        .context("could not find a home folder for the installed versions")?;
    if bin.is_file() {
        println!("Orbita {version} is already installed ({}).", bin.display());
        return Ok(bin);
    }
    let asset = asset_name()?;
    let base = base_url();
    let url = format!("{base}/v{version}/{asset}");
    let sums_url = format!("{base}/v{version}/SHA256SUMS");
    let target = bin.parent().expect("a binary has a folder").to_path_buf();

    if !yes
        && !confirm(&format!(
            "Download Orbita {version} ({asset}) from {base} and install it in {}?",
            target.display()
        ))?
    {
        bail!("cancelled; nothing was downloaded");
    }

    let client = http_client()?;
    let st = crate::style::Style::stdout();
    println!("{} {}", st.bold("Downloading"), st.cyan(&url));
    let spinner = crate::style::Spinner::start(format!("downloading Orbita {version}"));
    let sums = fetch(&client, &sums_url).await;
    let sums = match sums {
        Ok(s) => s,
        Err(e) => {
            spinner.finish();
            return Err(e);
        }
    };
    let expected = expected_hash(&String::from_utf8_lossy(&sums), asset)
        .with_context(|| format!("SHA256SUMS of v{version} does not list {asset}"))?;
    let bytes = fetch(&client, &url).await;
    spinner.finish();
    let bytes = bytes?;
    let actual = sha256_hex(&bytes);
    if actual != expected {
        bail!(
            "the checksum of {asset} does not match SHA256SUMS (expected {expected}, got {actual}); nothing was installed"
        );
    }

    let binary = if asset.ends_with(".zip") {
        archive::extract_zip(&bytes, binary_name())?
    } else {
        archive::extract_tar_gz(&bytes, binary_name())?
    };

    let versions = versions_dir().expect("checked above");
    std::fs::create_dir_all(&versions)?;
    let staging = versions.join(format!(".installing-{}-{}", version, std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let staged = staging.join(binary_name());
    std::fs::write(&staged, &binary)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
    }
    let reported = std::process::Command::new(&staged)
        .arg("--version")
        .output();
    let v_str = version.to_string();
    let v_prefixed = format!("v{v_str}");
    let ok = reported
        .as_ref()
        .map(|o| {
            o.status.success()
                && String::from_utf8_lossy(&o.stdout)
                    .split_whitespace()
                    .any(|tok| tok == v_str || tok == v_prefixed)
        })
        .unwrap_or(false);
    if !ok {
        let _ = std::fs::remove_dir_all(&staging);
        bail!("the downloaded binary does not report version {version}; nothing was installed");
    }
    if let Err(e) = std::fs::rename(&staging, &target) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e).with_context(|| format!("could not install into {}", target.display()));
    }
    println!(
        "{} {}",
        crate::style::Style::stdout().bold_green(format!("Installed Orbita {version} in")),
        crate::style::Style::stdout().cyan(target.display())
    );
    Ok(bin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_hash_of_an_asset() {
        let sums = "AAA111  ob-linux-x64.tar.gz\nbbb222 *ob-windows-x64.zip\n";
        assert_eq!(
            expected_hash(sums, "ob-linux-x64.tar.gz").as_deref(),
            Some("aaa111")
        );
        assert_eq!(
            expected_hash(sums, "ob-windows-x64.zip").as_deref(),
            Some("bbb222")
        );
        assert_eq!(expected_hash(sums, "ob-macos-arm64.tar.gz"), None);
    }

    #[test]
    fn hashes_like_sha256sum() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
