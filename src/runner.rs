use std::path::Path;
use std::process::Stdio;

use thiserror::Error;
use tokio::process::Command;

use crate::cache::{GlobalCache, packages_dir};
use crate::lockfile::Lockfile;
use crate::manifest::Manifest;
use crate::spec::PackageSpec;

#[derive(Debug, Error)]
pub enum RunnerError {
    #[error("script '{name}' not found in [scripts] in ob.toml{available}")]
    ScriptNotFound { name: String, available: String },

    #[error("failed to execute script '{name}': {source}")]
    Execution {
        name: String,
        #[source]
        source: std::io::Error,
    },
}

/// Executa um script definido em `[scripts]` no `abi.toml`, injetando `ABI_PACKAGES_DIR`
/// e repassando argumentos extras ao shell do sistema.
pub async fn run_script(
    project_dir: &Path,
    manifest: &Manifest,
    script_name: &str,
    extra_args: &[String],
) -> Result<i32, RunnerError> {
    let Some(script_cmd) = manifest.scripts.get(script_name) else {
        let available = if manifest.scripts.is_empty() {
            String::from(" (nenhum script definido)")
        } else {
            let names: Vec<&str> = manifest.scripts.keys().map(String::as_str).collect();
            format!("\n  scripts disponíveis: {}", names.join(", "))
        };
        return Err(RunnerError::ScriptNotFound {
            name: script_name.to_string(),
            available,
        });
    };

    let abs_packages_dir = match project_dir.canonicalize() {
        Ok(abs_root) => packages_dir(&abs_root),
        Err(_) => packages_dir(project_dir),
    };

    let full_command = build_shell_command(script_cmd, extra_args);

    #[cfg(unix)]
    let mut cmd = {
        let mut c = Command::new("sh");
        c.arg("-c").arg(&full_command);
        c
    };

    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(&full_command);
        c
    };

    let status = cmd
        .current_dir(project_dir)
        .env("OB_PACKAGES_DIR", &abs_packages_dir)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .await
        .map_err(|source| RunnerError::Execution {
            name: script_name.to_string(),
            source,
        })?;

    Ok(status.code().unwrap_or(1))
}

/// Exibe de forma limpa a árvore de dependências declaradas, versões, status e prefixo SHA-256.
pub fn print_tree(
    project_dir: &Path,
    manifest: &Manifest,
    lockfile: &Lockfile,
    cache: &GlobalCache,
) {
    println!("{} v{}", manifest.package.name, manifest.package.version);

    if manifest.dependencies.is_empty() {
        println!("└── (no dependencies declared)");
        return;
    }

    let pkg_dir = packages_dir(project_dir);
    let total = manifest.dependencies.len();

    for (idx, (alias, raw_spec)) in manifest.dependencies.iter().enumerate() {
        let branch = if idx + 1 == total {
            "└──"
        } else {
            "├──"
        };

        let parsed = PackageSpec::parse(raw_spec).ok();
        let locked = lockfile.get(alias);

        let (status, hash_info) = match (parsed.as_ref(), locked) {
            (Some(spec), Some(entry)) if entry.matches_spec(&spec.source(), &spec.reference) => {
                let in_cache = cache.has_package(&spec.owner, &spec.repo, &entry.sha256);
                let materialized = pkg_dir.join(alias).is_dir();

                let status = match (in_cache, materialized) {
                    (true, true) => "synced",
                    (true, false) => "cached",
                    (false, true) => "local (uncached)",
                    (false, false) => "pending (locked)",
                };

                let rev_suffix = entry
                    .resolved_rev
                    .as_deref()
                    .map(|r| format!(" rev:{}", &r[..r.len().min(7)]))
                    .unwrap_or_default();

                (status, format!("sha256:{}{}", entry.short_sha256(), rev_suffix))
            }
            (Some(_), Some(_)) => ("outdated", "run `ob sync`".to_string()),
            (Some(_), None) => ("pending", "unlocked".to_string()),
            (None, _) => ("invalid spec", "check ob.toml".to_string()),
        };

        println!("{branch} {alias} ({raw_spec}) [{status}] {hash_info}");
    }
}

fn build_shell_command(script_cmd: &str, extra_args: &[String]) -> String {
    if extra_args.is_empty() {
        return script_cmd.to_string();
    }

    let quoted: Vec<String> = extra_args.iter().map(|arg| shell_escape(arg)).collect();
    format!("{script_cmd} {}", quoted.join(" "))
}

#[cfg(unix)]
fn shell_escape(arg: &str) -> String {
    if arg.is_empty() {
        return "''".to_string();
    }
    if arg.bytes().all(|b| {
        b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/' | b':' | b'=' | b'@')
    }) {
        return arg.to_string();
    }
    format!("'{}'", arg.replace('\'', "'\\''"))
}

#[cfg(windows)]
fn shell_escape(arg: &str) -> String {
    if arg.is_empty() {
        return "\"\"".to_string();
    }
    if arg.contains([' ', '\t', '"']) {
        format!("\"{}\"", arg.replace('"', "\\\""))
    } else {
        arg.to_string()
    }
}
