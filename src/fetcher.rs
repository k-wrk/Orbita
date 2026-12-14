use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};

use flate2::read::GzDecoder;
use reqwest::{Client, StatusCode};
use tar::{Archive, EntryType};
use thiserror::Error;
use tokio::io::AsyncWriteExt;

use crate::pkg_cache::{CacheError, GlobalCache, hash_directory};
use crate::spec::PackageSpec;

#[derive(Debug, Error)]
pub enum FetchError {
    #[error("failed to initialize HTTP client: {0}")]
    ClientInit(#[source] reqwest::Error),

    #[error("network error while fetching '{spec}': {source}")]
    Network {
        spec: String,
        #[source]
        source: reqwest::Error,
    },

    #[error(
        "repository or ref '{spec}' not found (HTTP 404) at {url}\n  hint: verify the repo/version or set GITHUB_TOKEN for private repositories"
    )]
    NotFound { spec: String, url: String },

    #[error(
        "access denied while fetching '{spec}' (HTTP {status})\n  hint: check your GITHUB_TOKEN permissions or API rate limit"
    )]
    Unauthorized { spec: String, status: StatusCode },

    #[error("HTTP {status} error while fetching '{spec}' from {url}")]
    HttpStatus {
        spec: String,
        status: StatusCode,
        url: String,
    },

    #[error("failed to extract tarball for '{spec}': {source}")]
    Extract {
        spec: String,
        #[source]
        source: io::Error,
    },

    #[error("cache error while preparing download for '{spec}': {source}")]
    Cache {
        spec: String,
        #[source]
        source: CacheError,
    },

    #[error("internal extraction task failed for '{spec}': {message}")]
    Join { spec: String, message: String },
}

/// Result of a download and extraction completed in staging.
#[derive(Debug)]
pub struct FetchedPackage {
    pub staging_root: PathBuf,
    pub extracted_dir: PathBuf,
    pub sha256: String,
    pub resolved_rev: Option<String>,
    pub downloaded_bytes: u64,
}

impl FetchedPackage {
    /// Removes the temporary staging directory (called after storing or on error).
    pub fn cleanup(&self) {
        let _ = fs::remove_dir_all(&self.staging_root);
    }
}

/// Reusable HTTP client for streaming downloads from GitHub.
/// Upper bound for one downloaded package tarball.
const MAX_PACKAGE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone)]
pub struct Fetcher {
    client: Client,
    github_token: Option<String>,
}

impl Fetcher {
    pub fn new() -> Result<Self, FetchError> {
        let client = Client::builder()
            .user_agent(concat!("ob/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(15))
            .timeout(std::time::Duration::from_secs(300))
            // L-05: never follow a redirect that downgrades https to http.
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= 10 {
                    attempt.error("too many redirects")
                } else if attempt.url().scheme() != "https" {
                    attempt.error("refusing redirect to a non-https URL")
                } else {
                    attempt.follow()
                }
            }))
            .build()
            .map_err(FetchError::ClientInit)?;

