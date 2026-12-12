use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PermissionError {
    #[error("permission denied: read access to '{target}'. Run again with `--allow-read` or `-A`")]
    ReadDenied { target: String },

    #[error(
        "permission denied: write access to '{target}'. Run again with `--allow-write` or `-A`"
    )]
    WriteDenied { target: String },

    #[error(
        "permission denied: network access to '{target}'. Run again with `--allow-net` or `-A`"
    )]
    NetDenied { target: String },

    #[error("permission denied: env access to '{target}'. Run again with `--allow-env` or `-A`")]
    EnvDenied { target: String },

    #[error("permission denied: run subprocess '{target}'. Run again with `--allow-run` or `-A`")]
    RunDenied { target: String },
}

/// Estado de uma permissão granular (estilo Deno).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum PermissionState {
    #[default]
    Denied,
    AllowAll,
    AllowList(Vec<String>),
}

impl PermissionState {
    pub fn from_flag(flag: Option<Option<String>>) -> Self {
        match flag {
            None => Self::Denied,
            Some(None) => Self::AllowAll,
            Some(Some(raw)) => {
                let items: Vec<String> = raw
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .collect();
                if items.is_empty() {
                    Self::AllowAll
                } else {
                    Self::AllowList(items)
                }
            }
        }
    }
}

/// Modelo de segurança por capacidades (inspirado no Deno).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Permissions {
    pub allow_read: PermissionState,
    pub allow_write: PermissionState,
    pub allow_net: PermissionState,
    pub allow_env: PermissionState,
    pub allow_run: PermissionState,
}

impl Permissions {
    pub fn allow_all() -> Self {
        Self {
            allow_read: PermissionState::AllowAll,
            allow_write: PermissionState::AllowAll,
            allow_net: PermissionState::AllowAll,
            allow_env: PermissionState::AllowAll,
            allow_run: PermissionState::AllowAll,
        }
    }

    pub fn from_flags(
        all: bool,
        read: Option<Option<String>>,
        write: Option<Option<String>>,
        net: Option<Option<String>>,
        env: Option<Option<String>>,
        run: Option<Option<String>>,
    ) -> Self {
        if all {
            return Self::allow_all();
        }
        Self {
            allow_read: PermissionState::from_flag(read),
            allow_write: PermissionState::from_flag(write),
            allow_net: PermissionState::from_flag(net),
            allow_env: PermissionState::from_flag(env),
            allow_run: PermissionState::from_flag(run),
        }
    }

    pub fn check_read(&self, path: &Path) -> Result<(), PermissionError> {
        match &self.allow_read {
            PermissionState::AllowAll => Ok(()),
            PermissionState::Denied => Err(PermissionError::ReadDenied {
                target: path.display().to_string(),
            }),
            PermissionState::AllowList(allowed) => {
                if path_matches_any(path, allowed) {
                    Ok(())
                } else {
                    Err(PermissionError::ReadDenied {
                        target: path.display().to_string(),
                    })
                }
            }
        }
    }

    pub fn check_write(&self, path: &Path) -> Result<(), PermissionError> {
        match &self.allow_write {
            PermissionState::AllowAll => Ok(()),
            PermissionState::Denied => Err(PermissionError::WriteDenied {
                target: path.display().to_string(),
            }),
            PermissionState::AllowList(allowed) => {
                if path_matches_any(path, allowed) {
                    Ok(())
                } else {
                    Err(PermissionError::WriteDenied {
                        target: path.display().to_string(),
                    })
                }
            }
        }
    }

    pub fn check_net(&self, host_or_url: &str) -> Result<(), PermissionError> {
        match &self.allow_net {
            PermissionState::AllowAll => Ok(()),
            PermissionState::Denied => Err(PermissionError::NetDenied {
                target: host_or_url.to_string(),
            }),
            PermissionState::AllowList(allowed) => {
                let extracted = extract_host(host_or_url);
                let ok = allowed.iter().any(|entry| {
                    // The entry may be a bare host (`api.example.com`), a
                    // host:port (`127.0.0.1:5432`) or a full URL
                    // (`postgres://user@host:5432/db`). All three are reduced
                    // to the same authority so the comparison is meaningful
                    // for every backend.
                    let e = extract_host(entry.trim()).to_ascii_lowercase();
                    let h = extracted.to_ascii_lowercase();
                    h == e || h.starts_with(&format!("{e}:")) || h.ends_with(&format!(".{e}"))
                });
                if ok {
                    Ok(())
                } else {
                    Err(PermissionError::NetDenied {
                        target: host_or_url.to_string(),
                    })
                }
            }
        }
    }

    pub fn check_env(&self, key: &str) -> Result<(), PermissionError> {
        match &self.allow_env {
            PermissionState::AllowAll => Ok(()),
            PermissionState::Denied => Err(PermissionError::EnvDenied {
                target: key.to_string(),
            }),
            PermissionState::AllowList(allowed) => {
                if allowed.iter().any(|k| k == key) {
                    Ok(())
                } else {
                    Err(PermissionError::EnvDenied {
                        target: key.to_string(),
                    })
                }
            }
        }
    }

