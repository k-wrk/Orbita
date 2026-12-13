use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::spec::{PackageSpec, SpecError, validate_alias};

pub const MANIFEST_FILE: &str = "ob.toml";

#[derive(Debug, Error)]
pub enum ManifestError {
    #[error("manifest '{0}' not found; run `ob init` to create a project")]
    NotFound(PathBuf),

    #[error("manifest '{0}' already exists in this directory")]
    AlreadyExists(PathBuf),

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

    #[error("invalid dependency '{alias}' in ob.toml: {source}")]
    InvalidDependency {
        alias: String,
        #[source]
        source: SpecError,
    },

    #[error("dependency '{0}' not found in [dependencies] in ob.toml")]
    DependencyNotFound(String),
}

/// `[project]`: what the project needs from the tool.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectConfig {
    /// Version requirement of Orbita, for example `^0.9.8`. See `crate::toolchain`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orbita: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EmbedConfig {
    #[serde(default)]
    pub include: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PermissionsConfig {
    #[serde(default)]
    pub allow_all: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub write: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub net: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub run: Vec<String>,
}

impl PermissionsConfig {
    pub fn to_permissions(&self) -> crate::permissions::Permissions {
        use crate::permissions::{PermissionState, Permissions};
        if self.allow_all {
            return Permissions::allow_all();
        }
        let convert = |list: &[String]| -> PermissionState {
            if list.is_empty() {
                PermissionState::Denied
            } else if list.iter().any(|s| s == "*") {
                PermissionState::AllowAll
            } else {
                PermissionState::AllowList(list.to_vec())
            }
        };
        Permissions {
            allow_read: convert(&self.read),
            allow_write: convert(&self.write),
            allow_net: convert(&self.net),
            allow_env: convert(&self.env),
            allow_run: convert(&self.run),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub package: PackageMeta,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectConfig>,

    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,

    #[serde(default)]
    pub scripts: BTreeMap<String, String>,

    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub paths: BTreeMap<String, String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<PermissionsConfig>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embed: Option<EmbedConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageMeta {
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
}

impl Manifest {
    /// Creates a default initial manifest for Lua/TypeLua projects.
    pub fn new(name: impl Into<String>) -> Self {
        let mut scripts = BTreeMap::new();
        scripts.insert("dev".to_string(), "ob run src/main.tyl --watch".to_string());
        scripts.insert("test".to_string(), "ob test".to_string());

        Self {
            package: PackageMeta {
                name: name.into(),
                version: "0.1.0".to_string(),
                description: None,
                license: None,
                entry: Some("src/main.tyl".to_string()),
            },
            project: Some(ProjectConfig {
                orbita: Some(crate::toolchain::default_pin()),
            }),
            dependencies: BTreeMap::new(),
            scripts,
            paths: BTreeMap::new(),
            permissions: None,
            embed: Some(EmbedConfig {
                include: vec!["assets/**".to_string()],
            }),
        }
    }

    /// Default path of `orb.toml` from a root directory.
    pub fn path_in(dir: &Path) -> PathBuf {
        dir.join(MANIFEST_FILE)
    }

    /// Loads and validates the `orb.toml` of the given directory.
    pub fn load(dir: &Path) -> Result<Self, ManifestError> {
        let path = Self::path_in(dir);
        if !path.exists() {
            return Err(ManifestError::NotFound(path));
        }

        let content = fs::read_to_string(&path).map_err(|source| ManifestError::Io {
            path: path.clone(),
            source,
        })?;

        let manifest: Self = toml::from_str(&content).map_err(|source| ManifestError::Parse {
            path: path.clone(),
            source,
        })?;

        Ok(manifest)
    }

    /// Loads `orb.toml` if it exists; otherwise returns `Ok(None)`.
    pub fn load_optional(dir: &Path) -> Result<Option<Self>, ManifestError> {
        let path = Self::path_in(dir);
        if !path.exists() {
            return Ok(None);
        }
        Self::load(dir).map(Some)
    }

    /// Saves `orb.toml` in the given directory, formatted and deterministic.
    pub fn save(&self, dir: &Path) -> Result<PathBuf, ManifestError> {
        let path = Self::path_in(dir);
        let content = toml::to_string_pretty(self).map_err(|source| ManifestError::Serialize {
            path: path.clone(),
            source,
        })?;

        fs::write(&path, content).map_err(|source| ManifestError::Io {
            path: path.clone(),
            source,
        })?;

        Ok(path)
    }

    /// Validates and returns every dependency declared in `[dependencies]`.
    pub fn parsed_dependencies(&self) -> Result<Vec<(String, PackageSpec)>, ManifestError> {
        let mut result = Vec::with_capacity(self.dependencies.len());
        for (alias, raw_spec) in &self.dependencies {
            validate_alias(alias).map_err(|source| ManifestError::InvalidDependency {
                alias: alias.clone(),
                source,
            })?;
            let spec = PackageSpec::parse(raw_spec).map_err(|source| {
                ManifestError::InvalidDependency {
                    alias: alias.clone(),
                    source,
                }
            })?;
            result.push((alias.clone(), spec));
        }
        Ok(result)
    }

    /// Inserts or updates a dependency in `[dependencies]`.
    pub fn set_dependency(&mut self, alias: String, spec: &PackageSpec) {
        self.dependencies.insert(alias, spec.to_string());
    }

    /// Removes a dependency from `[dependencies]`.
    pub fn remove_dependency(&mut self, alias: &str) -> Result<String, ManifestError> {
        self.dependencies
            .remove(alias)
            .ok_or_else(|| ManifestError::DependencyNotFound(alias.to_string()))
    }
}

/// Initializes `orb.toml` in the current directory and adds `.orb/` to `.gitignore` if it exists.
pub fn init_project(dir: &Path, name: Option<String>) -> Result<(PathBuf, bool), ManifestError> {
    let manifest_path = Manifest::path_in(dir);
    if manifest_path.exists() {
        return Err(ManifestError::AlreadyExists(manifest_path));
    }

    let project_name = match name {
        Some(n) if !n.trim().is_empty() => n.trim().to_string(),
        _ => dir
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("my-project")
            .to_string(),
    };

    let manifest = Manifest::new(project_name);
    let saved_path = manifest.save(dir)?;
    let gitignore_updated = ensure_gitignore_entry(dir)?;

    Ok((saved_path, gitignore_updated))
}

fn ensure_gitignore_entry(dir: &Path) -> Result<bool, ManifestError> {
    let gitignore_path = dir.join(".gitignore");
    if !gitignore_path.exists() {
        return Ok(false);
    }

    let content = fs::read_to_string(&gitignore_path).map_err(|source| ManifestError::Io {
        path: gitignore_path.clone(),
        source,
    })?;

    let already_ignored = content
        .lines()
        .map(str::trim)
        .any(|line| line == ".ob/" || line == ".ob" || line == "/.ob/" || line == "/.ob");

    if already_ignored {
        return Ok(false);
    }

    let mut updated = content;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str(".ob/\n");

    fs::write(&gitignore_path, updated).map_err(|source| ManifestError::Io {
        path: gitignore_path,
        source,
    })?;

    Ok(true)
}
