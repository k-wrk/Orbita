//! Layout guard: no Rust source file may grow past the size budget.
//!
//! `EXCEPTIONS` only ever shrinks: when a file is split, delete its entry. See
//! `REFACTOR_PLAN.md` and `docs/architecture.md`.

use std::path::Path;

const LIMIT: usize = 1000;

/// File -> temporary allowed size. (`error_fmt.rs` is dominated by one HTML/CSS template.)
const EXCEPTIONS: &[(&str, usize)] = &[("src/error_fmt.rs", 1100)];

fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn no_source_file_exceeds_the_size_budget() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    walk(&root.join("src"), &mut files);
    let mut offenders = Vec::new();
    for f in files {
        let rel = f
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let lines = std::fs::read_to_string(&f).unwrap().lines().count();
        let allowed = EXCEPTIONS
            .iter()
            .find(|(p, _)| *p == rel)
            .map_or(LIMIT, |(_, n)| *n);
        if lines > allowed {
            offenders.push(format!("{rel}: {lines} lines (limit {allowed})"));
        }
    }
    assert!(
        offenders.is_empty(),
        "split these files instead of growing them:\n{}",
        offenders.join("\n")
    );
}

#[test]
fn exceptions_are_still_needed() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (p, _) in EXCEPTIONS {
        let lines = std::fs::read_to_string(root.join(p))
            .unwrap()
            .lines()
            .count();
        assert!(
            lines > LIMIT,
            "{p} is now under {LIMIT} lines: remove it from EXCEPTIONS"
        );
    }
}
