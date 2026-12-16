//! The compatibility contract: the frozen surface and `UPGRADE.md` change together.
//!
//! `tests/snapshots/surface.txt` is the surface frozen at 1.0. `UPGRADE.md` carries a checksum of it
//! (`<!-- surface-hash: ... -->`). Changing the surface without touching `UPGRADE.md` fails here, so
//! a change is either documented for users or deliberately declared to need no migration.
//!
//! After `UPDATE_SURFACE=1 cargo test --test surface`, write the `UPGRADE.md` section (or decide none
//! is needed) and put the new checksum, which this test prints, on that line.

use std::fs;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// FNV-1a 64 bit: small, stable and dependency free (this is a change detector, not security).
fn fnv1a(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

#[test]
fn upgrade_guide_records_the_current_surface() {
    let surface =
        fs::read_to_string(root().join("tests/snapshots/surface.txt")).expect("surface.txt");
    let want = fnv1a(surface.replace("\r\n", "\n").as_bytes());
    let guide = fs::read_to_string(root().join("UPGRADE.md")).expect("UPGRADE.md");
    let have = guide
        .lines()
        .find_map(|l| {
            l.trim()
                .strip_prefix("<!-- surface-hash:")?
                .strip_suffix("-->")
        })
        .map(str::trim)
        .expect("UPGRADE.md must contain a `<!-- surface-hash: ... -->` line");
    assert_eq!(
        have, want,
        "the surface changed and UPGRADE.md did not follow.\n\
         Write the UPGRADE.md section that describes the change (or decide none is needed), \
         then set the line to `<!-- surface-hash: {want} -->`."
    );
}

#[test]
fn upgrade_guide_has_a_section_for_every_minor_from_0_5() {
    let guide = fs::read_to_string(root().join("UPGRADE.md")).expect("UPGRADE.md");
    for minor in 5..=9 {
        let heading = format!("## 0.{minor}.0");
        let any_patch = (0..=40).any(|p| guide.contains(&format!("## 0.{minor}.{p}\n")));
        assert!(
            any_patch || guide.contains(&heading),
            "UPGRADE.md has no section for any 0.{minor}.x release"
        );
    }
}
