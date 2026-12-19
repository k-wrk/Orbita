use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use tar::{Archive, Builder, Header};

use crate::manifest::Manifest;
use crate::permissions::Permissions;

const BUNDLE_MAGIC: &[u8; 16] = b"ORBITA_BUNDLE_V1";
const META_ENTRY: &str = "__orb_meta__.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleMeta {
    pub entry: String,
    pub permissions: Permissions,
}

pub struct LoadedBundle {
    pub meta: BundleMeta,
    pub files: HashMap<String, Vec<u8>>,
}

pub struct CompileReport {
    pub output_path: PathBuf,
    pub total_bytes: u64,
    pub script_files: usize,
    pub embedded_assets: usize,
}

/// Checks whether the current executable carries an Orbita bundle appended at the end (estilo `go build` / `bun build --compile`).
pub fn try_load_embedded_bundle() -> Result<Option<LoadedBundle>> {
    let exe_path = std::env::current_exe().context("failed to locate the current executable")?;
    let mut file = File::open(&exe_path)?;
    let file_len = file.metadata()?.len();

    // Trailer = [u64 archive_len LE (8 bytes)] + [MAGIC (16 bytes)] = 24 bytes
    if file_len < 24 {
        return Ok(None);
    }

    file.seek(SeekFrom::End(-24))?;
    let mut trailer = [0u8; 24];
    file.read_exact(&mut trailer)?;

    if &trailer[8..24] != BUNDLE_MAGIC {
        return Ok(None);
    }

    let archive_len = u64::from_le_bytes(trailer[0..8].try_into().unwrap());
    if archive_len == 0 || archive_len + 24 > file_len {
        anyhow::bail!("trailer de bundle Orbita corrompido");
    }

    let archive_start = file_len - 24 - archive_len;
    file.seek(SeekFrom::Start(archive_start))?;
    let mut archive_bytes = vec![0u8; archive_len as usize];
    file.read_exact(&mut archive_bytes)?;

    let decoder = GzDecoder::new(Cursor::new(archive_bytes));
    let mut archive = Archive::new(decoder);

    let mut files = HashMap::new();
    let mut meta: Option<BundleMeta> = None;

    for entry_res in archive.entries()? {
        let mut entry = entry_res?;
        let path = entry.path()?.to_string_lossy().replace('\\', "/");
        let mut buf = Vec::new();
        entry.read_to_end(&mut buf)?;

        if path == META_ENTRY {
            meta = Some(
                serde_json::from_slice(&buf)
                    .context("invalid __orb_meta__.json metadata in the executable")?,
            );
        } else {
            files.insert(path, buf);
        }
    }

    let meta = meta.context("missing __orb_meta__.json metadata in the executable")?;
    Ok(Some(LoadedBundle { meta, files }))
}

