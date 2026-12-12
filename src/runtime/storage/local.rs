use super::*;

pub(super) fn safe_join(root: &Path, key: &str) -> Result<PathBuf, String> {
    let clean = key.trim_start_matches('/');
    let rel = Path::new(clean);
    let mut out = root.to_path_buf();
    for comp in rel.components() {
        match comp {
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("ob:storage invalid path traversal in '{key}'"));
            }
        }
    }
    // L-09: a symlink planted inside the root must not lead outside it. Resolve the
    // deepest existing ancestor and require it to stay under the canonical root.
    if let Ok(canon_root) = root.canonicalize() {
        let mut probe = out.as_path();
        loop {
            if let Ok(real) = probe.canonicalize() {
                if !real.starts_with(&canon_root) {
                    return Err(format!("ob:storage path '{key}' escapes the storage root"));
                }
                break;
            }
            match probe.parent() {
                Some(p) => probe = p,
                None => break,
            }
        }
    }
    Ok(out)
}
