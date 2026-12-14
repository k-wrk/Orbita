//! Wires the routes of a new resource into the entry file, when the file looks like the scaffold's.

use std::fs;
use std::path::Path;

use anyhow::Result;

/// Adds `require("./apps/<name>/routes")(app)` where the application is built: before
/// `return app` in `src/app.tyl` (the scaffold's `create_app`), or before `http.serve(` in
/// `src/main.tyl` for a project that builds the app there. Returns the file that changed, or `None`
/// when the line was already there or no file has the shape the scaffold writes: the caller then
/// prints the line for the user to place.
pub fn register_routes(project: &Path, name: &str) -> Result<Option<String>> {
    let line = format!("require(\"./apps/{name}/routes\")(app)");
    let mut changed = None;
    for rel in ["src/app.tyl", "src/app.lua", "src/main.tyl", "src/main.lua"] {
        let Ok(text) = fs::read_to_string(project.join(rel)) else {
            continue;
        };
        if text.contains(&format!("apps/{name}/routes")) {
            // Already wired, in this file or where the app is built.
            return Ok(None);
        }
        if changed.is_some() || !text.contains("local app =") {
            continue;
        }
        let Some(out) = insert_line(&text, &line, rel.contains("app.")) else {
            continue;
        };
        fs::write(project.join(rel), out)?;
        changed = Some(rel.to_string());
    }
    Ok(changed)
}

/// `text` with `line` placed before the `return app` of `create_app` (`in_factory`) or before the
/// `http.serve(` call; `None` when that anchor is not there.
fn insert_line(text: &str, line: &str, in_factory: bool) -> Option<String> {
    let (at, indent) = if in_factory {
        // The last `return app` of the file, with the indentation it has.
        let mut found = None;
        let mut offset = 0;
        for l in text.split_inclusive('\n') {
            if l.trim() == "return app" {
                found = Some((offset, &l[..l.len() - l.trim_start().len()]));
            }
            offset += l.len();
        }
        found?
    } else {
        let at = text.find("http.serve(")?;
        (text[..at].rfind('\n').map_or(0, |i| i + 1), "")
    };
    let mut out = String::with_capacity(text.len() + line.len() + 8);
    out.push_str(&text[..at]);
    out.push_str(indent);
    out.push_str(line);
    out.push('\n');
    out.push_str(&text[at..]);
    Some(out)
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

    fn project_with_app(app: &str, main: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ob-register-app-{}-{}",
            std::process::id(),
            app.len() + main.len()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/app.tyl"), app).unwrap();
        fs::write(dir.join("src/main.tyl"), main).unwrap();
        dir
    }

    #[test]
    fn the_line_goes_into_create_app_when_the_app_lives_in_its_own_file() {
        let app = "local function create_app()\n    local app = router.new()\n\n    return app\nend\n\nreturn create_app\n";
        let main = "local create_app = require(\"./app\")\nhttp.serve(create_app():handler())\n";
        let dir = project_with_app(app, main);
        assert_eq!(
            register_routes(&dir, "task").unwrap().as_deref(),
            Some("src/app.tyl")
        );
        let text = fs::read_to_string(dir.join("src/app.tyl")).unwrap();
        assert!(
            text.contains("    require(\"./apps/task/routes\")(app)\n    return app\n"),
            "{text}"
        );
        // main.tyl is untouched, and a second run changes nothing.
        assert_eq!(fs::read_to_string(dir.join("src/main.tyl")).unwrap(), main);
        assert_eq!(register_routes(&dir, "task").unwrap(), None);
        assert_eq!(fs::read_to_string(dir.join("src/app.tyl")).unwrap(), text);
    }

    #[test]
    fn an_app_file_without_return_app_is_left_alone() {
        let dir = project_with_app(
            "local app = router.new()\nreturn function() return app end\n",
            "http.serve(x)\n",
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