        let github_token = std::env::var("GITHUB_TOKEN")
            .ok()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());

        Ok(Self {
            client,
            github_token,
        })
    }

    /// Downloads the tarball over streaming HTTP and extracts it, dropping the root directory `<repo>-<ref>/`
    /// and computes the deterministic SHA-256 hash of the extracted content.
    pub async fn fetch_to_staging(
        &self,
        spec: &PackageSpec,
        cache: &GlobalCache,
    ) -> Result<FetchedPackage, FetchError> {
        let spec_str = spec.to_string();
        let url = spec.tarball_url();

        let mut req = self.client.get(&url);
        if let Some(token) = &self.github_token {
            req = req.bearer_auth(token);
        }

        let mut response = req.send().await.map_err(|source| FetchError::Network {
            spec: spec_str.clone(),
            source,
        })?;

        let status = response.status();
        if !status.is_success() {
            return Err(match status {
                StatusCode::NOT_FOUND => FetchError::NotFound {
                    spec: spec_str,
                    url,
                },
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => FetchError::Unauthorized {
                    spec: spec_str,
                    status,
                },
                _ => FetchError::HttpStatus {
                    spec: spec_str,
                    status,
                    url,
                },
            });
        }

        let staging_root = cache
            .create_staging_dir(&format!("{}-{}", spec.owner, spec.repo))
            .map_err(|source| FetchError::Cache {
                spec: spec_str.clone(),
                source,
            })?;

        let guard = StagingGuard::new(staging_root.clone());
        let tarball_path = staging_root.join("archive.tar.gz");
        let extracted_dir = staging_root.join("content");

        // Streams HTTP straight to disk without buffering the whole file in RAM.
        let mut file = tokio::fs::File::create(&tarball_path)
            .await
            .map_err(|source| FetchError::Extract {
                spec: spec_str.clone(),
                source,
            })?;

        let mut downloaded_bytes = 0u64;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|source| FetchError::Network {
                spec: spec_str.clone(),
                source,
            })?
        {
            file.write_all(&chunk)
                .await
                .map_err(|source| FetchError::Extract {
                    spec: spec_str.clone(),
                    source,
                })?;
            downloaded_bytes += chunk.len() as u64;
            // L-04: cap the package size so a hostile or broken server cannot fill the disk.
            if downloaded_bytes > MAX_PACKAGE_BYTES {
                return Err(FetchError::Extract {
                    spec: spec_str.clone(),
                    source: std::io::Error::other(format!(
                        "download exceeds the {} MiB limit",
                        MAX_PACKAGE_BYTES / (1024 * 1024)
                    )),
                });
            }
        }
        file.flush().await.map_err(|source| FetchError::Extract {
            spec: spec_str.clone(),
            source,
        })?;
        drop(file);

        // Decompression, extraction (stripping the root dir) and hashing run off the async thread.
        let spec_for_task = spec_str.clone();
        let tarball_for_task = tarball_path.clone();
        let extracted_for_task = extracted_dir.clone();

        let (resolved_rev, sha256) = tokio::task::spawn_blocking(move || {
            let rev = extract_tarball_strip_root(&tarball_for_task, &extracted_for_task).map_err(
                |source| FetchError::Extract {
                    spec: spec_for_task.clone(),
                    source,
                },
            )?;

            let _ = fs::remove_file(&tarball_for_task);

            let sha256 =
                hash_directory(&extracted_for_task).map_err(|source| FetchError::Cache {
                    spec: spec_for_task,
                    source,
                })?;

            Ok::<(Option<String>, String), FetchError>((rev, sha256))
        })
        .await
        .map_err(|e| FetchError::Join {
            spec: spec_str,
            message: e.to_string(),
        })??;

        guard.disarm();

        Ok(FetchedPackage {
            staging_root,
            extracted_dir,
            sha256,
            resolved_rev,
            downloaded_bytes,
        })
    }
}

/// Guarantees the staging directory is cleaned up if an error happens before completion.
struct StagingGuard {
    path: PathBuf,
    armed: bool,
}

impl StagingGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

/// Extracts a `.tar.gz` file, removing the GitHub-internal root directory `<repo>-<ref>/` interno do GitHub.
/// Also captures the resolved commit SHA when the global PAX header (`pax_global_header`) is present.
/// Resolves `.` and `..` lexically, without touching the filesystem.
///
/// The path may not exist yet (a symlink target inside the package is
/// resolved before the file is created), so `canonicalize` cannot be used.
fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

