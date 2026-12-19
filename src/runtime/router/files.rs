use super::*;

pub(super) fn is_route_file(path: &str) -> bool {
    (path.ends_with(".luax")
        || path.ends_with(".tylx")
        || path.ends_with(".tyl")
        || path.ends_with(".lua")
        || path.ends_with(".html")
        || path.ends_with(".css"))
        && !path.ends_with("_test.tyl")
        && !path.ends_with("_test.lua")
        && !path.ends_with(".test.tyl")
        && !path.ends_with(".test.lua")
}

pub(super) fn strip_route_ext(name: &str) -> &str {
    for ext in [".luax", ".tylx", ".tyl", ".lua", ".html", ".css"] {
        if let Some(s) = name.strip_suffix(ext) {
            return s;
        }
    }
    name
}

pub(super) fn file_rel_path_to_route(prefix: &str, rel_path: &str) -> String {
    let p = Path::new(rel_path);
    let mut parts: Vec<String> = Vec::new();
    if !prefix.is_empty() {
        for seg in prefix.split('/').filter(|s| !s.is_empty()) {
            parts.push(seg.to_string());
        }
    }
    if let Some(parent) = p.parent() {
        for comp in parent.components() {
            let s = comp.as_os_str().to_string_lossy();
            if !s.is_empty() && s != "." {
                parts.push(s.to_string());
            }
        }
    }
    if let Some(file_name) = p.file_name().and_then(|f| f.to_str()) {
        let stem = strip_route_ext(file_name);
        if stem != "index" {
            parts.push(stem.to_string());
        }
    }

    if parts.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", parts.join("/"))
    }
}

pub(super) fn collect_route_files(
    ctx: &RuntimeContext,
    norm_dir: &str,
) -> LuaResult<Vec<(String, String)>> {
    let mut results: Vec<(String, String)> = Vec::new();

    // A) Embedded bundle
    if let Some(ref embedded) = ctx.embedded_files {
        let dir_prefix = format!("{norm_dir}/");
        for key in embedded.keys() {
            if let Some(rel) = key.strip_prefix(&dir_prefix)
                && is_route_file(rel)
            {
                results.push((rel.to_string(), key.clone()));
            }
        }
        if !results.is_empty() {
            results.sort_by(|a, b| a.0.cmp(&b.0));
            return Ok(results);
        }
    }

    // B) Filesystem
    let base_dir = ctx.project_dir.join(norm_dir);
    if !base_dir.is_dir() {
        return Err(mlua::Error::RuntimeError(format!(
            "ob:router mount directory '{}' not found",
            base_dir.display()
        )));
    }
    walk_route_dir(&base_dir, &base_dir, norm_dir, &mut results)?;
    results.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(results)
}

pub(super) fn walk_route_dir(
    root: &Path,
    dir: &Path,
    norm_dir: &str,
    out: &mut Vec<(String, String)>,
) -> LuaResult<()> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| mlua::Error::RuntimeError(format!("read_dir '{}': {e}", dir.display())))?;
    for entry in entries.flatten() {
        let path: PathBuf = entry.path();
        if path.is_dir() {
            walk_route_dir(root, &path, norm_dir, out)?;
        } else if path.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if is_route_file(&rel_str) {
                let module_key = format!("{norm_dir}/{rel_str}");
                out.push((rel_str, module_key));
            }
        }
    }
    Ok(())
}

pub(super) fn read_module_code(ctx: &RuntimeContext, module_key: &str) -> LuaResult<String> {
    if let Some(ref embedded) = ctx.embedded_files
        && let Some(bytes) = embedded.get(module_key)
    {
        return Ok(String::from_utf8_lossy(bytes).to_string());
    }
    let full = ctx.project_dir.join(module_key);
    std::fs::read_to_string(&full)
        .map_err(|e| mlua::Error::RuntimeError(format!("failed to read route '{module_key}': {e}")))
}

