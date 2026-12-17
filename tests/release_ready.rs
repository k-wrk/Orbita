//! The version in `Cargo.toml` has everything a release needs: a blog post (in the index and the nav),
//! a CHANGELOG section and its compare link, the README badge and the docs badge.
//!
//! Bump the version with `scripts/release.sh X.Y.Z`, which writes the pieces this test looks for.

use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(root().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

#[test]
fn the_current_version_has_all_its_release_pieces() {
    let v = env!("CARGO_PKG_VERSION");
    let mut missing: Vec<String> = Vec::new();
    let mut need = |ok: bool, what: String| {
        if !ok {
            missing.push(what);
        }
    };

    need(
        root().join(format!("docs/blog/v{v}.md")).is_file(),
        format!("docs/blog/v{v}.md (the blog post)"),
    );
    need(
        read("docs/blog/index.md").contains(&format!("(v{v}.md)")),
        format!("docs/blog/index.md links v{v}.md"),
    );
    need(
        read("zensical.toml").contains(&format!("blog/v{v}.md")),
        format!("zensical.toml nav entry for blog/v{v}.md"),
    );
    let changelog = read("CHANGELOG.md");
    need(
        changelog.contains(&format!("## [{v}] - ")),
        format!("CHANGELOG.md section `## [{v}] - date`"),
    );
    need(
        changelog.contains(&format!(
            "\n[{v}]: https://github.com/k-wrk/Orbita/compare/"
        )),
        format!("CHANGELOG.md compare link `[{v}]: ...`"),
    );
    need(
        changelog.contains(&format!(
            "[Unreleased]: https://github.com/k-wrk/Orbita/compare/v{v}...HEAD"
        )),
        format!("CHANGELOG.md `[Unreleased]` compares from v{v}"),
    );
    let readme = read("README.md");
    need(
        readme.contains(&format!("releases/tag/v{v}\""))
            && readme.contains(&format!("version-v{v}-")),
        format!("README.md version badge for v{v}"),
    );
    need(
        readme.contains(&format!("| **{v}** |")),
        format!("README.md table row for {v}"),
    );
    need(
        read("docs/index.md").contains(&format!("v{v} • ")),
        format!("docs/index.md badge for v{v}"),
    );

    need(
        !read(&format!("docs/blog/v{v}.md")).contains("TODO"),
        format!("docs/blog/v{v}.md still has TODO (write the post)"),
    );

    assert!(
        missing.is_empty(),
        "version {v} is not ready to release; missing:\n  - {}\n(`scripts/release.sh {v}` writes most of them)",
        missing.join("\n  - ")
    );
}