    pub fn check_run(&self, program: &str) -> Result<(), PermissionError> {
        match &self.allow_run {
            PermissionState::AllowAll => Ok(()),
            PermissionState::Denied => Err(PermissionError::RunDenied {
                target: program.to_string(),
            }),
            PermissionState::AllowList(allowed) => {
                if allowed.iter().any(|p| p == program) {
                    Ok(())
                } else {
                    Err(PermissionError::RunDenied {
                        target: program.to_string(),
                    })
                }
            }
        }
    }
}

fn path_matches_any(target: &Path, allowed: &[String]) -> bool {
    let abs_target = normalize_path(target);
    allowed.iter().any(|entry| {
        let abs_allowed = normalize_path(Path::new(entry));
        abs_target == abs_allowed || abs_target.starts_with(&abs_allowed)
    })
}

fn normalize_path(path: &Path) -> PathBuf {
    if let Ok(canon) = path.canonicalize() {
        return canon;
    }
    if path.is_absolute() {
        path.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        path.to_path_buf()
    }
}

/// Extracts the host (and optional port) from a URL, whatever the scheme.
///
/// Only `http://` and `https://` were handled before, which made the granular
/// network allowlist unusable for every other backend: `mongodb://`, `postgres://`,
/// `mysql://` and `redis://` all collapsed to the literal scheme prefix
/// (`"mongodb:"`), so no host entry could ever match — and the entry
/// `"mongodb:"` matched *every* MongoDB host.
fn extract_host(input: &str) -> &str {
    let without_scheme = match input.find("://") {
        Some(idx) => &input[idx + 3..],
        None => input,
    };
    // Drop any userinfo (`user:password@`), so credentials never take part in
    // the comparison and are not echoed into the allowlist.
    let without_userinfo = match without_scheme.rfind('@') {
        Some(idx) => &without_scheme[idx + 1..],
        None => without_scheme,
    };
    // Keep the authority (host[:port]) but drop path, query and fragment.
    without_userinfo
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(without_userinfo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_denies_everything() {
        let p = Permissions::default();
        assert!(p.check_read(Path::new("a.txt")).is_err());
        assert!(p.check_write(Path::new("a.txt")).is_err());
        assert!(p.check_net("https://example.com").is_err());
        assert!(p.check_env("HOME").is_err());
        assert!(p.check_run("ls").is_err());
    }

    #[test]
    fn net_allowlist_works_for_every_backend_scheme() {
        let mk = |net: &[&str]| Permissions {
            allow_read: PermissionState::Denied,
            allow_write: PermissionState::Denied,
            allow_net: PermissionState::AllowList(net.iter().map(|s| s.to_string()).collect()),
            allow_env: PermissionState::Denied,
            allow_run: PermissionState::Denied,
        };

        // A full URL, a bare host and a host:port are all valid entries.
        assert!(
            mk(&["mongodb://127.0.0.1:27017"])
                .check_net("mongodb://127.0.0.1:27017")
                .is_ok()
        );
        assert!(
            mk(&["postgres://u:p@h:5432/db"])
                .check_net("postgres://u:p@h:5432/db")
                .is_ok()
        );
        assert!(
            mk(&["redis://127.0.0.1:6379"])
                .check_net("redis://127.0.0.1:6379")
                .is_ok()
        );
        assert!(
            mk(&["api.github.com"])
                .check_net("https://api.github.com/repos")
                .is_ok()
        );
        assert!(
            mk(&["127.0.0.1:8080"])
                .check_net("http://127.0.0.1:8080/health")
                .is_ok()
        );

        // A different host is still refused.
        assert!(
            mk(&["api.github.com"])
                .check_net("https://evil.com")
                .is_err()
        );
        assert!(
            mk(&["127.0.0.1"])
                .check_net("mongodb://evil.example.com:27017/db")
                .is_err()
        );
        assert!(
            mk(&["db.internal"])
                .check_net("postgres://u:p@other.internal:5432/db")
                .is_err()
        );

        // The bare scheme prefix must never grant a host.
        assert!(
            mk(&["mongodb:"])
                .check_net("mongodb://evil.example.com:27017/db")
                .is_err()
        );
    }

    #[test]
    fn granular_net_and_env_permissions() {
        let p = Permissions::from_flags(
            false,
            None,
            None,
            Some(Some("api.github.com,127.0.0.1:8080".to_string())),
            Some(Some("PORT,APP_ENV".to_string())),
            None,
        );
        assert!(p.check_net("https://api.github.com/repos").is_ok());
        assert!(p.check_net("http://127.0.0.1:8080/health").is_ok());
        assert!(p.check_net("https://evil.com").is_err());
        assert!(p.check_env("PORT").is_ok());
        assert!(p.check_env("SECRET").is_err());
    }
}