fn extract_tarball_strip_root(tarball_path: &Path, dest_dir: &Path) -> io::Result<Option<String>> {
    fs::create_dir_all(dest_dir)?;
    // Canonicalized so the symlink-escape check compares
    // caminhos absolutos.
    let dest_dir = &dest_dir
        .canonicalize()
        .unwrap_or_else(|_| dest_dir.to_path_buf());

    let file = File::open(tarball_path)?;
    let decoder = GzDecoder::new(file);
    let mut archive = Archive::new(decoder);

    let mut resolved_rev: Option<String> = None;

    for entry_res in archive.entries()? {
        let mut entry = entry_res?;
        let entry_type = entry.header().entry_type();

        // GitHub (via `git archive`) puts the exact commit SHA in the `comment` of the global PAX header.
        if entry_type == EntryType::XGlobalHeader {
            if let Ok(Some(exts)) = entry.pax_extensions() {
                for ext in exts.flatten() {
                    if ext.key() == Ok("comment")
                        && let Ok(val) = ext.value()
                    {
                        let trimmed = val.trim();
                        if is_commit_sha(trimmed) {
                            resolved_rev = Some(trimmed.to_string());
                        }
                    }
                }
            }
            continue;
        }

        if entry_type == EntryType::XHeader {
            continue;
        }

        let raw_path = entry.path()?.into_owned();
        let Some(stripped) = strip_first_component_safe(&raw_path) else {
            continue;
        };

        let out_path = dest_dir.join(&stripped);

        if entry_type.is_dir() {
            fs::create_dir_all(&out_path)?;
        } else if entry_type.is_file() {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out_file = File::create(&out_path)?;
            io::copy(&mut entry, &mut out_file)?;

            #[cfg(unix)]
            if let Ok(mode) = entry.header().mode() {
                use std::os::unix::fs::PermissionsExt;
                let perms = fs::Permissions::from_mode(mode & 0o777);
                let _ = fs::set_permissions(&out_path, perms);
            }
        } else if entry_type.is_symlink()
            && let Ok(Some(target)) = entry.link_name()
        {
            {
                // A **relative** symlink pointing outside the extraction root
                // (`../../etc/passwd`) used to escape the package directory: the
                // target is resolved from the directory of the link itself.
                let target_path = Path::new(target.as_ref());
                let safe_target = if target_path.is_absolute() {
                    // Absolute symlinks are always dangerous.
                    None
                } else {
                    let parent = out_path.parent().unwrap_or(dest_dir);
                    let candidate = normalize_lexically(&parent.join(target_path));
                    if candidate.starts_with(dest_dir) {
                        Some(candidate)
                    } else {
                        None
                    }
                };

                if safe_target.is_some() {
                    if let Some(parent) = out_path.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    let _ = fs::remove_file(&out_path);
                    // Preserve the validated relative target so the symlink stays
                    // valid after staging is moved into the cache and hashes stay
                    // deterministic across machines/runs.
                    #[cfg(unix)]
                    {
                        let _ = std::os::unix::fs::symlink(target.as_ref(), &out_path);
                    }
                    #[cfg(windows)]
                    {
                        let _ = std::os::windows::fs::symlink_file(target.as_ref(), &out_path);
                    }
                } else {
                    eprintln!(
                        "ob: fetch: skipping a symlink that escapes the package root ({})",
                        target.display()
                    );
                }
            }
        }
    }

    Ok(resolved_rev)
}

/// Strips the first path component (`<repo>-<ref>/`) and blocks any path traversal attempt.
fn strip_first_component_safe(path: &Path) -> Option<PathBuf> {
    let mut components = path
        .components()
        .filter(|c| !matches!(c, Component::CurDir));

    // Discards the root directory `<repo>-<ref>/`.
    match components.next()? {
        Component::Normal(_) => {}
        _ => return None,
    }

    let mut clean = PathBuf::new();
    for comp in components {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => continue,
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }

    if clean.as_os_str().is_empty() {
        None
    } else {
        Some(clean)
    }
}

fn is_commit_sha(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod security_tests {
    use super::*;

    #[test]
    fn normalizes_dot_segments_lexically() {
        assert_eq!(
            normalize_lexically(Path::new("/a/b/../c")),
            PathBuf::from("/a/c")
        );
        assert_eq!(
            normalize_lexically(Path::new("/a/./b")),
            PathBuf::from("/a/b")
        );
        assert_eq!(
            normalize_lexically(Path::new("/a/b/../../../../etc/passwd")),
            PathBuf::from("/etc/passwd")
        );
    }

    #[test]
    fn a_relative_symlink_cannot_escape_the_package_root() {
        // A target inside the package is fine.
        let root = PathBuf::from("/tmp/pkg");
        let parent = PathBuf::from("/tmp/pkg/lib");
        let candidate = normalize_lexically(&parent.join(Path::new("../README.md")));
        assert!(candidate.starts_with(&root));

        // A target that climbs out of the package is not.
        let candidate = normalize_lexically(&parent.join(Path::new("../../etc/passwd")));
        assert!(!candidate.starts_with(&root));
    }
}
