use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use thiserror::Error;

pub const OB_DIR: &str = ".ob";
pub const PACKAGES_SUBDIR: &str = "packages";

#[derive(Debug, Error)]
pub enum CacheError {
    #[error("unable to determine system global cache directory")]
    CacheDirUnavailable,

    #[error("cache I/O error at '{path}': {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// Estatísticas da materialização de um pacote em `.abi/packages/<alias>/`.
#[derive(Debug, Clone, Default)]
pub struct MaterializeStats {
    pub hardlinked_files: usize,
    pub copied_files: usize,
}

/// Relatório da operação `abi cache clean`.
#[derive(Debug, Clone)]
pub struct CleanReport {
    pub root: PathBuf,
    pub packages_count: usize,
    pub files_count: usize,
    pub bytes_freed: u64,
    pub dry_run: bool,
}

/// Gerenciador do cache global content-addressable (`~/.cache/abi/pkg/<owner>/<repo>/<sha256>/`).
#[derive(Debug, Clone)]
pub struct GlobalCache {
    root: PathBuf,
}

impl GlobalCache {
    /// Abre o cache global usando `OB_CACHE_DIR` (se definido) ou o diretório padrão da plataforma.
    pub fn open() -> Result<Self, CacheError> {
        let root = if let Ok(custom) = std::env::var("OB_CACHE_DIR") {
            if !custom.trim().is_empty() {
                PathBuf::from(custom)
            } else {
                default_cache_root()?
            }
        } else {
            default_cache_root()?
        };

        Ok(Self { root })
    }

    pub fn pkg_root(&self) -> PathBuf {
        self.root.join("pkg")
    }

    pub fn tmp_root(&self) -> PathBuf {
        self.root.join("tmp")
    }

    /// Caminho content-addressable de um pacote específico no cache global.
    pub fn package_dir(&self, owner: &str, repo: &str, sha256: &str) -> PathBuf {
        self.pkg_root().join(owner).join(repo).join(sha256)
    }

    /// Verifica se o pacote existe no cache global (checagem rápida de presença).
    pub fn has_package(&self, owner: &str, repo: &str, sha256: &str) -> bool {
        self.package_dir(owner, repo, sha256).is_dir()
    }

    /// Verifica a integridade completa do pacote em cache recalculando o SHA-256 do conteúdo extraído.
    /// Se o diretório existir mas estiver corrompido, remove-o automaticamente e retorna `Ok(false)`.
    pub fn verify_package(
        &self,
        owner: &str,
        repo: &str,
        expected_sha256: &str,
    ) -> Result<bool, CacheError> {
        let dir = self.package_dir(owner, repo, expected_sha256);
        if !dir.is_dir() {
            return Ok(false);
        }

        let actual = hash_directory(&dir)?;
        if actual == expected_sha256 {
            Ok(true)
        } else {
            let _ = fs::remove_dir_all(&dir);
            Ok(false)
        }
    }

    /// Cria um diretório temporário de staging dentro do mesmo filesystem do cache global.
    pub fn create_staging_dir(&self, prefix: &str) -> Result<PathBuf, CacheError> {
        let tmp_root = self.tmp_root();
        fs::create_dir_all(&tmp_root).map_err(|source| CacheError::Io {
            path: tmp_root.clone(),
            source,
        })?;

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id();

        for attempt in 0..1000u32 {
            let candidate = tmp_root.join(format!("{prefix}-{pid}-{nanos}-{attempt}"));
            match fs::create_dir(&candidate) {
                Ok(()) => return Ok(candidate),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(source) => {
                    return Err(CacheError::Io {
                        path: candidate,
                        source,
                    });
                }
            }
        }

        Err(CacheError::Io {
            path: tmp_root,
            source: io::Error::new(
                io::ErrorKind::AlreadyExists,
                "não foi possível criar diretório temporário único",
            ),
        })
    }

