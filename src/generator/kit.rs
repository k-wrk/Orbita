use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum KitKind {
    Web,
    Api,
}

/// Domain skills for AI coding agents; each one points at `ob docs`.
pub(super) const AGENT_SKILLS: &[(&str, &str)] = &[
    (
        "writing-orbita-apps",
        include_str!("../../templates/project_kit/skills/writing-orbita-apps/SKILL.md"),
    ),
    (
        "writing-orbita-db",
        include_str!("../../templates/project_kit/skills/writing-orbita-db/SKILL.md"),
    ),
    (
        "building-orbita-ui",
        include_str!("../../templates/project_kit/skills/building-orbita-ui/SKILL.md"),
    ),
    (
        "testing-orbita",
        include_str!("../../templates/project_kit/skills/testing-orbita/SKILL.md"),
    ),
    (
        "deploying-orbita",
        include_str!("../../templates/project_kit/skills/deploying-orbita/SKILL.md"),
    ),
];

/// Replaces the `__NAME__` / `__DB__` placeholders of a kit template.
fn fill(template: &str, name: &str, db: &str) -> String {
    template.replace("__NAME__", name).replace("__DB__", db)
}

/// A PostgreSQL-safe database name: lowercase letters, digits and `_`.
pub(super) fn db_name(pkg_name: &str) -> String {
    let s: String = pkg_name
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if s.is_empty() || s.starts_with(|c: char| c.is_ascii_digit()) {
        format!("app_{s}")
    } else {
        s
    }
}

/// A Docker-safe container / volume name.
fn docker_name(pkg_name: &str) -> String {
    let s: String = pkg_name
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches(|c| c == '-' || c == '_');
    if s.is_empty() {
        "app".to_string()
    } else {
        s.to_string()
    }
}

/// The project kit shared by `--web` and `--api`: `justfile`, `infra/dev.sh`, a README, the `dev`
/// profile and the first architecture decision record.
pub(super) fn write_project_kit(
    project_dir: &Path,
    pkg_name: &str,
    kind: KitKind,
    created: &mut Vec<PathBuf>,
) -> Result<()> {
    let docker = docker_name(pkg_name);
    let db = db_name(pkg_name);
    let readme = match kind {
        KitKind::Web => include_str!("../../templates/project_kit/README_web.md"),
        KitKind::Api => include_str!("../../templates/project_kit/README_api.md"),
    };
    write_if_missing(
        &project_dir.join("README.md"),
        &fill(readme, pkg_name, &db),
        created,
    )?;
    write_if_missing(
        &project_dir.join("justfile"),
        &fill(
            include_str!("../../templates/project_kit/justfile"),
            &docker,
            &db,
        ),
        created,
    )?;
    write_if_missing(
        &project_dir.join("docker-compose.yml"),
        &fill(
            include_str!("../../templates/project_kit/docker-compose.yml"),
            &docker,
            &db,
        ),
        created,
    )?;
    let dev_sh = project_dir.join("infra/dev.sh");
    write_if_missing(
        &dev_sh,
        &fill(
            include_str!("../../templates/project_kit/infra/dev.sh"),
            &docker,
            &db,
        ),
        created,
    )?;
    make_executable(&dev_sh)?;
    write_if_missing(
        &project_dir.join("config.dev.toml"),
        include_str!("../../templates/project_kit/config.dev.toml"),
        created,
    )?;
    for (name, body) in AGENT_SKILLS {
        write_if_missing(
            &project_dir.join(format!(".agents/skills/{name}/SKILL.md")),
            &crate::agent_skills::stamped(body),
            created,
        )?;
    }
    write_if_missing(
        &project_dir.join("src/jobs.tyl"),
        include_str!("../../templates/project_kit/src/jobs.tyl"),
        created,
    )?;
    write_if_missing(
        &project_dir.join("src/worker.tyl"),
        include_str!("../../templates/project_kit/src/worker.tyl"),
        created,
    )?;
    write_if_missing(
        &project_dir.join("docs/decisions.md"),
        include_str!("../../templates/project_kit/docs/decisions.md"),
        created,
    )?;
    Ok(())
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if path.is_file() {
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))
            .with_context(|| format!("failed to make '{}' executable", path.display()))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_made_safe_for_postgres_and_docker() {
        assert_eq!(db_name("My-App.v2"), "my_app_v2");
        assert_eq!(db_name("9lives"), "app_9lives");
        assert_eq!(db_name(""), "app_");
        assert_eq!(docker_name("My App/Pro"), "my-app-pro");
        assert_eq!(docker_name("!!"), "app");
    }

    #[test]
    fn every_skill_has_frontmatter_and_points_at_the_docs() {
        for (name, body) in AGENT_SKILLS {
            assert!(body.starts_with("---\nname: "), "{name}: frontmatter");
            assert!(
                body.contains(&format!("name: {name}\n")),
                "{name}: name mismatch"
            );
            assert!(body.contains("description: "), "{name}: description");
            assert!(
                body.contains("ob docs") || body.contains("k-wrk.github.io"),
                "{name}: no pointer to the docs"
            );
        }
    }

    #[test]
    fn placeholders_are_all_replaced() {
        for t in [
            include_str!("../../templates/project_kit/justfile"),
            include_str!("../../templates/project_kit/infra/dev.sh"),
            include_str!("../../templates/project_kit/docker-compose.yml"),
            include_str!("../../templates/project_kit/README_web.md"),
            include_str!("../../templates/project_kit/README_api.md"),
        ] {
            let out = fill(t, "demo", "demo_db");
            assert!(!out.contains("__NAME__") && !out.contains("__DB__"));
        }
    }
}
