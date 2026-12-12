//! Bundles the Markdown guides under `docs/` into the binary (`ob docs`, `ob search`).
//! The blog is left out: it is release news, not reference.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == "blog") {
                continue;
            }
            collect(&p, out);
        } else if p.extension().is_some_and(|x| x == "md") {
            out.push(p);
        }
    }
}

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("docs");
    println!("cargo:rerun-if-changed=docs");
    println!("cargo:rerun-if-changed=build.rs");
    let mut files = Vec::new();
    collect(&root, &mut files);
    files.sort();
    let mut src = String::from("pub const GUIDES: &[(&str, &str)] = &[\n");
    for f in &files {
        let rel = f.strip_prefix(&root).unwrap().with_extension("");
        let slug = rel.to_string_lossy().replace('\\', "/");
        writeln!(
            src,
            "    ({slug:?}, include_str!({:?})),",
            f.to_string_lossy()
        )
        .unwrap();
    }
    src.push_str("];\n");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("guides.rs");
    std::fs::write(out, src).unwrap();
}