    /// Move um diretório extraído para o cache global de forma atômica (com fallback de cópia).
    pub fn store_extracted(
        &self,
        owner: &str,
        repo: &str,
        extracted_dir: &Path,
        sha256: &str,
    ) -> Result<PathBuf, CacheError> {
        let target = self.package_dir(owner, repo, sha256);

        if target.is_dir() {
            // The cache directory is *addressed* by the hash of its content,
            // but that only proves where it was put — not that it still holds
            // that content. A tampered cache would be materialised into the
            // project while `ob.lock` kept reporting a matching hash, making
            // the lockfile's integrity guarantee false.
            //
            // `verify_package` re-hashes the cached copy and evicts it on any
            // mismatch, so the "hit" path is as trustworthy as a fresh download.
            if self.verify_package(owner, repo, sha256)? {
                let _ = fs::remove_dir_all(extracted_dir);
                return Ok(target);
            }
            eprintln!(
                "ob: cache: the cached copy of {owner}/{repo} was evicted (content mismatch)"
            );
        }

        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|source| CacheError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }

        match fs::rename(extracted_dir, &target) {
            Ok(()) => Ok(target),
            Err(_) if target.is_dir() => {
                // Outro worker concorrente já armazenou o mesmo hash.
                let _ = fs::remove_dir_all(extracted_dir);
                Ok(target)
            }
            Err(_) => {
                // Fallback caso o staging esteja em outro dispositivo.
                copy_dir_recursive(extracted_dir, &target, false)?;
                let _ = fs::remove_dir_all(extracted_dir);
                Ok(target)
            }
        }
    }

    /// Limpa o cache global (ou apenas simula com `dry_run = true`).
    pub fn clean(&self, dry_run: bool) -> Result<CleanReport, CacheError> {
        let pkg_root = self.pkg_root();
        let tmp_root = self.tmp_root();

        let mut packages_count = 0usize;
        let mut files_count = 0usize;
        let mut bytes_freed = 0u64;

        if pkg_root.is_dir() {
            packages_count = count_cached_packages(&pkg_root);
            let (files, bytes) = dir_usage(&pkg_root)?;
            files_count += files;
            bytes_freed += bytes;
        }

        if tmp_root.is_dir() {
            let (files, bytes) = dir_usage(&tmp_root)?;
            files_count += files;
            bytes_freed += bytes;
        }

        if !dry_run {
            if pkg_root.exists() {
                fs::remove_dir_all(&pkg_root).map_err(|source| CacheError::Io {
                    path: pkg_root,
                    source,
                })?;
            }
            if tmp_root.exists() {
                fs::remove_dir_all(&tmp_root).map_err(|source| CacheError::Io {
                    path: tmp_root,
                    source,
                })?;
            }
        }

        Ok(CleanReport {
            root: self.root.clone(),
            packages_count,
            files_count,
            bytes_freed,
            dry_run,
        })
    }
}

/// Retorna `.ob/packages` dentro do diretório do projeto.
pub fn packages_dir(project_dir: &Path) -> PathBuf {
    project_dir.join(OB_DIR).join(PACKAGES_SUBDIR)
}

/// Materializa um pacote do cache global em `.abi/packages/<alias>/` usando hardlinks (com fallback para cópia).
pub fn materialize_package(
    cache_pkg_dir: &Path,
    project_dir: &Path,
    alias: &str,
) -> Result<MaterializeStats, CacheError> {
    let dest = packages_dir(project_dir).join(alias);

    if dest.exists() {
        fs::remove_dir_all(&dest).map_err(|source| CacheError::Io {
            path: dest.clone(),
            source,
        })?;
    }

    fs::create_dir_all(&dest).map_err(|source| CacheError::Io {
        path: dest.clone(),
        source,
    })?;

    copy_dir_recursive(cache_pkg_dir, &dest, true)
}

/// Remove `.abi/packages/<alias>/` se existir.
pub fn remove_materialized(project_dir: &Path, alias: &str) -> Result<bool, CacheError> {
    let dest = packages_dir(project_dir).join(alias);
    if !dest.exists() {
        return Ok(false);
    }

    fs::remove_dir_all(&dest).map_err(|source| CacheError::Io { path: dest, source })?;
    Ok(true)
}

