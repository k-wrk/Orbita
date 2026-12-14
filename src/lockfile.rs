use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const LOCKFILE_NAME: &str = "ob.lock";

#[derive(Debug, Error)]
pub enum LockfileError {
    #[error("I/O error accessing '{path}': {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to parse '{path}': {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },

    #[error("failed to serialize '{path}': {source}")]
    Serialize {
        path: PathBuf,
        #[source]
        source: toml::ser::Error,
    },

    #[error(
        "invalid Orbita version in ob.lock: '{version}' ([orbita] version must look like 0.9.9)"
    )]
    InvalidOrbitaVersion { version: String },

    #[error("invalid SHA-256 hash in ob.lock for package '{name}': '{sha256}'")]
    InvalidSha256 { name: String, sha256: String },

    #[error(
        "file permissions of '{name}' changed since ob.lock was written (executable bits differ):\n  expected (ob.lock): {expected}\n  actual:             {actual}\n  hint: the package cache may have been tampered with; run `ob cache clean` and `ob sync`"
    )]
    ModesMismatch {
        name: String,
        expected: String,
        actual: String,
    },

    #[error(
        "integrity mismatch (SHA-256) for '{name}' ({pkg_source}@{requested}):\n  expected (ob.lock): {expected}\n  actual:             {actual}\n  hint: check whether the remote tag/branch changed or remove the entry from ob.lock to refresh"
    )]
    HashMismatch {
        name: String,
        pkg_source: String,
        requested: String,
        expected: String,
        actual: String,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Lockfile {
    /// The Orbita version the project was last locked with (`ob self lock`, recorded by `ob sync`
    /// when absent). No hash: a release archive differs per platform, so it could not be shared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orbita: Option<LockedOrbita>,
    #[serde(default)]
    pub package: Vec<LockedPackage>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LockedOrbita {
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LockedPackage {
    pub name: String,
    pub source: String,
    pub requested: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_rev: Option<String>,
    pub sha256: String,
    /// SHA-256 over the executable bit of every file (L-06). Absent in locks written before
    /// 0.6; it is recorded on the next `ob sync` and verified from then on. Unix only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modes_sha256: Option<String>,
}

impl LockedPackage {
    /// Checks whether the package in the lockfile matches the requested origin and reference.
    pub fn matches_spec(&self, source: &str, requested: &str) -> bool {
        self.source == source && self.requested == requested
    }

    /// Validates that the computed hash matches the one recorded in the lockfile exactly.
    pub fn verify_sha256(&self, actual_sha256: &str) -> Result<(), LockfileError> {
        if self.sha256 != actual_sha256 {
            return Err(LockfileError::HashMismatch {
                name: self.name.clone(),
                pkg_source: self.source.clone(),
                requested: self.requested.clone(),
                expected: self.sha256.clone(),
                actual: actual_sha256.to_string(),
            });
        }
        Ok(())
    }

    /// Checks the permission digest, or records it when the lock predates it.
    /// `actual` is `None` on platforms without an executable bit (nothing to check).
    pub fn verify_or_record_modes(&mut self, actual: Option<String>) -> Result<(), LockfileError> {
        let Some(actual) = actual else {
            return Ok(());
        };
        match &self.modes_sha256 {
            Some(expected) if *expected != actual => Err(LockfileError::ModesMismatch {
                name: self.name.clone(),
                expected: expected.clone(),
                actual,
            }),
            Some(_) => Ok(()),
            None => {
                self.modes_sha256 = Some(actual);
                Ok(())
            }
        }
    }

    /// Returns the first 12 characters of the SHA-256 for compact display.
    pub fn short_sha256(&self) -> &str {
        let len = self.sha256.len().min(12);
        &self.sha256[..len]
    }
}

impl Lockfile {
    pub fn path_in(dir: &Path) -> PathBuf {
        dir.join(LOCKFILE_NAME)
    }

    /// Loads `abi.lock` if it exists; otherwise returns an empty lockfile.
    pub fn load_or_default(dir: &Path) -> Result<Self, LockfileError> {
        let path = Self::path_in(dir);
        if !path.exists() {
            return Ok(Self::default());
        }

        let content = fs::read_to_string(&path).map_err(|source| LockfileError::Io {
            path: path.clone(),
            source,
        })?;

        let lockfile: Self = toml::from_str(&content).map_err(|source| LockfileError::Parse {
            path: path.clone(),
            source,
        })?;

        lockfile.validate()?;
        Ok(lockfile)
    }

    /// Validates the format of the hashes recorded in `abi.lock`.
    pub fn validate(&self) -> Result<(), LockfileError> {
        if let Some(o) = &self.orbita
            && semver::Version::parse(&o.version).is_err()
        {
            return Err(LockfileError::InvalidOrbitaVersion {
                version: o.version.clone(),
            });
        }
        for pkg in &self.package {
            if !is_valid_sha256(&pkg.sha256) {
                return Err(LockfileError::InvalidSha256 {
                    name: pkg.name.clone(),
                    sha256: pkg.sha256.clone(),
                });
            }
        }
        Ok(())
    }

    /// Saves `abi.lock`, deterministically sorted by package name.
    pub fn save(&mut self, dir: &Path) -> Result<PathBuf, LockfileError> {
        self.package.sort_by(|a, b| a.name.cmp(&b.name));

        let path = Self::path_in(dir);
        let body = toml::to_string_pretty(self).map_err(|source| LockfileError::Serialize {
            path: path.clone(),
            source,
        })?;

        let content = format!(
            "# This file is automatically generated by ob (Orbita). Do not edit manually.\n\n{body}"
        );

        fs::write(&path, content).map_err(|source| LockfileError::Io {
            path: path.clone(),
            source,
        })?;

        Ok(path)
    }

    /// The locked Orbita version, when `[orbita]` is present and parses.
    pub fn orbita_version(&self) -> Option<semver::Version> {
        semver::Version::parse(&self.orbita.as_ref()?.version).ok()
    }

    pub fn get(&self, name: &str) -> Option<&LockedPackage> {
        self.package.iter().find(|p| p.name == name)
    }

    pub fn upsert(&mut self, pkg: LockedPackage) {
        if let Some(existing) = self.package.iter_mut().find(|p| p.name == pkg.name) {
            *existing = pkg;
        } else {
            self.package.push(pkg);
        }
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.package.len();
        self.package.retain(|p| p.name != name);
        self.package.len() != before
    }

    pub fn retain_names(&mut self, active_names: &HashSet<String>) {
        self.package.retain(|p| active_names.contains(&p.name));
    }
}

pub fn is_valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod modes_tests {
    use super::*;

    fn pkg(modes: Option<&str>) -> LockedPackage {
        LockedPackage {
            name: "x".into(),
            source: "github.com/o/r".into(),
            requested: "v1".into(),
            resolved_rev: None,
            sha256: "0".repeat(64),
            modes_sha256: modes.map(String::from),
        }
    }

    #[test]
    fn a_lock_without_modes_is_upgraded_in_place() {
        let mut p = pkg(None);
        p.verify_or_record_modes(Some("abc".into())).unwrap();
        assert_eq!(p.modes_sha256.as_deref(), Some("abc"));
    }

    #[test]
    fn a_changed_permission_digest_is_rejected() {
        let mut p = pkg(Some("abc"));
        assert!(p.verify_or_record_modes(Some("abc".into())).is_ok());
        let err = p.verify_or_record_modes(Some("def".into())).unwrap_err();
        assert!(matches!(err, LockfileError::ModesMismatch { .. }));
        // Platforms without an executable bit skip the check.
        assert!(p.verify_or_record_modes(None).is_ok());
    }

    #[test]
    fn old_lockfiles_still_parse_and_new_fields_are_optional_on_disk() {
        let old = "[[package]]\nname = \"x\"\nsource = \"s\"\nrequested = \"v1\"\nsha256 = \""
            .to_string()
            + &"a".repeat(64)
            + "\"\n";
        let lock: Lockfile = toml::from_str(&old).unwrap();
        assert!(lock.package[0].modes_sha256.is_none());
        let out = toml::to_string_pretty(&lock).unwrap();
        assert!(!out.contains("modes_sha256"));
    }
}