/// Compiles a Lua/TypeLua/Luax project + `.orb/packages/` dependencies + `[embed]` files
/// into a single self-contained executable.
pub fn compile_single_executable(
    project_dir: &Path,
    entry_file: &Path,
    output_path: &Path,
    permissions: Permissions,
    extra_embed_globs: &[String],
) -> Result<CompileReport> {
    let abs_project = project_dir
        .canonicalize()
        .unwrap_or_else(|_| project_dir.to_path_buf());
    let abs_entry = if entry_file.is_absolute() {
        entry_file.to_path_buf()
    } else {
        abs_project.join(entry_file)
    };
    let abs_entry_hint = abs_entry.clone();
    let abs_entry = abs_entry.canonicalize().with_context(|| {
        format!(
            "entry file '{}' not found{}",
            entry_file.display(),
            crate::style::missing_file_hint(&abs_entry_hint)
        )
    })?;

    let entry_rel = abs_entry
        .strip_prefix(&abs_project)
        .unwrap_or(&abs_entry)
        .to_string_lossy()
        .replace('\\', "/");

    let mut tar_buf = Vec::new();
    let mut script_files = 0usize;
    let mut embedded_assets = 0usize;

    {
        let encoder = GzEncoder::new(&mut tar_buf, Compression::default());
        let mut tar = Builder::new(encoder);

        // 1. Metadados
        let meta = BundleMeta {
            entry: entry_rel.clone(),
            permissions,
        };
        let meta_bytes = serde_json::to_vec(&meta)?;
        append_bytes(&mut tar, META_ENTRY, &meta_bytes)?;

        // 2. Project source (.lua, .tyl, .luax, .tylx) e .orb/packages/
        let mut code_files = Vec::new();
        collect_code_files(&abs_project, &abs_project, &mut code_files)?;
        if !code_files.iter().any(|(rel, _)| rel == &entry_rel) {
            code_files.push((entry_rel.clone(), abs_entry.clone()));
        }
        code_files.sort_by(|a, b| a.0.cmp(&b.0));

        for (rel, full) in code_files {
            let data = fs::read(&full)?;
            append_bytes(&mut tar, &rel, &data)?;
            script_files += 1;
        }

        // 3. Embedded files (via `[embed]` in orb.toml + `--embed` on the CLI)
        let mut patterns: Vec<String> = extra_embed_globs.to_vec();
        if let Ok(Some(manifest)) = Manifest::load_optional(&abs_project)
            && let Some(embed_cfg) = manifest.embed
        {
            patterns.extend(embed_cfg.include);
        }

        let mut seen_embeds = std::collections::HashSet::new();
        for pattern in patterns {
            let matched_files = resolve_embed_pattern(&abs_project, &pattern);
            // L-08: an embed pattern must not pull files from outside the project root
            // into a distributable binary (`../secrets/*`, absolute paths, symlinks).
            let root_canon = abs_project
                .canonicalize()
                .unwrap_or_else(|_| abs_project.clone());
            for matched in matched_files {
                let inside = matched
                    .canonicalize()
                    .map(|c| c.starts_with(&root_canon))
                    .unwrap_or(false);
                if !inside {
                    eprintln!(
                        "warning: [embed] pattern '{}' matched '{}' outside the project root; skipped",
                        pattern,
                        matched.display()
                    );
                    continue;
                }
                if matched.is_file() {
                    let rel = matched
                        .strip_prefix(&abs_project)
                        .unwrap_or(&matched)
                        .to_string_lossy()
                        .replace('\\', "/");
                    if seen_embeds.insert(rel.clone()) {
                        let data = fs::read(&matched)?;
                        append_bytes(&mut tar, &format!("__embed__/{rel}"), &data)?;
                        embedded_assets += 1;
                    }
                }
            }
        }

        let encoder = tar.into_inner()?;
        encoder.finish()?;
    }

    // 4. Copies the current `orb` binary and appends the archive + trailer
    let current_exe =
        std::env::current_exe().context("failed to locate the current `orb` binary")?;
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let mut base_bytes = fs::read(&current_exe)?;
    // If the current binary were already a bundle, avoid stacking trailers
    if base_bytes.len() >= 24 && &base_bytes[base_bytes.len() - 16..] == BUNDLE_MAGIC {
        let len_offset = base_bytes.len() - 24;
        let old_len =
            u64::from_le_bytes(base_bytes[len_offset..len_offset + 8].try_into().unwrap());
        let cut = base_bytes.len().saturating_sub(24 + old_len as usize);
        base_bytes.truncate(cut);
    }

    let mut out_file = File::create(output_path)
        .with_context(|| format!("could not create '{}'", output_path.display()))?;
    out_file.write_all(&base_bytes)?;
    out_file.write_all(&tar_buf)?;
    out_file.write_all(&(tar_buf.len() as u64).to_le_bytes())?;
    out_file.write_all(BUNDLE_MAGIC)?;
    out_file.flush()?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o755);
        fs::set_permissions(output_path, perms)?;
    }

    let total_bytes = fs::metadata(output_path)?.len();
    Ok(CompileReport {
        output_path: output_path.to_path_buf(),
        total_bytes,
        script_files,
        embedded_assets,
    })
}

fn append_bytes<W: Write>(tar: &mut Builder<W>, path: &str, data: &[u8]) -> Result<()> {
    let mut header = Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append_data(&mut header, path, data)?;
    Ok(())
}

fn collect_code_files(root: &Path, current: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
    if !current.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(current)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();

        if path.is_dir() {
            if matches!(name.as_str(), ".git" | "target" | "node_modules" | "dist") {
                continue;
            }
            collect_code_files(root, &path, out)?;
        } else if is_lua_source(&name) {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, path));
        }
    }
    Ok(())
}

fn is_lua_source(name: &str) -> bool {
    name.ends_with(".lua")
        || name.ends_with(".tyl")
        || name.ends_with(".luax")
        || name.ends_with(".tylx")
        || name.ends_with(".html")
        || name.ends_with(".css")
}

fn resolve_embed_pattern(project_root: &Path, pattern: &str) -> Vec<PathBuf> {
    let norm = pattern.trim_start_matches("./");
    // Handles recursive directory patterns such as `assets/**` or `assets/**/*` directly
    if let Some(dir_prefix) = norm
        .strip_suffix("/**/*")
        .or_else(|| norm.strip_suffix("/**"))
    {
        let dir = project_root.join(dir_prefix);
        let mut out = Vec::new();
        collect_all_files_recursive(&dir, &mut out);
        out.sort();
        return out;
    }

    let direct = project_root.join(norm);
    if direct.is_file() {
        return vec![direct];
    }

    let full_pattern = project_root.join(norm);
    let pattern_str = full_pattern.to_string_lossy().to_string();
    let mut out = Vec::new();
    if let Ok(paths) = glob::glob(&pattern_str) {
        for matched in paths.flatten() {
            if matched.is_file() {
                out.push(matched);
            }
        }
    }
    out.sort();
    out
}

fn collect_all_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_all_files_recursive(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}