/// Remove diretórios órfãos em `.abi/packages/` que não pertencem mais às dependências ativas.
pub fn prune_materialized(
    project_dir: &Path,
    active_aliases: &HashSet<String>,
) -> Result<Vec<String>, CacheError> {
    let pkg_dir = packages_dir(project_dir);
    if !pkg_dir.is_dir() {
        return Ok(Vec::new());
    }

    let mut removed = Vec::new();
    let entries = fs::read_dir(&pkg_dir).map_err(|source| CacheError::Io {
        path: pkg_dir.clone(),
        source,
    })?;

    for entry in entries {
        let entry = entry.map_err(|source| CacheError::Io {
            path: pkg_dir.clone(),
            source,
        })?;
        let name = entry.file_name().to_string_lossy().to_string();
        if !active_aliases.contains(&name) {
            let path = entry.path();
            if path.is_dir() {
                fs::remove_dir_all(&path).map_err(|source| CacheError::Io { path, source })?;
            } else {
                fs::remove_file(&path).map_err(|source| CacheError::Io { path, source })?;
            }
            removed.push(name);
        }
    }

    Ok(removed)
}

/// SHA-256 over `(relative path, executable bit)` of every regular file (L-06).
///
/// `hash_directory` covers names and contents but not permission bits, so flipping `+x` on a
/// script in the cache would go unnoticed. Returns `None` where there is no executable bit.
pub fn modes_digest(root: &Path) -> Result<Option<String>, CacheError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut entries = Vec::new();
        collect_entries(root, root, &mut entries)?;
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let mut hasher = Sha256::new();
        for (rel_path, full_path, kind) in entries {
            if let EntryKind::File = kind {
                let meta = fs::metadata(&full_path).map_err(|source| CacheError::Io {
                    path: full_path.clone(),
                    source,
                })?;
                let exec = meta.permissions().mode() & 0o111 != 0;
                hasher.update(rel_path.as_bytes());
                hasher.update(b"\0");
                hasher.update(if exec { b"x" } else { b"-" });
                hasher.update(b"\n");
            }
        }
        Ok(Some(hex::encode(hasher.finalize())))
    }
    #[cfg(not(unix))]
    {
        let _ = root;
        Ok(None)
    }
}

/// Calcula um hash SHA-256 determinístico sobre todo o conteúdo extraído de um diretório.
pub fn hash_directory(root: &Path) -> Result<String, CacheError> {
    let mut entries = Vec::new();
    collect_entries(root, root, &mut entries)?;
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];

    for (rel_path, full_path, kind) in entries {
        match kind {
            EntryKind::Dir => {
                hasher.update(b"D\0");
                hasher.update(rel_path.as_bytes());
                hasher.update(b"\0");
            }
            EntryKind::Symlink => {
                let target = fs::read_link(&full_path).map_err(|source| CacheError::Io {
                    path: full_path.clone(),
                    source,
                })?;
                hasher.update(b"L\0");
                hasher.update(rel_path.as_bytes());
                hasher.update(b"\0");
                hasher.update(target.to_string_lossy().as_bytes());
                hasher.update(b"\0");
            }
            EntryKind::File => {
                let mut file = File::open(&full_path).map_err(|source| CacheError::Io {
                    path: full_path.clone(),
                    source,
                })?;
                let meta = file.metadata().map_err(|source| CacheError::Io {
                    path: full_path.clone(),
                    source,
                })?;
                hasher.update(b"F\0");
                hasher.update(rel_path.as_bytes());
                hasher.update(b"\0");
                hasher.update(meta.len().to_be_bytes());
                loop {
                    let read = file.read(&mut buf).map_err(|source| CacheError::Io {
                        path: full_path.clone(),
                        source,
                    })?;
                    if read == 0 {
                        break;
                    }
                    hasher.update(&buf[..read]);
                }
            }
        }
    }

    Ok(hex::encode(hasher.finalize()))
}

#[derive(Debug, Clone, Copy)]
enum EntryKind {
    Dir,
    File,
    Symlink,
}