impl OrbRouter {
    pub(super) fn mount_directory(&self, prefix: &str, dir: &str) -> LuaResult<()> {
        let mut st = self
            .state
            .write()
            .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;

        let norm_dir = dir
            .trim_start_matches("./")
            .trim_end_matches('/')
            .replace('\\', "/");
        let files = collect_route_files(&st.ctx, &norm_dir)?;

        // Groups paired files by the base path without extension (e.g. index.tyl + index.html + index.css)
        let mut grouped: HashMap<String, PairedRoute> = HashMap::new();
        let mut ordered_bases: Vec<String> = Vec::new();

        for (rel_path, full_key) in files {
            let rel_dir = Path::new(&rel_path)
                .parent()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let file_name = Path::new(&rel_path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            let stem = strip_route_ext(file_name);
            let base_key = if rel_dir.is_empty() {
                stem.to_string()
            } else {
                format!("{rel_dir}/{stem}")
            };

            if !grouped.contains_key(&base_key) {
                ordered_bases.push(base_key.clone());
            }
            let entry = grouped.entry(base_key).or_default();
            if rel_path.ends_with(".html") {
                entry.template_key = Some(full_key);
            } else if rel_path.ends_with(".css") {
                entry.style_key = Some(full_key);
            } else {
                entry.script_key = Some(full_key);
            }
        }

        let mut layouts_by_rel_dir: HashMap<String, PairedRoute> = HashMap::new();
        let mut error_by_rel_dir: HashMap<String, PairedRoute> = HashMap::new();
        let mut page_routes: Vec<(String, PairedRoute)> = Vec::new();

        for base_key in ordered_bases {
            let Some(paired) = grouped.remove(&base_key) else {
                continue;
            };
            // Ignores stray .css files with no matching .html or .tyl
            if paired.script_key.is_none() && paired.template_key.is_none() {
                continue;
            }

            let file_stem = Path::new(&base_key)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            let rel_dir = Path::new(&base_key)
                .parent()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();

            match file_stem {
                "_layout" => {
                    layouts_by_rel_dir.insert(rel_dir, paired);
                }
                "_404" => {
                    if rel_dir.is_empty() || st.not_found_file.is_none() {
                        st.not_found_file = Some(paired);
                    }
                }
                "_error" => {
                    error_by_rel_dir.insert(rel_dir.clone(), paired.clone());
                    if rel_dir.is_empty() || st.error_file.is_none() {
                        st.error_file = Some(paired);
                    }
                }
                _ => {
                    page_routes.push((base_key, paired));
                }
            }
        }

        let norm_prefix = prefix.trim().trim_matches('/');

        for (base_key, paired) in page_routes {
            let route_url = file_rel_path_to_route(norm_prefix, &base_key);
            let rel_dir = Path::new(&base_key)
                .parent()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();

            let mut layouts = Vec::new();
            let mut ancestors = vec![String::new()];
            if !rel_dir.is_empty() {
                let mut acc = String::new();
                for part in rel_dir.split('/') {
                    if !acc.is_empty() {
                        acc.push('/');
                    }
                    acc.push_str(part);
                    ancestors.push(acc.clone());
                }
            }
            let mut nearest_error: Option<PairedRoute> = None;
            for anc in &ancestors {
                if let Some(l) = layouts_by_rel_dir.get(anc) {
                    layouts.push(l.clone());
                }
                if let Some(e) = error_by_rel_dir.get(anc) {
                    nearest_error = Some(e.clone());
                }
            }

            st.routes.push(RouteEntry {
                method: None,
                pattern: RoutePattern::parse(&route_url),
                handler: RouteHandler::File {
                    route: paired,
                    layouts,
                    error_page: nearest_error,
                },
            });
        }

        Self::sort_routes(&mut st);
        Ok(())
    }

    pub(super) fn load_module(&self, lua: &Lua, module_key: &str) -> LuaResult<Value> {
        {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            if let Some(key) = st.module_cache.get(module_key) {
                return lua.registry_value::<Value>(key);
            }
        }

        let ctx = {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            st.ctx.clone()
        };

        let raw_code = read_module_code(&ctx, module_key)?;
        let prepared = prepare_source(&raw_code, module_key)
            .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;

        // Under `ob test --coverage` the route files are measured too, like any other module.
        let tracker = lua
            .app_data_ref::<crate::runtime::CoverageTracker>()
            .map(|t| t.clone());
        let val: Value = if let Some(tracker) = tracker {
            let func = lua
                .load(&prepared)
                .set_name(format!("@{module_key}"))
                .into_function()?;
            if let Ok(key) = lua.create_registry_value(func.clone()) {
                tracker
                    .0
                    .lock()
                    .unwrap()
                    .push((module_key.to_string(), key));
            }
            func.call::<Value>(())?
        } else {
            lua.load(&prepared)
                .set_name(format!("@{module_key}"))
                .eval()?
        };

        let reg_key = lua.create_registry_value(val.clone())?;
        let mut st = self
            .state
            .write()
            .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
        st.module_cache.insert(module_key.to_string(), reg_key);
        Ok(val)
    }
}
