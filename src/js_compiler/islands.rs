use super::*;

/// Automatically scans `src/**/islands/*.{luax,tylx,tyl}` and compiles each file
/// to `public/islands/<stem>.js`. Returns the number of compiled island files.
pub fn compile_project_islands(project_dir: &std::path::Path) -> Result<usize> {
    let src_dir = project_dir.join("src");
    if !src_dir.is_dir() {
        return Ok(0);
    }
    let mut files = Vec::new();
    collect_island_files(&src_dir, &mut files);
    if files.is_empty() {
        return Ok(0);
    }
    let out_dir = project_dir.join("public/islands");
    std::fs::create_dir_all(&out_dir)?;
    let mut compiled = 0usize;
    for path in files {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let src = std::fs::read_to_string(&path)?;
        let fname = path.to_string_lossy();
        let js = compile_to_js(&src, &fname)?;
        let out_path = out_dir.join(format!("{stem}.js"));
        let needs_write = std::fs::read_to_string(&out_path)
            .map(|existing| existing != js)
            .unwrap_or(true);
        if needs_write {
            std::fs::write(&out_path, js)?;
        }
        compiled += 1;
    }
    Ok(compiled)
}

pub(super) fn collect_island_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_island_files(&p, out);
        } else if p.is_file()
            && p.parent()
                .and_then(|d| d.file_name())
                .and_then(|n| n.to_str())
                == Some("islands")
            && let Some(ext) = p.extension().and_then(|e| e.to_str())
            && matches!(ext, "luax" | "tylx" | "tyl")
        {
            out.push(p);
        }
    }
}