fn collect_entries(
    root: &Path,
    current: &Path,
    out: &mut Vec<(String, PathBuf, EntryKind)>,
) -> Result<(), CacheError> {
    let dir_entries = fs::read_dir(current).map_err(|source| CacheError::Io {
        path: current.to_path_buf(),
        source,
    })?;

    for entry in dir_entries {
        let entry = entry.map_err(|source| CacheError::Io {
            path: current.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");

        let meta = fs::symlink_metadata(&path).map_err(|source| CacheError::Io {
            path: path.clone(),
            source,
        })?;

        if meta.file_type().is_symlink() {
            out.push((rel, path, EntryKind::Symlink));
        } else if meta.is_dir() {
            out.push((rel, path.clone(), EntryKind::Dir));
            collect_entries(root, &path, out)?;
        } else if meta.is_file() {
            out.push((rel, path, EntryKind::File));
        }
    }

    Ok(())
}

fn copy_dir_recursive(
    src: &Path,
    dst: &Path,
    prefer_hardlink: bool,
) -> Result<MaterializeStats, CacheError> {
    let mut stats = MaterializeStats::default();
    fs::create_dir_all(dst).map_err(|source| CacheError::Io {
        path: dst.to_path_buf(),
        source,
    })?;

    let entries = fs::read_dir(src).map_err(|source| CacheError::Io {
        path: src.to_path_buf(),
        source,
    })?;

    for entry in entries {
        let entry = entry.map_err(|source| CacheError::Io {
            path: src.to_path_buf(),
            source,
        })?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        let meta = fs::symlink_metadata(&src_path).map_err(|source| CacheError::Io {
            path: src_path.clone(),
            source,
        })?;

        if meta.file_type().is_symlink() {
            let target = fs::read_link(&src_path).map_err(|source| CacheError::Io {
                path: src_path.clone(),
                source,
            })?;
            create_symlink(&target, &dst_path)?;
        } else if meta.is_dir() {
            let sub = copy_dir_recursive(&src_path, &dst_path, prefer_hardlink)?;
            stats.hardlinked_files += sub.hardlinked_files;
            stats.copied_files += sub.copied_files;
        } else if meta.is_file() {
            if prefer_hardlink && fs::hard_link(&src_path, &dst_path).is_ok() {
                stats.hardlinked_files += 1;
            } else {
                fs::copy(&src_path, &dst_path).map_err(|source| CacheError::Io {
                    path: dst_path,
                    source,
                })?;
                stats.copied_files += 1;
            }
        }
    }

    Ok(stats)
}

fn create_symlink(target: &Path, link_path: &Path) -> Result<(), CacheError> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link_path).map_err(|source| CacheError::Io {
            path: link_path.to_path_buf(),
            source,
        })
    }
    #[cfg(windows)]
    {
        let res = if target.is_dir() {
            std::os::windows::fs::symlink_dir(target, link_path)
        } else {
            std::os::windows::fs::symlink_file(target, link_path)
        };
        res.map_err(|source| CacheError::Io {
            path: link_path.to_path_buf(),
            source,
        })
    }
}

fn default_cache_root() -> Result<PathBuf, CacheError> {
    if let Some(base) = dirs::cache_dir() {
        return Ok(base.join("ob"));
    }
    if let Some(home) = dirs::home_dir() {
        return Ok(home.join(".cache").join("ob"));
    }
    Err(CacheError::CacheDirUnavailable)
}

fn count_cached_packages(pkg_root: &Path) -> usize {
    let mut count = 0usize;
    let Ok(owners) = fs::read_dir(pkg_root) else {
        return 0;
    };
    for owner in owners.flatten() {
        let Ok(repos) = fs::read_dir(owner.path()) else {
            continue;
        };
        for repo in repos.flatten() {
            let Ok(hashes) = fs::read_dir(repo.path()) else {
                continue;
            };
            for hash in hashes.flatten() {
                if hash.path().is_dir() {
                    count += 1;
                }
            }
        }
    }
    count
}

