//! Wires the routes of a new resource into the entry file, when the file looks like the scaffold's.

use std::fs;
use std::path::Path;

use anyhow::Result;

/// Adds `require("./apps/<name>/routes")(app)` before `http.serve(` in `src/main.tyl` (or
/// `main.lua`). Returns the file that changed, or `None` when it was already there or the file is
/// not the shape the scaffold writes (no `local app =` or no `http.serve(`): the caller then prints
/// the line for the user to place.
pub fn register_routes(project: &Path, name: &str) -> Result<Option<String>> {
    for rel in ["src/main.tyl", "src/main.lua"] {
        let path = project.join(rel);
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let line = format!("require(\"./apps/{name}/routes\")(app)");
        if text.contains(&line) || text.contains(&format!("apps/{name}/routes")) {
            return Ok(None);
        }
        if !text.contains("local app =") {
            return Ok(None);
        }
        let Some(at) = text.find("http.serve(") else {
            return Ok(None);
        };
        // Insert at the start of the line that holds `http.serve(`.
        let at = text[..at].rfind('\n').map_or(0, |i| i + 1);
        let mut out = String::with_capacity(text.len() + line.len() + 1);
        out.push_str(&text[..at]);
        out.push_str(&line);
        out.push('\n');
        out.push_str(&text[at..]);
        fs::write(&path, out)?;
        return Ok(Some(rel.to_string()));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(main: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ob-register-{}-{}", std::process::id(), main.len()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/main.tyl"), main).unwrap();
        dir
    }

    #[test]
    fn the_line_goes_before_the_server_starts_and_only_once() {
        let dir = project("local app = router.new()\n    :use(x)\n\nhttp.serve(app:handler())\n");
        assert_eq!(
            register_routes(&dir, "task").unwrap().as_deref(),
            Some("src/main.tyl")
        );
        let text = fs::read_to_string(dir.join("src/main.tyl")).unwrap();
        assert!(
            text.ends_with("require(\"./apps/task/routes\")(app)\nhttp.serve(app:handler())\n"),
            "{text}"
        );
        assert_eq!(register_routes(&dir, "task").unwrap(), None);
    }

    #[test]
    fn an_unknown_shape_is_left_alone() {
        let dir = project("return function() end\n");
        assert_eq!(register_routes(&dir, "task").unwrap(), None);
        assert_eq!(
            fs::read_to_string(dir.join("src/main.tyl")).unwrap(),
            "return function() end\n"
        );
    }
}