fn dir_usage(dir: &Path) -> Result<(usize, u64), CacheError> {
    let mut files = 0usize;
    let mut bytes = 0u64;

    let entries = fs::read_dir(dir).map_err(|source| CacheError::Io {
        path: dir.to_path_buf(),
        source,
    })?;

    for entry in entries {
        let entry = entry.map_err(|source| CacheError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|source| CacheError::Io {
            path: path.clone(),
            source,
        })?;

        if meta.file_type().is_symlink() {
            files += 1;
        } else if meta.is_dir() {
            let (f, b) = dir_usage(&path)?;
            files += f;
            bytes += b;
        } else if meta.is_file() {
            files += 1;
            bytes += meta.len();
        }
    }

    Ok((files, bytes))
}

/// Formata tamanhos em bytes de forma legível para humanos.
pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.2} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.2} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a cache rooted at a temporary directory.
    fn temp_cache(tag: &str) -> GlobalCache {
        let root = std::env::temp_dir().join(format!("orbita-cache-test-{tag}"));
        let _ = fs::remove_dir_all(&root);
        GlobalCache { root }
    }

    #[test]
    fn store_extracted_evicts_a_tampered_cache_entry() {
        let cache = temp_cache("tamper");
        let owner = "acme";
        let repo = "widget";

        // Stage a package and store it.
        let staging = cache.create_staging_dir("stage").unwrap();
        fs::create_dir_all(staging.join("src")).unwrap();
        fs::write(staging.join("src/init.tyl"), "return 1\n").unwrap();
        let sha = hash_directory(&staging).unwrap();

        let stored = cache.store_extracted(owner, repo, &staging, &sha).unwrap();
        assert!(stored.is_dir());

        // A second, untouched store hits the cache.
        let staging2 = cache.create_staging_dir("stage2").unwrap();
        fs::create_dir_all(staging2.join("src")).unwrap();
        fs::write(staging2.join("src/init.tyl"), "return 1\n").unwrap();
        let hit = cache.store_extracted(owner, repo, &staging2, &sha).unwrap();
        assert_eq!(hit, stored);

        // Tamper with the cached copy: the next store must not trust it.
        fs::write(stored.join("src/init.tyl"), "return 666\n").unwrap();
        let staging3 = cache.create_staging_dir("stage3").unwrap();
        fs::create_dir_all(staging3.join("src")).unwrap();
        fs::write(staging3.join("src/init.tyl"), "return 1\n").unwrap();
        let refreshed = cache.store_extracted(owner, repo, &staging3, &sha).unwrap();

        // The tampered content is gone: the directory now holds the good copy.
        let content = fs::read_to_string(refreshed.join("src/init.tyl")).unwrap();
        assert_eq!(
            content, "return 1\n",
            "a tampered cache entry was materialised"
        );

        let _ = fs::remove_dir_all(cache.pkg_root());
    }

    #[test]
    fn verify_package_evicts_on_mismatch() {
        let cache = temp_cache("verify");
        let staging = cache.create_staging_dir("stage").unwrap();
        fs::write(staging.join("a.txt"), "hello").unwrap();
        let sha = hash_directory(&staging).unwrap();
        let stored = cache
            .store_extracted("acme", "widget", &staging, &sha)
            .unwrap();

        assert!(cache.verify_package("acme", "widget", &sha).unwrap());
        fs::write(stored.join("a.txt"), "tampered").unwrap();
        assert!(!cache.verify_package("acme", "widget", &sha).unwrap());
        assert!(!stored.exists(), "the mismatching entry was not evicted");

        let _ = fs::remove_dir_all(cache.pkg_root());
    }

    #[cfg(unix)]
    #[test]
    fn modes_digest_detects_a_flipped_executable_bit() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ob-modes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let script = dir.join("run.sh");
        fs::write(&script, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o644)).unwrap();
        let before = modes_digest(&dir).unwrap().unwrap();
        let content_before = hash_directory(&dir).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let after = modes_digest(&dir).unwrap().unwrap();
        assert_ne!(before, after, "the +x flip went unnoticed");
        // The content hash alone cannot see it: this is exactly L-06.
        assert_eq!(content_before, hash_directory(&dir).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }
}
