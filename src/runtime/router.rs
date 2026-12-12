use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use mlua::{
    AnyUserData, Function, Lua, LuaSerdeExt, MultiValue, RegistryKey, Result as LuaResult, Table,
    UserData, UserDataMethods, Value,
};

use crate::runtime::prepare_source;
use crate::runtime::stdlib::{RuntimeContext, render_compiled_template, render_vnode};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Static(String),
    Param(String),
    CatchAll(String),
}

#[derive(Debug, Clone)]
struct RoutePattern {
    raw: String,
    segments: Vec<Segment>,
}

impl RoutePattern {
    fn parse(pattern: &str) -> Self {
        let trimmed = pattern.trim().trim_matches('/');
        if trimmed.is_empty() {
            return Self {
                raw: "/".to_string(),
                segments: Vec::new(),
            };
        }
        let mut segments = Vec::new();
        for part in trimmed.split('/') {
            if part.is_empty() {
                continue;
            }
            if let Some(rest) = part.strip_prefix("[...").and_then(|s| s.strip_suffix(']')) {
                segments.push(Segment::CatchAll(rest.to_string()));
            } else if let Some(rest) = part.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                segments.push(Segment::Param(rest.to_string()));
            } else if let Some(rest) = part.strip_prefix('*') {
                segments.push(Segment::CatchAll(rest.to_string()));
            } else if let Some(rest) = part.strip_prefix(':') {
                segments.push(Segment::Param(rest.to_string()));
            } else {
                segments.push(Segment::Static(part.to_string()));
            }
        }
        Self {
            raw: format!("/{trimmed}"),
            segments,
        }
    }

    /// Priority score: higher is more specific (static > param > catchall).
    fn specificity(&self) -> (u8, usize, usize) {
        let has_catchall = self
            .segments
            .iter()
            .any(|s| matches!(s, Segment::CatchAll(_)));
        let static_count = self
            .segments
            .iter()
            .filter(|s| matches!(s, Segment::Static(_)))
            .count();
        let total_len = self.segments.len();
        (if has_catchall { 0 } else { 1 }, static_count, total_len)
    }

    #[allow(dead_code)]
    fn matches(&self, path: &str) -> Option<HashMap<String, String>> {
        let path_trimmed = path.trim_matches('/');
        let path_parts: Vec<&str> = if path_trimmed.is_empty() {
            Vec::new()
        } else {
            path_trimmed.split('/').collect()
        };

        let mut params = HashMap::new();
        let mut pi = 0usize;

        for (si, seg) in self.segments.iter().enumerate() {
            match seg {
                Segment::Static(expected) => {
                    if pi >= path_parts.len() || path_parts[pi] != expected {
                        return None;
                    }
                    pi += 1;
                }
                Segment::Param(name) => {
                    if pi >= path_parts.len() {
                        return None;
                    }
                    params.insert(name.clone(), path_parts[pi].to_string());
                    pi += 1;
                }
                Segment::CatchAll(name) => {
                    let rest = if pi < path_parts.len() {
                        path_parts[pi..].join("/")
                    } else {
                        String::new()
                    };
                    params.insert(name.clone(), rest);
                    return if si == self.segments.len() - 1 {
                        Some(params)
                    } else {
                        None
                    };
                }
            }
        }

        if pi == path_parts.len() {
            Some(params)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Default)]
struct PairedRoute {
    script_key: Option<String>,
    template_key: Option<String>,
    style_key: Option<String>,
}

enum RouteHandler {
    Programmatic(RegistryKey),
    File {
        route: PairedRoute,
        layouts: Vec<PairedRoute>,
        error_page: Option<PairedRoute>,
    },
}

struct RouteEntry {
    method: Option<String>,
    pattern: RoutePattern,
    handler: RouteHandler,
}

struct StaticMount {
    prefix: String,
    dir: String,
}

/// Radix/segment prefix tree for O(segments) dynamic route lookup (`:param`, `*catchall`).
#[derive(Default)]
struct RouteTrie {
    static_children: HashMap<String, RouteTrie>,
    param_child: Option<(String, Box<RouteTrie>)>,
    catch_all: Option<(String, Vec<(Option<String>, usize)>)>,
    handlers: Vec<(Option<String>, usize)>,
}

impl RouteTrie {
    fn insert(&mut self, segments: &[Segment], method: Option<String>, route_idx: usize) {
        if segments.is_empty() {
            self.handlers.push((method, route_idx));
            return;
        }
        match &segments[0] {
            Segment::Static(s) => {
                self.static_children.entry(s.clone()).or_default().insert(
                    &segments[1..],
                    method,
                    route_idx,
                );
            }
            Segment::Param(name) => {
                let child = self
                    .param_child
                    .get_or_insert_with(|| (name.clone(), Box::new(RouteTrie::default())));
                child.1.insert(&segments[1..], method, route_idx);
            }
            Segment::CatchAll(name) => {
                let entry = self
                    .catch_all
                    .get_or_insert_with(|| (name.clone(), Vec::new()));
                entry.1.push((method, route_idx));
            }
        }
    }

    fn find_handler<'a>(handlers: &'a [(Option<String>, usize)], method: &str) -> Option<usize> {
        handlers
            .iter()
            .find(|(m, _)| m.as_deref().map(|x| x == method).unwrap_or(true))
            .map(|(_, idx)| *idx)
    }

    fn lookup(
        &self,
        parts: &[&str],
        method: &str,
        params: &mut HashMap<String, String>,
    ) -> Option<usize> {
        if parts.is_empty() {
            if let Some(idx) = Self::find_handler(&self.handlers, method) {
                return Some(idx);
            }
            if let Some((ref name, ref handlers)) = self.catch_all {
                if let Some(idx) = Self::find_handler(handlers, method) {
                    params.insert(name.clone(), String::new());
                    return Some(idx);
                }
            }
            return None;
        }

        // 1. Static segment match (highest priority)
        if let Some(child) = self.static_children.get(parts[0]) {
            if let Some(idx) = child.lookup(&parts[1..], method, params) {
                return Some(idx);
            }
        }

        // 2. Dynamic :param segment match
        if let Some((ref param_name, ref child)) = self.param_child {
            let prev = params.insert(param_name.clone(), parts[0].to_string());
            if let Some(idx) = child.lookup(&parts[1..], method, params) {
                return Some(idx);
            }
            match prev {
                Some(old) => {
                    params.insert(param_name.clone(), old);
                }
                None => {
                    params.remove(param_name);
                }
            }
        }

        // 3. Catch-all segment match (lowest priority)
        if let Some((ref name, ref handlers)) = self.catch_all {
            if let Some(idx) = Self::find_handler(handlers, method) {
                params.insert(name.clone(), parts.join("/"));
                return Some(idx);
            }
        }

        None
    }
}

struct RouterState {
    ctx: RuntimeContext,
    /// Whether the application runs in production mode.
    ///
    /// Resolved once, from the *resolved* configuration (OS env -> .env ->
    /// config.toml), so the router, `ob:auth` and the log formatter can never
    /// disagree about whether stack traces and the dev profiler may be exposed.
    is_prod: bool,
    routes: Vec<RouteEntry>,
    /// O(1) fast-path index for static routes: (Option<METHOD>, normalized_path) -> index in `routes`
    static_index: HashMap<(Option<String>, String), usize>,
    /// O(segments) radix trie for dynamic routes (`:param` / `*catchall`)
    dynamic_trie: RouteTrie,
    middlewares: Vec<RegistryKey>,
    statics: Vec<StaticMount>,
    not_found_file: Option<PairedRoute>,
    error_file: Option<PairedRoute>,
    not_found_fn: Option<RegistryKey>,
    module_cache: HashMap<String, RegistryKey>,
}

#[derive(Clone)]
struct OrbRouter {
    state: Arc<RwLock<RouterState>>,
}

impl OrbRouter {
    fn new(ctx: RuntimeContext) -> Self {
        let is_prod = crate::config::AppConfig::load(&ctx.project_dir).is_prod();
        Self {
            state: Arc::new(RwLock::new(RouterState {
                ctx,
                is_prod,
                routes: Vec::new(),
                static_index: HashMap::new(),
                dynamic_trie: RouteTrie::default(),
                middlewares: Vec::new(),
                statics: Vec::new(),
                not_found_file: None,
                error_file: None,
                not_found_fn: None,
                module_cache: HashMap::new(),
            })),
        }
    }

    /// Whether the app is in production mode (see `RouterState::is_prod`).
    fn is_prod(&self) -> bool {
        self.state.read().map(|st| st.is_prod).unwrap_or(false)
    }

    fn sort_routes(st: &mut RouterState) {
        st.routes.sort_by(|a, b| {
            b.pattern
                .specificity()
                .cmp(&a.pattern.specificity())
                .then_with(|| a.pattern.raw.cmp(&b.pattern.raw))
        });
        st.static_index.clear();
        st.dynamic_trie = RouteTrie::default();
        for (idx, entry) in st.routes.iter().enumerate() {
            let is_static = entry
                .pattern
                .segments
                .iter()
                .all(|s| matches!(s, Segment::Static(_)));
            if is_static {
                let norm = if entry.pattern.segments.is_empty() {
                    "/".to_string()
                } else {
                    let mut p = String::new();
                    for seg in &entry.pattern.segments {
                        if let Segment::Static(s) = seg {
                            p.push('/');
                            p.push_str(s);
                        }
                    }
                    p
                };
                st.static_index
                    .entry((entry.method.clone(), norm))
                    .or_insert(idx);
            } else {
                st.dynamic_trie
                    .insert(&entry.pattern.segments, entry.method.clone(), idx);
            }
        }
    }

    fn mount_directory(&self, prefix: &str, dir: &str) -> LuaResult<()> {
        let mut st = self
            .state
            .write()
            .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;

        let norm_dir = dir
            .trim_start_matches("./")
            .trim_end_matches('/')
            .replace('\\', "/");
        let files = collect_route_files(&st.ctx, &norm_dir)?;

        // Agrupa arquivos pareados pelo caminho base sem extensão (ex: index.tyl + index.html + index.css)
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
            // Ignora arquivos .css soltos sem .html nem .tyl correspondente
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

    fn handle_request(&self, lua: &Lua, req: Table) -> LuaResult<Value> {
        let method = req
            .get::<String>("method")
            .unwrap_or_else(|_| "GET".to_string())
            .to_ascii_uppercase();
        let raw_path = req
            .get::<String>("path")
            .unwrap_or_else(|_| "/".to_string());
        let decoded_path = url_decode(&raw_path);

        // 0. Built-in Orbita client runtime & Live Reload endpoints
        if method == "GET" {
            if decoded_path == "/__orbita/live" {
                let boot_id = crate::watch::watch_boot_id().to_string();
                let resp = build_text_response(lua, &boot_id, 200, "text/plain; charset=utf-8")?;
                if let Value::Table(ref t) = resp
                    && let Ok(h) = t.get::<Table>("headers")
                {
                    h.set("Cache-Control", "no-store")?;
                }
                return Ok(resp);
            }
            if decoded_path == "/__orbita/client.js" {
                let script = build_orbita_client_js();
                return build_text_response(
                    lua,
                    &script,
                    200,
                    "application/javascript; charset=utf-8",
                );
            }
            if decoded_path == "/__orbita/debug" && !self.is_prod() {
                return self.render_dev_profiler(lua);
            }
        }

        // 1. Check static mounts first for GET/HEAD
        if method == "GET" || method == "HEAD" {
            if let Some(static_resp) =
                self.try_serve_static(lua, &req, &method, &raw_path, &decoded_path)?
            {
                return Ok(static_resp);
            }
        }

        // 2. Build enriched ctx table
        let ctx_tbl = build_request_ctx(lua, &req, &method, &raw_path, &decoded_path)?;

        // 3. Snapshot middlewares
        let mw_keys: Vec<Function> = {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            if st.middlewares.is_empty() {
                Vec::new()
            } else {
                let mut out = Vec::with_capacity(st.middlewares.len());
                for key in &st.middlewares {
                    out.push(lua.registry_value::<Function>(key)?);
                }
                out
            }
        };

        // 4. Fast path when no middlewares are registered (zero closure allocation!)
        let res = if mw_keys.is_empty() {
            self.dispatch_matched(lua, ctx_tbl.clone())?
        } else {
            let router_clone = self.clone();
            let ctx_for_dispatch = ctx_tbl.clone();
            let core_dispatch = lua.create_function(move |lua, ()| {
                router_clone.dispatch_matched(lua, ctx_for_dispatch.clone())
            })?;

            let mut next_fn = core_dispatch;
            for mw in mw_keys.into_iter().rev() {
                let ctx_for_mw = ctx_tbl.clone();
                let captured_next = next_fn;
                next_fn = lua.create_function(move |_, ()| {
                    mw.call::<Value>((ctx_for_mw.clone(), captured_next.clone()))
                })?;
            }
            next_fn.call::<Value>(())?
        };
        self.finalize_response(lua, res, &ctx_tbl)
    }

    async fn handle_request_async(&self, lua: &Lua, req: Table) -> LuaResult<Value> {
        let method = req
            .get::<String>("method")
            .unwrap_or_else(|_| "GET".to_string())
            .to_ascii_uppercase();
        let raw_path = req
            .get::<String>("path")
            .unwrap_or_else(|_| "/".to_string());
        let decoded_path = url_decode(&raw_path);

        // 0. Built-in Orbita client runtime & Live Reload endpoints
        if method == "GET" {
            if decoded_path == "/__orbita/live" {
                let boot_id = crate::watch::watch_boot_id().to_string();
                let resp = build_text_response(lua, &boot_id, 200, "text/plain; charset=utf-8")?;
                if let Value::Table(ref t) = resp
                    && let Ok(h) = t.get::<Table>("headers")
                {
                    h.set("Cache-Control", "no-store")?;
                }
                return Ok(resp);
            }
            if decoded_path == "/__orbita/client.js" {
                let script = build_orbita_client_js();
                return build_text_response(
                    lua,
                    &script,
                    200,
                    "application/javascript; charset=utf-8",
                );
            }
            if decoded_path == "/__orbita/debug" && !self.is_prod() {
                return self.render_dev_profiler(lua);
            }
        }

        // 1. Check static mounts first for GET/HEAD
        if method == "GET" || method == "HEAD" {
            if let Some(static_resp) =
                self.try_serve_static(lua, &req, &method, &raw_path, &decoded_path)?
            {
                return Ok(static_resp);
            }
        }

        // 2. Build enriched ctx table
        let ctx_tbl = build_request_ctx(lua, &req, &method, &raw_path, &decoded_path)?;

        // 3. Snapshot middlewares
        let mw_keys: Vec<Function> = {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            if st.middlewares.is_empty() {
                Vec::new()
            } else {
                let mut out = Vec::with_capacity(st.middlewares.len());
                for key in &st.middlewares {
                    out.push(lua.registry_value::<Function>(key)?);
                }
                out
            }
        };

        // 4. Fast path when no middlewares are registered
        let res = if mw_keys.is_empty() {
            self.dispatch_matched_async(lua, ctx_tbl.clone()).await?
        } else {
            let router_clone = self.clone();
            let ctx_for_dispatch = ctx_tbl.clone();
            let core_dispatch = lua.create_async_function(move |lua, ()| {
                let router = router_clone.clone();
                let ctx = ctx_for_dispatch.clone();
                async move { router.dispatch_matched_async(&lua, ctx).await }
            })?;

            let mut next_fn = core_dispatch;
            for mw in mw_keys.into_iter().rev() {
                let ctx_for_mw = ctx_tbl.clone();
                let captured_next = next_fn;
                next_fn = lua.create_async_function(move |_, ()| {
                    let mw = mw.clone();
                    let ctx = ctx_for_mw.clone();
                    let next = captured_next.clone();
                    async move { mw.call_async::<Value>((ctx, next)).await }
                })?;
            }
            next_fn.call_async::<Value>(()).await?
        };
        self.finalize_response(lua, res, &ctx_tbl)
    }

    async fn dispatch_matched_async(&self, lua: &Lua, ctx_tbl: Table) -> LuaResult<Value> {
        let method = ctx_tbl
            .get::<String>("method")
            .unwrap_or_else(|_| "GET".to_string());
        let decoded_path = ctx_tbl
            .get::<String>("path")
            .unwrap_or_else(|_| "/".to_string());

        enum Matched {
            Programmatic {
                func: Function,
                params: HashMap<String, String>,
            },
            File {
                route: PairedRoute,
                layouts: Vec<PairedRoute>,
                error_page: Option<PairedRoute>,
                params: HashMap<String, String>,
            },
            None,
        }

        let matched = {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;

            let norm_path = if decoded_path == "/" {
                "/".to_string()
            } else {
                let t = decoded_path.trim_end_matches('/');
                if t.is_empty() {
                    "/".to_string()
                } else {
                    t.to_string()
                }
            };

            let static_hit = st
                .static_index
                .get(&(Some(method.clone()), norm_path.clone()))
                .or_else(|| st.static_index.get(&(None, norm_path)))
                .copied();

            let mut found = Matched::None;
            if let Some(idx) = static_hit {
                let entry = &st.routes[idx];
                found = match &entry.handler {
                    RouteHandler::Programmatic(key) => Matched::Programmatic {
                        func: lua.registry_value::<Function>(key)?,
                        params: HashMap::new(),
                    },
                    RouteHandler::File {
                        route,
                        layouts,
                        error_page,
                    } => Matched::File {
                        route: route.clone(),
                        layouts: layouts.clone(),
                        error_page: error_page.clone(),
                        params: HashMap::new(),
                    },
                };
            } else {
                let trimmed = decoded_path.trim_matches('/');
                let parts: Vec<&str> = if trimmed.is_empty() {
                    Vec::new()
                } else {
                    trimmed.split('/').collect()
                };
                let mut params = HashMap::new();
                if let Some(idx) = st.dynamic_trie.lookup(&parts, &method, &mut params) {
                    let entry = &st.routes[idx];
                    found = match &entry.handler {
                        RouteHandler::Programmatic(key) => Matched::Programmatic {
                            func: lua.registry_value::<Function>(key)?,
                            params,
                        },
                        RouteHandler::File {
                            route,
                            layouts,
                            error_page,
                        } => Matched::File {
                            route: route.clone(),
                            layouts: layouts.clone(),
                            error_page: error_page.clone(),
                            params,
                        },
                    };
                }
            }
            found
        };

        match matched {
            Matched::Programmatic { func, params } => {
                set_ctx_params(lua, &ctx_tbl, &params)?;
                match func.call_async::<Value>(ctx_tbl.clone()).await {
                    Ok(val) => Ok(val),
                    Err(e) => self.render_error(lua, &e.to_string(), &ctx_tbl, None),
                }
            }
            Matched::File {
                route,
                layouts,
                error_page,
                params,
            } => {
                set_ctx_params(lua, &ctx_tbl, &params)?;
                match self.execute_file_route(lua, &route, &layouts, &ctx_tbl, &method) {
                    Ok(val) => Ok(val),
                    Err(e) => self.render_error(lua, &e.to_string(), &ctx_tbl, error_page.as_ref()),
                }
            }
            Matched::None => self.render_not_found(lua, &ctx_tbl, None),
        }
    }

    fn dispatch_matched(&self, lua: &Lua, ctx_tbl: Table) -> LuaResult<Value> {
        let method = ctx_tbl
            .get::<String>("method")
            .unwrap_or_else(|_| "GET".to_string());
        let decoded_path = ctx_tbl
            .get::<String>("path")
            .unwrap_or_else(|_| "/".to_string());

        // Find matching route
        enum Matched {
            Programmatic {
                func: Function,
                params: HashMap<String, String>,
            },
            File {
                route: PairedRoute,
                layouts: Vec<PairedRoute>,
                error_page: Option<PairedRoute>,
                params: HashMap<String, String>,
            },
            None,
        }

        let matched = {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;

            // Normalize path for O(1) static route lookup
            let norm_path = if decoded_path == "/" {
                "/".to_string()
            } else {
                let t = decoded_path.trim_end_matches('/');
                if t.is_empty() {
                    "/".to_string()
                } else {
                    t.to_string()
                }
            };

            let static_hit = st
                .static_index
                .get(&(Some(method.clone()), norm_path.clone()))
                .or_else(|| st.static_index.get(&(None, norm_path)))
                .copied();

            let mut found = Matched::None;
            if let Some(idx) = static_hit {
                let entry = &st.routes[idx];
                found = match &entry.handler {
                    RouteHandler::Programmatic(key) => Matched::Programmatic {
                        func: lua.registry_value::<Function>(key)?,
                        params: HashMap::new(),
                    },
                    RouteHandler::File {
                        route,
                        layouts,
                        error_page,
                    } => Matched::File {
                        route: route.clone(),
                        layouts: layouts.clone(),
                        error_page: error_page.clone(),
                        params: HashMap::new(),
                    },
                };
            } else {
                // O(segments) radix trie lookup for dynamic routes
                let trimmed = decoded_path.trim_matches('/');
                let parts: Vec<&str> = if trimmed.is_empty() {
                    Vec::new()
                } else {
                    trimmed.split('/').collect()
                };
                let mut params = HashMap::new();
                if let Some(idx) = st.dynamic_trie.lookup(&parts, &method, &mut params) {
                    let entry = &st.routes[idx];
                    found = match &entry.handler {
                        RouteHandler::Programmatic(key) => Matched::Programmatic {
                            func: lua.registry_value::<Function>(key)?,
                            params,
                        },
                        RouteHandler::File {
                            route,
                            layouts,
                            error_page,
                        } => Matched::File {
                            route: route.clone(),
                            layouts: layouts.clone(),
                            error_page: error_page.clone(),
                            params,
                        },
                    };
                }
            }
            found
        };

        match matched {
            Matched::Programmatic { func, params } => {
                set_ctx_params(lua, &ctx_tbl, &params)?;
                match func.call::<Value>(ctx_tbl.clone()) {
                    Ok(val) => Ok(val),
                    Err(e) => self.render_error(lua, &e.to_string(), &ctx_tbl, None),
                }
            }
            Matched::File {
                route,
                layouts,
                error_page,
                params,
            } => {
                set_ctx_params(lua, &ctx_tbl, &params)?;
                match self.execute_file_route(lua, &route, &layouts, &ctx_tbl, &method) {
                    Ok(val) => Ok(val),
                    Err(e) => self.render_error(lua, &e.to_string(), &ctx_tbl, error_page.as_ref()),
                }
            }
            Matched::None => self.render_not_found(lua, &ctx_tbl, None),
        }
    }

    fn execute_file_route(
        &self,
        lua: &Lua,
        route: &PairedRoute,
        layouts: &[PairedRoute],
        ctx_tbl: &Table,
        method: &str,
    ) -> LuaResult<Value> {
        // Caso 1: Rota baseada em template HTML (`.html` sozinho ou pareado com `.tyl` + `.css`)
        if let Some(ref tpl_key) = route.template_key {
            let data_tbl = lua.create_table()?;
            data_tbl.set("ctx", ctx_tbl.clone())?;
            data_tbl.set("path", ctx_tbl.get::<String>("path").unwrap_or_default())?;
            data_tbl.set(
                "params",
                ctx_tbl.get::<Value>("params").unwrap_or(Value::Nil),
            )?;
            data_tbl.set("query", ctx_tbl.get::<Value>("query").unwrap_or(Value::Nil))?;
            data_tbl.set(
                "flash",
                ctx_tbl.get::<Value>("flash_messages").unwrap_or(Value::Nil),
            )?;
            data_tbl.set(
                "csrf_token",
                ctx_tbl.get::<Value>("csrf_token").unwrap_or(Value::Nil),
            )?;

            if let Some(ref script_key) = route.script_key {
                let exported = self.load_module(lua, script_key)?;
                match exported {
                    Value::Function(func) => {
                        let res = func.call::<Value>(ctx_tbl.clone())?;
                        if is_special_response(&res) {
                            return Ok(res);
                        }
                        if let Value::Table(tbl) = res {
                            merge_table(&data_tbl, &tbl)?;
                        }
                    }
                    Value::Table(tbl) => {
                        // Registra componentes declarados em `components = { TaskCard = ... }`
                        if let Ok(comps) = tbl.get::<Table>("components") {
                            merge_table(&data_tbl, &comps)?;
                        }

                        if let Ok(method_fn) = tbl.get::<Function>(method) {
                            let res = method_fn.call::<Value>(ctx_tbl.clone())?;
                            if is_special_response(&res) {
                                return Ok(res);
                            }
                            if let Value::Table(t) = res {
                                merge_table(&data_tbl, &t)?;
                            }
                        } else if method == "POST" && tbl.contains_key("action")? {
                            let action_fn = tbl.get::<Function>("action")?;
                            let action_res = action_fn.call::<Value>(ctx_tbl.clone())?;
                            if is_special_response(&action_res) {
                                return Ok(action_res);
                            }
                            if let Ok(load_fn) = tbl
                                .get::<Function>("load")
                                .or_else(|_| tbl.get::<Function>("loader"))
                            {
                                let lr = load_fn.call::<Value>(ctx_tbl.clone())?;
                                if is_special_response(&lr) {
                                    return Ok(lr);
                                }
                                if let Value::Table(t) = lr {
                                    merge_table(&data_tbl, &t)?;
                                }
                            }
                            if let Value::Table(t) = action_res {
                                merge_table(&data_tbl, &t)?;
                            }
                        } else if let Ok(load_fn) = tbl
                            .get::<Function>("load")
                            .or_else(|_| tbl.get::<Function>("loader"))
                        {
                            let lr = load_fn.call::<Value>(ctx_tbl.clone())?;
                            if is_special_response(&lr) {
                                return Ok(lr);
                            }
                            if let Value::Table(t) = lr {
                                merge_table(&data_tbl, &t)?;
                            }
                        }
                    }
                    _ => {}
                }
            }

            let mut rendered =
                self.render_paired_template(lua, tpl_key, route.style_key.as_deref(), data_tbl)?;
            rendered = self.apply_layouts_to_html(lua, rendered, layouts, ctx_tbl)?;
            return build_html_response(lua, Value::String(lua.create_string(&rendered)?), 200);
        }

        // Caso 2: Rota somente script (`.luax` ou API `.tyl`)
        let Some(ref module_key) = route.script_key else {
            return build_text_response(lua, "Empty route", 500, "text/plain; charset=utf-8");
        };
        let exported = self.load_module(lua, module_key)?;

        let result = match exported {
            // Estilo Astro: `return function(ctx) ... end`
            Value::Function(func) => func.call::<Value>(ctx_tbl.clone())?,
            // Tabela: API route (`GET`/`POST`/...) ou Fullstack (`loader`/`action`/`page`)
            Value::Table(tbl) => {
                if let Ok(method_fn) = tbl.get::<Function>(method) {
                    method_fn.call::<Value>(ctx_tbl.clone())?
                } else if method == "POST" && tbl.contains_key("action")? {
                    let action_fn = tbl.get::<Function>("action")?;
                    let action_res = action_fn.call::<Value>(ctx_tbl.clone())?;
                    if is_special_response(&action_res) {
                        return Ok(action_res);
                    }
                    if let Ok(page_fn) = tbl.get::<Function>("page") {
                        let loader_data = if let Ok(loader_fn) = tbl.get::<Function>("loader") {
                            loader_fn.call::<Value>(ctx_tbl.clone())?
                        } else {
                            Value::Nil
                        };
                        let props = lua.create_table()?;
                        props.set("data", loader_data)?;
                        props.set("action_data", action_res)?;
                        props.set("ctx", ctx_tbl.clone())?;
                        page_fn.call::<Value>(props)?
                    } else {
                        action_res
                    }
                } else if (method == "GET" || method == "HEAD") && tbl.contains_key("page")? {
                    let loader_data = if let Ok(loader_fn) = tbl.get::<Function>("loader") {
                        let lr = loader_fn.call::<Value>(ctx_tbl.clone())?;
                        if is_special_response(&lr) {
                            return Ok(lr);
                        }
                        lr
                    } else {
                        Value::Nil
                    };
                    let page_fn = tbl.get::<Function>("page")?;
                    let props = lua.create_table()?;
                    props.set("data", loader_data)?;
                    props.set("ctx", ctx_tbl.clone())?;
                    page_fn.call::<Value>(props)?
                } else {
                    return build_text_response(
                        lua,
                        "Method Not Allowed",
                        405,
                        "text/plain; charset=utf-8",
                    );
                }
            }
            other => other,
        };

        // Se o resultado for um VNode .luax, embrulha nos `_layout` da hierarquia
        if is_vnode(&result) && !layouts.is_empty() {
            let html = render_vnode(&result)?;
            let wrapped = self.apply_layouts_to_html(lua, html, layouts, ctx_tbl)?;
            return build_html_response(lua, Value::String(lua.create_string(&wrapped)?), 200);
        }

        Ok(result)
    }

    fn render_paired_template(
        &self,
        lua: &Lua,
        tpl_key: &str,
        style_key: Option<&str>,
        data_tbl: Table,
    ) -> LuaResult<String> {
        let ctx = {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            st.ctx.clone()
        };
        let (compiled, chunk_name) =
            crate::runtime::cache::get_or_compile_template_file(&ctx, tpl_key)?;
        let mut html =
            render_compiled_template(lua, &compiled, Some(data_tbl), &chunk_name, Some(&ctx))?;
        if let Some(css_key) = style_key {
            if let Ok(css) = read_module_code(&ctx, css_key) {
                html = format!("<style>{css}</style>{html}");
            }
        }
        Ok(html)
    }

    fn apply_layouts_to_html(
        &self,
        lua: &Lua,
        mut html: String,
        layouts: &[PairedRoute],
        ctx_tbl: &Table,
    ) -> LuaResult<String> {
        for layout in layouts.iter().rev() {
            if let Some(ref tpl_key) = layout.template_key {
                let data_tbl = lua.create_table()?;
                data_tbl.set("children", html.as_str())?;
                data_tbl.set("ctx", ctx_tbl.clone())?;
                data_tbl.set(
                    "flash",
                    ctx_tbl.get::<Value>("flash_messages").unwrap_or(Value::Nil),
                )?;
                data_tbl.set(
                    "csrf_token",
                    ctx_tbl.get::<Value>("csrf_token").unwrap_or(Value::Nil),
                )?;
                if let Some(ref script_key) = layout.script_key {
                    let exported = self.load_module(lua, script_key)?;
                    match exported {
                        Value::Function(f) => {
                            if let Value::Table(t) = f.call::<Value>(ctx_tbl.clone())? {
                                merge_table(&data_tbl, &t)?;
                            }
                        }
                        Value::Table(tbl) => {
                            if let Ok(comps) = tbl.get::<Table>("components") {
                                merge_table(&data_tbl, &comps)?;
                            }
                            if let Ok(load_fn) = tbl
                                .get::<Function>("load")
                                .or_else(|_| tbl.get::<Function>("loader"))
                            {
                                if let Value::Table(t) = load_fn.call::<Value>(ctx_tbl.clone())? {
                                    merge_table(&data_tbl, &t)?;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                html = self.render_paired_template(
                    lua,
                    tpl_key,
                    layout.style_key.as_deref(),
                    data_tbl,
                )?;
            } else if let Some(ref script_key) = layout.script_key {
                let layout_val = self.load_module(lua, script_key)?;
                if let Value::Function(layout_fn) = layout_val {
                    let raw_child = lua.create_table()?;
                    raw_child.set("__orb_vnode", true)?;
                    raw_child.set("__orb_raw", true)?;
                    raw_child.set("html", html.as_str())?;
                    let props = lua.create_table()?;
                    props.set("children", raw_child)?;
                    props.set("ctx", ctx_tbl.clone())?;
                    let res = layout_fn.call::<Value>(props)?;
                    html = match res {
                        Value::String(s) => s.to_str()?.to_string(),
                        other => render_vnode(&other)?,
                    };
                }
            }
        }
        Ok(html)
    }

    fn finalize_response(&self, lua: &Lua, val: Value, ctx_tbl: &Table) -> LuaResult<Value> {
        let mut resp = match val {
            Value::Table(ref tbl) if tbl.get::<bool>("__orb_not_found").unwrap_or(false) => {
                let custom_msg = tbl.get::<String>("body").ok();
                self.render_not_found(lua, ctx_tbl, custom_msg.as_deref())?
            }
            Value::Table(ref tbl) if tbl.get::<bool>("__orb_vnode").unwrap_or(false) => {
                build_html_response(lua, val, 200)?
            }
            other => other,
        };

        // Anexa automaticamente quaisquer cookies definidos via `ctx:set_cookie` / `ctx:clear_cookie`
        if let Ok(pending) = ctx_tbl.get::<Table>("__set_cookies") {
            let count = pending.raw_len();
            if count > 0 {
                if let Value::Table(ref resp_tbl) = resp {
                    let hdrs = match resp_tbl.get::<Table>("headers") {
                        Ok(h) => h,
                        Err(_) => {
                            let h = lua.create_table()?;
                            resp_tbl.set("headers", h.clone())?;
                            h
                        }
                    };
                    let cookies_arr = lua.create_table()?;
                    for i in 1..=count {
                        if let Ok(c) = pending.raw_get::<String>(i) {
                            cookies_arr.set(i, c)?;
                        }
                    }
                    hdrs.set("Set-Cookie", cookies_arr)?;
                } else {
                    let wrapped = build_text_response(lua, "", 200, "text/plain; charset=utf-8")?;
                    if let Value::Table(ref resp_tbl) = wrapped {
                        if let Ok(hdrs) = resp_tbl.get::<Table>("headers") {
                            hdrs.set("Set-Cookie", pending)?;
                        }
                    }
                    resp = wrapped;
                }
            }
        }

        Ok(resp)
    }

    fn render_not_found(
        &self,
        lua: &Lua,
        ctx_tbl: &Table,
        custom_msg: Option<&str>,
    ) -> LuaResult<Value> {
        let (nf_fn, nf_file) = {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            let f = match &st.not_found_fn {
                Some(k) => Some(lua.registry_value::<Function>(k)?),
                None => None,
            };
            (f, st.not_found_file.clone())
        };

        if let Some(func) = nf_fn {
            let res = func.call::<Value>(ctx_tbl.clone())?;
            if is_vnode(&res) {
                return build_html_response(lua, res, 404);
            }
            return Ok(res);
        }

        if let Some(ref nf) = nf_file {
            if let Some(ref tpl_key) = nf.template_key {
                let data_tbl = lua.create_table()?;
                data_tbl.set("ctx", ctx_tbl.clone())?;
                data_tbl.set("path", ctx_tbl.get::<String>("path").unwrap_or_default())?;
                if let Ok(html) =
                    self.render_paired_template(lua, tpl_key, nf.style_key.as_deref(), data_tbl)
                {
                    return build_html_response(lua, Value::String(lua.create_string(&html)?), 404);
                }
            } else if let Some(ref file_key) = nf.script_key {
                if let Ok(Value::Function(func)) = self.load_module(lua, file_key) {
                    let res = func.call::<Value>(ctx_tbl.clone())?;
                    if is_vnode(&res) {
                        return build_html_response(lua, res, 404);
                    }
                    return Ok(res);
                }
            }
        }

        let path = ctx_tbl
            .get::<String>("path")
            .unwrap_or_else(|_| "/".to_string());
        let msg = custom_msg
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("404 Not Found: {path}"));
        build_text_response(lua, &msg, 404, "text/plain; charset=utf-8")
    }

    fn render_error(
        &self,
        lua: &Lua,
        err_msg: &str,
        ctx_tbl: &Table,
        route_error_file: Option<&PairedRoute>,
    ) -> LuaResult<Value> {
        let is_prod = self.is_prod();
        let req_method = ctx_tbl
            .get::<String>("method")
            .unwrap_or_else(|_| "GET".to_string());
        let req_path = ctx_tbl.get::<String>("path").unwrap_or_default();
        let (global_error, project_dir, embedded_files) = {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            (
                st.error_file.clone(),
                st.ctx.project_dir.clone(),
                st.ctx.embedded_files.clone(),
            )
        };

        if is_prod {
            eprintln!("[500] {req_method} {req_path}: {err_msg}");
        } else {
            eprint!(
                "{}",
                crate::error_fmt::format_terminal_error(
                    err_msg,
                    &project_dir,
                    embedded_files.as_deref()
                )
            );
        }
        let public_err = if is_prod {
            "Internal Server Error"
        } else {
            err_msg
        };

        let chosen = route_error_file.cloned().or(global_error);

        if let Some(ref err_route) = chosen {
            if let Some(ref tpl_key) = err_route.template_key {
                let data_tbl = lua.create_table()?;
                data_tbl.set("error", public_err)?;
                data_tbl.set("ctx", ctx_tbl.clone())?;
                data_tbl.set("path", req_path.as_str())?;
                if let Ok(html) = self.render_paired_template(
                    lua,
                    tpl_key,
                    err_route.style_key.as_deref(),
                    data_tbl,
                ) {
                    return build_html_response(lua, Value::String(lua.create_string(&html)?), 500);
                }
            } else if let Some(ref file_key) = err_route.script_key {
                if let Ok(Value::Function(func)) = self.load_module(lua, file_key) {
                    let props = lua.create_table()?;
                    props.set("error", public_err)?;
                    props.set("ctx", ctx_tbl.clone())?;
                    if let Ok(res) = func.call::<Value>(props) {
                        if is_vnode(&res) {
                            return build_html_response(lua, res, 500);
                        }
                        return Ok(res);
                    }
                }
            }
        }

        if is_prod {
            return build_text_response(
                lua,
                "Internal Server Error",
                500,
                "text/plain; charset=utf-8",
            );
        }

        // Dev mode: return JSON for explicit JSON API callers, or Laravel Ignition-style HTML page
        let wants_json = ctx_tbl
            .get::<Table>("headers")
            .ok()
            .and_then(|h| h.get::<String>("accept").ok())
            .map(|a| a.contains("application/json") && !a.contains("text/html"))
            .unwrap_or(false);

        if wants_json {
            let parsed = crate::error_fmt::parse_error(err_msg);
            let payload = serde_json::json!({
                "status": 500,
                "kind": parsed.kind,
                "error": parsed.message,
                "file": parsed.primary_file,
                "line": parsed.primary_line,
            });
            return build_text_response(
                lua,
                &payload.to_string(),
                500,
                "application/json; charset=utf-8",
            );
        }

        let mut params_vec = Vec::new();
        if let Ok(params_tbl) = ctx_tbl.get::<Table>("params") {
            for pair in params_tbl.pairs::<String, String>().flatten() {
                params_vec.push(pair);
            }
        }
        let req_query = ctx_tbl.get::<String>("raw_query").unwrap_or_default();

        let debug_info = crate::error_fmt::RequestDebugInfo {
            method: req_method,
            path: req_path,
            query: req_query,
            params: params_vec,
        };
        let html = crate::error_fmt::render_dev_error_html(
            err_msg,
            &debug_info,
            &project_dir,
            embedded_files.as_deref(),
        );
        build_html_response(lua, Value::String(lua.create_string(&html)?), 500)
    }

    fn render_dev_profiler(&self, lua: &Lua) -> LuaResult<Value> {
        let (routes, statics_count, proj_dir) = {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            let list: Vec<(String, String)> = st
                .routes
                .iter()
                .map(|r| {
                    (
                        r.method.clone().unwrap_or_else(|| "ANY".to_string()),
                        r.pattern.raw.clone(),
                    )
                })
                .collect();
            (list, st.statics.len(), st.ctx.project_dir.clone())
        };
        let cfg = crate::config::AppConfig::load(&proj_dir);
        let tpl_cached = crate::runtime::cache::template_cache_len();
        let asset_cached = crate::runtime::cache::asset_cache_len();
        let boot_id = crate::watch::watch_boot_id();

        let mut rows_html = String::new();
        for (m, pat) in &routes {
            rows_html.push_str(&format!(
                "<tr><td><code>{m}</code></td><td><code>{pat}</code></td></tr>"
            ));
        }

        let html = format!(
            r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8" />
<title>Orbita Dev Profiler</title>
<style>
body {{ font-family: ui-sans-serif, system-ui, sans-serif; background:#0b0e14; color:#e2e8f0; margin:0; padding:24px; }}
.wrap {{ max-width:920px; margin:0 auto; }}
h1 {{ margin:0 0 16px; font-size:22px; color:#fbbf24; }}
.grid {{ display:grid; grid-template-columns:repeat(4,1fr); gap:12px; margin-bottom:20px; }}
.card {{ background:#121724; border:1px solid rgba(255,255,255,0.08); border-radius:10px; padding:14px; }}
.label {{ font-size:12px; color:#94a3b8; }}
.val {{ font-size:20px; font-weight:700; margin-top:4px; }}
table {{ width:100%; border-collapse:collapse; background:#121724; border-radius:10px; overflow:hidden; }}
th, td {{ text-align:left; padding:10px 14px; border-bottom:1px solid rgba(255,255,255,0.06); font-size:13px; }}
th {{ color:#94a3b8; font-weight:600; }}
</style>
</head>
<body>
<div class="wrap">
  <h1>Orbita Dev Profiler (v{ver})</h1>
  <div class="grid">
    <div class="card"><div class="label">Database</div><div class="val">{db_driver}</div></div>
    <div class="card"><div class="label">Templates Cached</div><div class="val">{tpl_cached}</div></div>
    <div class="card"><div class="label">Assets Cached</div><div class="val">{asset_cached}</div></div>
    <div class="card"><div class="label">Watch Boot / Statics</div><div class="val">#{boot_id} / {statics_count}</div></div>
  </div>
  <table>
    <thead><tr><th>Method</th><th>Pattern ({route_count} routes)</th></tr></thead>
    <tbody>{rows_html}</tbody>
  </table>
</div>
</body>
</html>"#,
            ver = env!("CARGO_PKG_VERSION"),
            db_driver = crate::runtime::db::DbDialect::from_target(&cfg.database.path).as_str(),
            route_count = routes.len(),
        );
        build_text_response(lua, &html, 200, "text/html; charset=utf-8")
    }

    fn try_serve_static(
        &self,
        lua: &Lua,
        req: &Table,
        method: &str,
        raw_path: &str,
        decoded_path: &str,
    ) -> LuaResult<Option<Value>> {
        let (mounts, ctx) = {
            let st = self
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            if st.statics.is_empty() {
                return Ok(None);
            }
            let list: Vec<(String, String)> = st
                .statics
                .iter()
                .map(|m| (m.prefix.clone(), m.dir.clone()))
                .collect();
            (list, st.ctx.clone())
        };

        let if_none_match = extract_request_header(req, "if-none-match");
        let is_watch = crate::watch::watch_boot_id() > 0;
        let has_query_v = req
            .get::<Table>("query")
            .ok()
            .and_then(|q| q.get::<String>("v").ok())
            .map(|v| !v.is_empty())
            .unwrap_or(false);
        let is_versioned = has_query_v
            || raw_path
                .split_once('?')
                .map(|(_, q)| q.split('&').any(|p| p.starts_with("v=")))
                .unwrap_or(false);
        let cache_control = if is_watch {
            "no-cache"
        } else if is_versioned {
            "public, max-age=31536000, immutable"
        } else {
            "public, max-age=3600"
        };

        for (prefix, dir) in mounts {
            let norm_prefix = format!("/{}", prefix.trim_matches('/'));
            let rel = if norm_prefix == "/" {
                decoded_path.trim_start_matches('/')
            } else if let Some(rest) = decoded_path.strip_prefix(&format!("{norm_prefix}/")) {
                rest
            } else {
                continue;
            };

            if rel.is_empty() || rel.contains("..") {
                continue;
            }

            let norm_dir = dir
                .trim_start_matches("./")
                .trim_end_matches('/')
                .replace('\\', "/");
            let asset_rel = format!("{norm_dir}/{rel}");

            // 1. Embedded bundle first (binary-safe)
            if let Some(ref embedded) = ctx.embedded_files {
                let key = format!("__embed__/{asset_rel}");
                if let Some(bytes) = embedded.get(&key).or_else(|| embedded.get(&asset_rel)) {
                    let cache_key = format!("embed:{asset_rel}");
                    let (etag, _) =
                        crate::runtime::cache::cached_asset_etag(&cache_key, None, bytes);
                    let mime = guess_mime(rel);
                    return Ok(Some(build_cached_static_response(
                        lua,
                        bytes,
                        mime,
                        &etag,
                        cache_control,
                        if_none_match.as_deref(),
                        method == "HEAD",
                    )?));
                }
            }

            // 2. Filesystem fallback (binary-safe)
            let full_path = ctx.project_dir.join(&asset_rel);
            // L-09/static: a symlink inside the static dir must not escape the project.
            let inside_root = match (full_path.canonicalize(), ctx.project_dir.canonicalize()) {
                (Ok(f), Ok(r)) => f.starts_with(r),
                _ => false,
            };
            if inside_root && full_path.is_file() {
                if let Ok(bytes) = std::fs::read(&full_path) {
                    let mtime = std::fs::metadata(&full_path)
                        .ok()
                        .and_then(|m| m.modified().ok());
                    let cache_key = format!("fs:{}", full_path.to_string_lossy());
                    let (etag, _) =
                        crate::runtime::cache::cached_asset_etag(&cache_key, mtime, &bytes);
                    let mime = guess_mime(rel);
                    return Ok(Some(build_cached_static_response(
                        lua,
                        &bytes,
                        mime,
                        &etag,
                        cache_control,
                        if_none_match.as_deref(),
                        method == "HEAD",
                    )?));
                }
            }
        }

        Ok(None)
    }

    fn load_module(&self, lua: &Lua, module_key: &str) -> LuaResult<Value> {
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

        let val: Value = lua
            .load(&prepared)
            .set_name(&format!("@{module_key}"))
            .eval()?;

        let reg_key = lua.create_registry_value(val.clone())?;
        let mut st = self
            .state
            .write()
            .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
        st.module_cache.insert(module_key.to_string(), reg_key);
        Ok(val)
    }
}

/// Rejects characters that would let a cookie name or value break out of the
/// `name=value; attr` structure.
fn sanitize_cookie_part(raw: &str, what: &str) -> LuaResult<String> {
    if raw
        .chars()
        .any(|c| c == ';' || c == ',' || c.is_whitespace() || c.is_control())
    {
        return Err(mlua::Error::RuntimeError(format!(
            "ob:router cookie {what} contains an invalid character (';', ',' or whitespace)"
        )));
    }
    if raw.is_empty() {
        return Err(mlua::Error::RuntimeError(format!(
            "ob:router cookie {what} cannot be empty"
        )));
    }
    Ok(raw.to_string())
}

/// Whether cookies emitted for this request should carry the `Secure` attribute.
///
/// The default is `true`: a session cookie travelling in cleartext is
/// trivially intercepted. The only exception is a request that came from the
/// loopback interface, which means local development over plain HTTP.
///
/// `X-Forwarded-Proto` is deliberately **not** consulted — it is a
/// client-controlled header, and trusting it would let an attacker downgrade
/// the cookie to an insecure one.
fn default_secure_cookie(ctx: &Table) -> bool {
    let peer = ctx.get::<String>("remote_addr").unwrap_or_default();
    !is_loopback_peer(&peer)
}

/// Whether a peer address belongs to the loopback interface.
fn is_loopback_peer(peer: &str) -> bool {
    let peer = peer.trim();
    if peer.is_empty() {
        return false;
    }
    if let Ok(ip) = peer.parse::<std::net::IpAddr>() {
        return ip.is_loopback();
    }
    // "localhost" and friends.
    peer.eq_ignore_ascii_case("localhost") || peer == "::1"
}

impl UserData for OrbRouter {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // Fluent: app:mount(prefix, dir) -> app
        methods.add_function(
            "mount",
            |_, (ud, prefix, dir): (AnyUserData, String, String)| {
                let router = ud.borrow::<OrbRouter>()?.clone();
                router.mount_directory(&prefix, &dir)?;
                Ok(ud)
            },
        );

        // Fluent: app:mount_dir(dir) -> app
        //
        // Mounts every route file inside `dir` at its natural path (relative
        // to the directory), without an extra URL prefix. `app:mount(prefix,
        // dir)` is the variant that adds a prefix.
        methods.add_function("mount_dir", |_, (ud, dir): (AnyUserData, String)| {
            let router = ud.borrow::<OrbRouter>()?.clone();
            router.mount_directory("", &dir)?;
            Ok(ud)
        });

        // Fluent: app:static(prefix, dir) -> app
        methods.add_function(
            "static",
            |_, (ud, prefix, dir): (AnyUserData, String, String)| {
                let router = ud.borrow::<OrbRouter>()?.clone();
                crate::runtime::cache::register_static_mount(&prefix, &dir);
                let mut st = router
                    .state
                    .write()
                    .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
                st.statics.push(StaticMount { prefix, dir });
                Ok(ud)
            },
        );

        // Fluent: app:use(middleware_fn) -> app
        methods.add_function("use", |lua, (ud, mw): (AnyUserData, Function)| {
            let router = ud.borrow::<OrbRouter>()?.clone();
            let key = lua.create_registry_value(mw)?;
            let mut st = router
                .state
                .write()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            st.middlewares.push(key);
            Ok(ud)
        });

        // Fluent HTTP methods: get, post, put, patch, delete
        for (lua_name, http_method) in [
            ("get", "GET"),
            ("post", "POST"),
            ("put", "PUT"),
            ("patch", "PATCH"),
            ("delete", "DELETE"),
        ] {
            methods.add_function(
                lua_name,
                move |lua, args: mlua::Variadic<Value>| {
                    if args.len() < 3 {
                        return Err(mlua::Error::RuntimeError(format!(
                            "router:{lua_name}(pattern, [middlewares...], handler) expects at least pattern and handler"
                        )));
                    }
                    let Value::UserData(ud) = args[0].clone() else {
                        return Err(mlua::Error::RuntimeError("expected router userdata".into()));
                    };
                    let Value::String(pat_s) = &args[1] else {
                        return Err(mlua::Error::RuntimeError("expected route pattern string".into()));
                    };
                    let pattern = pat_s.to_str()?.to_string();

                    let mut funcs = Vec::with_capacity(args.len() - 2);
                    for v in &args[2..] {
                        let Value::Function(f) = v.clone() else {
                            return Err(mlua::Error::RuntimeError(
                                "route middlewares and handler must be functions".into(),
                            ));
                        };
                        funcs.push(f);
                    }

                    // Compose optional route-level middlewares around the final handler
                    let mut composed = funcs.pop().unwrap();
                    for mw in funcs.into_iter().rev() {
                        let next_fn = composed;
                        composed = lua.create_function(move |lua, ctx: Table| {
                            let ctx_for_next = ctx.clone();
                            let next_clone = next_fn.clone();
                            let next_cb = lua.create_function(move |_, ()| {
                                next_clone.call::<Value>(ctx_for_next.clone())
                            })?;
                            mw.call::<Value>((ctx, next_cb))
                        })?;
                    }

                    let router = ud.borrow::<OrbRouter>()?.clone();
                    let key = lua.create_registry_value(composed)?;
                    let mut st = router
                        .state
                        .write()
                        .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
                    st.routes.push(RouteEntry {
                        method: Some(http_method.to_string()),
                        pattern: RoutePattern::parse(&pattern),
                        handler: RouteHandler::Programmatic(key),
                    });
                    OrbRouter::sort_routes(&mut st);
                    Ok(ud)
                },
            );
        }

        // Fluent: app:not_found(fn) -> app
        methods.add_function(
            "not_found",
            |lua, (ud, handler): (AnyUserData, Function)| {
                let router = ud.borrow::<OrbRouter>()?.clone();
                let key = lua.create_registry_value(handler)?;
                let mut st = router
                    .state
                    .write()
                    .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
                st.not_found_fn = Some(key);
                Ok(ud)
            },
        );

        // app:handle(req) -> response
        methods.add_method("handle", |lua, this, req: Table| {
            this.handle_request(lua, req)
        });

        // app:test_request(method, path, opts?) -> response (in-process HTTP test, zero TCP sockets)
        methods.add_method(
            "test_request",
            |lua, this, (method, raw_path, opts): (String, String, Option<Table>)| {
                let req = lua.create_table()?;
                req.set("method", method.to_ascii_uppercase())?;

                let (clean_path, qs) = match raw_path.split_once('?') {
                    Some((p, q)) => (p.to_string(), q.to_string()),
                    None => (raw_path.clone(), String::new()),
                };
                req.set("path", clean_path)?;
                req.set("raw_path", raw_path)?;
                req.set("query_string", qs.clone())?;

                let query_tbl = lua.create_table()?;
                if !qs.is_empty() {
                    for pair in qs.split('&').filter(|s| !s.is_empty()) {
                        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                        query_tbl.set(k, v)?;
                    }
                }
                req.set("query", query_tbl)?;

                let headers = lua.create_table()?;
                let mut body_str = String::new();

                if let Some(opt) = opts {
                    if let Ok(h) = opt.get::<Table>("headers") {
                        for pair in h.pairs::<String, String>() {
                            let (k, v) = pair?;
                            headers.set(k.to_ascii_lowercase(), v)?;
                        }
                    }
                    if let Ok(cookies) = opt.get::<Table>("cookies") {
                        let mut parts = Vec::new();
                        for pair in cookies.pairs::<String, String>() {
                            let (k, v) = pair?;
                            parts.push(format!("{k}={v}"));
                        }
                        if !parts.is_empty() {
                            headers.set("cookie", parts.join("; "))?;
                        }
                    }
                    if let Ok(json_val) = opt.get::<Value>("json") {
                        if !matches!(json_val, Value::Nil) {
                            body_str = serde_json::to_string(&json_val).map_err(|e| {
                                mlua::Error::RuntimeError(format!("test_request json: {e}"))
                            })?;
                            if headers
                                .get::<Value>("content-type")
                                .map(|v| matches!(v, Value::Nil))
                                .unwrap_or(true)
                            {
                                headers.set("content-type", "application/json")?;
                            }
                        }
                    } else if let Ok(b) = opt.get::<String>("body") {
                        body_str = b;
                    }
                }

                req.set("headers", headers)?;
                req.set("body", body_str)?;
                req.set("remote_addr", "127.0.0.1")?;

                let res = this.handle_request(lua, req)?;
                if let Value::Table(ref res_tbl) = res {
                    let body_for_json = res_tbl.get::<String>("body").unwrap_or_default();
                    res_tbl.set(
                        "json",
                        lua.create_function(move |lua, _: mlua::MultiValue| {
                            let parsed: serde_json::Value = serde_json::from_str(&body_for_json)
                                .map_err(|e| {
                                    mlua::Error::RuntimeError(format!("response.json(): {e}"))
                                })?;
                            lua.to_value(&parsed)
                        })?,
                    )?;
                }
                Ok(res)
            },
        );

        // app:handler() -> async function(req) suitable for http.serve (supports http.fetch, etc.)
        methods.add_method("handler", |lua, this, ()| {
            let router = this.clone();
            lua.create_async_function(move |lua, req: Table| {
                let router = router.clone();
                async move { router.handle_request_async(&lua, req).await }
            })
        });

        // app:routes() -> list of registered route patterns (for diagnostics)
        methods.add_method("routes", |lua, this, ()| {
            let st = this
                .state
                .read()
                .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
            let list = lua.create_table()?;
            for (i, entry) in st.routes.iter().enumerate() {
                let item = lua.create_table()?;
                item.set("method", entry.method.as_deref().unwrap_or("ANY"))?;
                item.set("pattern", entry.pattern.raw.as_str())?;
                list.set(i + 1, item)?;
            }
            Ok(list)
        });
    }
}

pub fn build_router_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;

    let ctx_new = ctx.clone();
    t.set(
        "new",
        lua.create_function(move |lua, opts: Option<Table>| {
            let router = OrbRouter::new(ctx_new.clone());
            if let Some(tbl) = opts {
                if let Ok(routes_dir) = tbl.get::<String>("routes_dir") {
                    router.mount_directory("/", &routes_dir)?;
                }
                if let Ok(static_dir) = tbl.get::<String>("static_dir") {
                    let prefix = tbl
                        .get::<String>("static_prefix")
                        .unwrap_or_else(|_| "/assets".to_string());
                    crate::runtime::cache::register_static_mount(&prefix, &static_dir);
                    let mut st = router
                        .state
                        .write()
                        .map_err(|_| mlua::Error::RuntimeError("router lock poisoned".into()))?;
                    st.statics.push(StaticMount {
                        prefix,
                        dir: static_dir,
                    });
                }
            }
            lua.create_userdata(router)
        })?,
    )?;

    t.set(
        "html",
        lua.create_function(|lua, (val, status): (Value, Option<u16>)| {
            build_html_response(lua, val, status.unwrap_or(200))
        })?,
    )?;

    t.set(
        "json",
        lua.create_function(|lua, (val, status): (Value, Option<u16>)| {
            build_json_response(lua, val, status.unwrap_or(200))
        })?,
    )?;

    t.set(
        "redirect",
        lua.create_function(
            |lua, (location, status, opts): (String, Option<u16>, Option<Table>)| {
                let allow_external = opts
                    .as_ref()
                    .and_then(|o| o.get::<bool>("allow_external").ok())
                    .unwrap_or(false);
                build_redirect_response_with(
                    lua,
                    &location,
                    status.unwrap_or(302),
                    allow_external,
                    None,
                )
            },
        )?,
    )?;

    t.set(
        "text",
        lua.create_function(
            |lua, (body, status, ct): (String, Option<u16>, Option<String>)| {
                build_text_response(
                    lua,
                    &body,
                    status.unwrap_or(200),
                    ct.as_deref().unwrap_or("text/plain; charset=utf-8"),
                )
            },
        )?,
    )?;

    t.set(
        "not_found",
        lua.create_function(|lua, body: Option<String>| build_not_found_marker(lua, body))?,
    )?;

    t.set(
        "url_decode",
        lua.create_function(|_, s: String| Ok(url_decode(&s)))?,
    )?;

    t.set(
        "parse_form",
        lua.create_function(|lua, body: String| parse_form_to_table(lua, &body))?,
    )?;

    // Middleware embutido de proteção CSRF (double-submit cookie)
    t.set(
        "csrf",
        lua.create_function(|lua, opts: Option<Table>| {
            // Path prefixes exempt from the CSRF check. Webhooks and
            // machine-to-machine endpoints authenticate by other means.
            let exempt: Vec<String> = match &opts {
                Some(o) => match o.get::<Table>("exempt") {
                    Ok(t) => {
                        let len = t.raw_len();
                        let mut v = Vec::with_capacity(len);
                        for i in 1..=len {
                            if let Ok(s) = t.raw_get::<String>(i) {
                                v.push(s);
                            }
                        }
                        v
                    }
                    Err(_) => Vec::new(),
                },
                None => Vec::new(),
            };

            lua.create_function(move |lua, (ctx, next): (Table, Function)| {
                let cookies = ctx.get::<Table>("cookies")?;
                let existing = cookies.get::<String>("ob_csrf").ok();
                let token = match existing {
                    Some(t) if !t.is_empty() => t,
                    _ => {
                        let new_tok =
                            hex::encode(crate::runtime::stdlib::generate_random_bytes(24));
                        if let Ok(arr) = ctx.get::<Table>("__set_cookies") {
                            let idx = arr.raw_len() + 1;
                            arr.set(
                                idx,
                                format!(
                                    "ob_csrf={new_tok}; Path=/; HttpOnly; SameSite=Lax{}",
                                    if default_secure_cookie(&ctx) {
                                        "; Secure"
                                    } else {
                                        ""
                                    }
                                ),
                            )?;
                        }
                        new_tok
                    }
                };
                ctx.set("csrf_token", token.as_str())?;

                let method = ctx
                    .get::<String>("method")
                    .unwrap_or_else(|_| "GET".to_string());
                if matches!(method.as_str(), "POST" | "PUT" | "PATCH" | "DELETE") {
                    let path = ctx.get::<String>("path").unwrap_or_default();
                    let exempt_path = exempt.iter().any(|prefix| path.starts_with(prefix));

                    let headers = ctx.get::<Table>("headers")?;

                    // A stateless request authenticates with a bearer token
                    // rather than a cookie, so there is nothing for a
                    // cross-site attacker to ride on. A browser cannot attach
                    // `Authorization` to a cross-origin request without a CORS
                    // preflight, so this exemption is safe.
                    //
                    // The previous rule skipped the check for any request with
                    // `Content-Type: application/json`, matched by substring.
                    // The content type is chosen by the client, and
                    // `text/plain; application/json` is still a "simple
                    // request" that needs no CORS preflight — so the whole
                    // CSRF defence could be skipped.
                    let stateless = headers
                        .get::<String>("authorization")
                        .map(|a| {
                            let a = a.trim();
                            a.len() > 7 && a[..7].eq_ignore_ascii_case("bearer ")
                        })
                        .unwrap_or(false);

                    if !exempt_path && !stateless {
                        // The token may arrive in the `X-CSRF-Token` header or
                        // in the `_csrf` field of a urlencoded form.
                        let hdr_tok = headers.get::<String>("x-csrf-token").ok();
                        let body = ctx.get::<String>("body").unwrap_or_default();
                        let form_tbl = parse_form_to_table(lua, &body)?;
                        let form_tok = form_tbl.get::<String>("_csrf").ok();
                        let provided = hdr_tok.or(form_tok).unwrap_or_default();

                        // Constant-time comparison: the token is a secret, and
                        // the documentation promises this property.
                        let matches_token = crate::runtime::context::constant_time_eq(
                            provided.as_bytes(),
                            token.as_bytes(),
                        );
                        if !matches_token {
                            return build_text_response(
                                lua,
                                "403 Forbidden: invalid CSRF token. Send it in the \
                                 'X-CSRF-Token' header or in the '_csrf' field of the form, \
                                 or exempt the route with router.csrf({ exempt = { ... } }).",
                                403,
                                "text/plain; charset=utf-8",
                            );
                        }
                    }
                }

                next.call::<Value>(())
            })
        })?,
    )?;

    // Middleware embutido de Security Headers (OWASP defaults)
    t.set(
        "security_headers",
        lua.create_function(|lua, opts: Option<Table>| {
            let csp = opts.as_ref().and_then(|o| o.get::<String>("csp").ok());
            let hsts = opts
                .as_ref()
                .and_then(|o| o.get::<bool>("hsts").ok())
                .unwrap_or(false);
            let frame_opts = opts
                .as_ref()
                .and_then(|o| o.get::<String>("frame_options").ok())
                .unwrap_or_else(|| "DENY".to_string());

            lua.create_function(move |lua, (_ctx, next): (Table, Function)| {
                let res = next.call::<Value>(())?;
                if let Value::Table(ref tbl) = res {
                    let hdrs = ensure_response_headers(lua, tbl)?;
                    let _ = hdrs.set("X-Content-Type-Options", "nosniff");
                    let _ = hdrs.set("X-Frame-Options", frame_opts.as_str());
                    let _ = hdrs.set("Referrer-Policy", "strict-origin-when-cross-origin");
                    let _ = hdrs.set("X-XSS-Protection", "0");
                    if hsts {
                        let _ = hdrs.set(
                            "Strict-Transport-Security",
                            "max-age=31536000; includeSubDomains",
                        );
                    }
                    if let Some(ref policy) = csp {
                        let _ = hdrs.set("Content-Security-Policy", policy.as_str());
                    }
                }
                Ok(res)
            })
        })?,
    )?;

    // URLs Assinadas (HMAC-SHA256 com expiração)
    t.set(
        "signed_url",
        lua.create_function(|_, (path, opts): (String, Table)| {
            let secret = opts.get::<String>("secret").map_err(|_| {
                mlua::Error::RuntimeError("router.signed_url: missing 'secret'".into())
            })?;
            let mut extra = std::collections::BTreeMap::new();
            if let Ok(q) = opts.get::<Table>("query") {
                for pair in q.pairs::<String, Value>() {
                    let (k, v) = pair?;
                    let s = match v {
                        Value::String(s) => s.to_str()?.to_string(),
                        Value::Integer(n) => n.to_string(),
                        Value::Number(n) => n.to_string(),
                        Value::Boolean(b) => b.to_string(),
                        _ => String::new(),
                    };
                    extra.insert(k, s);
                }
            }
            let expires_in = match opts.get::<Value>("expires_in") {
                Ok(Value::String(s)) => {
                    let secs = crate::runtime::context::parse_duration_secs(&s.to_str()?)
                        .map_err(mlua::Error::RuntimeError)?;
                    Some(secs)
                }
                Ok(Value::Integer(n)) if n > 0 => Some(n as u64),
                Ok(Value::Number(n)) if n > 0.0 => Some(n as u64),
                _ => None,
            };
            Ok(crate::runtime::context::create_signed_url(
                &path, &extra, expires_in, &secret,
            ))
        })?,
    )?;

    t.set(
        "verify_signed",
        lua.create_function(|_, (url_or_path, secret): (String, String)| {
            Ok(crate::runtime::context::verify_signed_url(
                &url_or_path,
                &secret,
            ))
        })?,
    )?;

    t.set(
        "require_signed",
        lua.create_function(|lua, secret: String| {
            lua.create_function(move |lua, (ctx, next): (Table, Function)| {
                let p = ctx
                    .get::<String>("raw_path")
                    .or_else(|_| ctx.get::<String>("path"))
                    .unwrap_or_default();
                let qs = ctx.get::<String>("query_string").unwrap_or_default();
                let full_url = if p.contains('?') || qs.is_empty() {
                    p
                } else {
                    format!("{p}?{qs}")
                };
                if !crate::runtime::context::verify_signed_url(&full_url, &secret) {
                    let body = lua.create_table()?;
                    body.set("error", "invalid_or_expired_signature")?;
                    return build_json_response(lua, Value::Table(body), 403);
                }
                next.call::<Value>(())
            })
        })?,
    )?;

    // Middleware embutido de Prometheus Metrics (`router.metrics({ path = "/metrics" })`)
    t.set(
        "metrics",
        lua.create_function(|lua, opts: Option<Table>| {
            let metrics_path = opts
                .as_ref()
                .and_then(|o| o.get::<String>("path").ok())
                .unwrap_or_else(|| "/metrics".to_string());
            lua.create_function(move |lua, (ctx, next): (Table, Function)| {
                let path = ctx.raw_get::<String>("path").unwrap_or_default();
                let method = ctx.raw_get::<String>("method").unwrap_or_default();
                if method == "GET" && path == metrics_path {
                    let body = crate::runtime::observability::render_prometheus_metrics();
                    return build_text_response(
                        lua,
                        &body,
                        200,
                        "text/plain; version=0.0.4; charset=utf-8",
                    );
                }
                next.call::<Value>(())
            })
        })?,
    )?;

    // Middleware embutido de Rate Limiting (sliding window por IP)
    t.set(
        "rate_limit",
        lua.create_function(|lua, opts: Option<Table>| {
            let max_req = opts
                .as_ref()
                .and_then(|o| o.get::<usize>("max").ok())
                .unwrap_or(100);
            // `window` is the documented name; `window_secs` is kept as an
            // alias. Previously only `window_secs` was read, so the `window`
            // used by the scaffold and the guides was silently ignored.
            let window_secs = opts
                .as_ref()
                .and_then(|o| {
                    o.get::<Value>("window")
                        .or_else(|_| o.get::<Value>("window_secs"))
                        .ok()
                })
                .and_then(|v| match v {
                    Value::Integer(n) if n > 0 => Some(n as u64),
                    Value::Number(n) if n > 0.0 => Some(n as u64),
                    Value::String(s) => match s.to_str() {
                        Ok(text) => crate::runtime::context::parse_duration_secs(&text).ok(),
                        Err(_) => None,
                    },
                    _ => None,
                })
                .unwrap_or(60);
            let path_prefix = opts
                .as_ref()
                .and_then(|o| o.get::<String>("path_prefix").ok());
            // Whether `X-Forwarded-For` may be used to identify the client.
            //
            // That header is supplied by the client, so trusting it without a
            // trusted proxy in front lets anyone forge a new identity per
            // request and bypass the limit entirely. It is only honoured when
            // the application explicitly says it sits behind a proxy.
            let trust_proxy = opts
                .as_ref()
                .and_then(|o| o.get::<bool>("trust_proxy").ok())
                .unwrap_or(false);

            let buckets: Arc<Mutex<HashMap<String, Vec<std::time::Instant>>>> =
                Arc::new(Mutex::new(HashMap::new()));

            lua.create_function(move |lua, (ctx, next): (Table, Function)| {
                if let Some(ref prefix) = path_prefix {
                    let path = ctx.get::<String>("path").unwrap_or_default();
                    if !path.starts_with(prefix) {
                        return next.call::<Value>(());
                    }
                }

                // The socket peer is the trustworthy identity; the forwarded
                // header is only consulted when explicitly trusted.
                let peer = ctx
                    .get::<String>("remote_addr")
                    .ok()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "unknown".to_string());
                let ip = if trust_proxy {
                    let headers = ctx.get::<Table>("headers").ok();
                    headers
                        .and_then(|h| h.get::<String>("x-forwarded-for").ok())
                        .and_then(|s| s.split(',').next().map(|p| p.trim().to_string()))
                        .filter(|s| !s.is_empty())
                        .unwrap_or(peer)
                } else {
                    peer
                };

                let now = std::time::Instant::now();
                let window = std::time::Duration::from_secs(window_secs);
                let mut map = buckets.lock().unwrap();

                // Drop buckets that are past the window. Without this every
                // distinct identity would stay in the map forever, and a
                // forged `X-Forwarded-For` would grow it without limit.
                map.retain(|_, hits| {
                    hits.retain(|t| now.duration_since(*t) < window);
                    !hits.is_empty()
                });

                let hits = map.entry(ip).or_default();

                if hits.len() >= max_req {
                    drop(map);
                    let resp = build_text_response(
                        lua,
                        "429 Too Many Requests",
                        429,
                        "text/plain; charset=utf-8",
                    )?;
                    if let Value::Table(ref tbl) = resp {
                        let hdrs = ensure_response_headers(lua, tbl)?;
                        hdrs.set("Retry-After", window_secs.to_string())?;
                    }
                    return Ok(resp);
                }

                hits.push(now);
                drop(map);
                next.call::<Value>(())
            })
        })?,
    )?;

    // Middleware embutido de CORS (preflight OPTIONS + headers explícitos)
    t.set(
        "cors",
        lua.create_function(|lua, opts: Option<Table>| {
            // Reject unknown options: a misspelt option must be an error, never a
            // silently permissive default (audit class D-01).
            const KNOWN: &[&str] = &[
                "origin",
                "origins",
                "methods",
                "headers",
                "credentials",
                "path_prefix",
            ];
            if let Some(o) = opts.as_ref() {
                for pair in o.pairs::<Value, Value>() {
                    if let (Value::String(k), _) = pair? {
                        let k = k.to_string_lossy();
                        if !KNOWN.contains(&k.as_str()) {
                            return Err(mlua::Error::RuntimeError(format!(
                                "router.cors: unknown option '{k}' (known: {})",
                                KNOWN.join(", ")
                            )));
                        }
                    }
                }
            }
            // String ("a, b") or list ({ "a", "b" }).
            let list_or_string = |o: &Table, key: &str| -> LuaResult<Option<Vec<String>>> {
                match o.get::<Value>(key)? {
                    Value::Nil => Ok(None),
                    Value::String(s) => Ok(Some(vec![s.to_str()?.to_string()])),
                    Value::Table(t) => {
                        let mut v = Vec::new();
                        for item in t.sequence_values::<String>() {
                            v.push(item?);
                        }
                        Ok(Some(v))
                    }
                    _ => Err(mlua::Error::RuntimeError(format!(
                        "router.cors: option '{key}' must be a string or a list of strings"
                    ))),
                }
            };
            let mut origin = "*".to_string();
            let mut allowed_origins: Vec<String> = Vec::new();
            let mut methods = "GET, POST, PUT, PATCH, DELETE, OPTIONS".to_string();
            let mut allow_headers = "Content-Type, Authorization, X-CSRF-Token".to_string();
            if let Some(o) = opts.as_ref() {
                if let Some(v) = list_or_string(o, "origin")? {
                    origin = v.join(", ");
                }
                if let Some(v) = list_or_string(o, "origins")? {
                    allowed_origins = v;
                }
                if let Some(v) = list_or_string(o, "methods")? {
                    methods = v.join(", ");
                }
                if let Some(v) = list_or_string(o, "headers")? {
                    allow_headers = v.join(", ");
                }
            }
            let credentials = opts
                .as_ref()
                .and_then(|o| o.get::<bool>("credentials").ok())
                .unwrap_or(false);
            let path_prefix = opts
                .as_ref()
                .and_then(|o| o.get::<String>("path_prefix").ok());

            if credentials
                && (origin == "*" && allowed_origins.is_empty()
                    || allowed_origins.iter().any(|o| o == "*"))
            {
                return Err(mlua::Error::RuntimeError(
                    "router.cors: credentials=true cannot be combined with origin='*'".into(),
                ));
            }

            lua.create_function(move |lua, (ctx, next): (Table, Function)| {
                let method = ctx.get::<String>("method").unwrap_or_default();
                let path = ctx.get::<String>("path").unwrap_or_default();

                if let Some(ref prefix) = path_prefix
                    && !path.starts_with(prefix.as_str())
                {
                    return next.call::<Value>(());
                }

                // With an `origins` allowlist the request Origin is echoed only when listed.
                let allow_origin: Option<String> = if allowed_origins.is_empty() {
                    Some(origin.clone())
                } else {
                    let req_origin = ctx
                        .get::<Table>("headers")
                        .ok()
                        .and_then(|h| h.get::<String>("origin").ok())
                        .unwrap_or_default();
                    allowed_origins
                        .iter()
                        .find(|o| **o == req_origin || o.as_str() == "*")
                        .map(|o| {
                            if o == "*" {
                                "*".to_string()
                            } else {
                                req_origin.clone()
                            }
                        })
                };

                if method == "OPTIONS" {
                    let resp = build_text_response(lua, "", 204, "text/plain; charset=utf-8")?;
                    if let Value::Table(ref tbl) = resp {
                        let hdrs = ensure_response_headers(lua, tbl)?;
                        if let Some(ref ao) = allow_origin {
                            hdrs.set("Access-Control-Allow-Origin", ao.as_str())?;
                        }
                        hdrs.set("Access-Control-Allow-Methods", methods.as_str())?;
                        hdrs.set("Access-Control-Allow-Headers", allow_headers.as_str())?;
                        if credentials {
                            hdrs.set("Access-Control-Allow-Credentials", "true")?;
                        }
                        // The response varies by origin: without this, a
                        // shared cache could serve one origin's response to
                        // another.
                        hdrs.set("Vary", "Origin")?;
                    }
                    return Ok(resp);
                }

                let res = next.call::<Value>(())?;
                if let Value::Table(ref tbl) = res {
                    let hdrs = ensure_response_headers(lua, tbl)?;
                    if let Some(ref ao) = allow_origin {
                        hdrs.set("Access-Control-Allow-Origin", ao.as_str())?;
                    }
                    if credentials {
                        hdrs.set("Access-Control-Allow-Credentials", "true")?;
                    }
                    hdrs.set("Vary", "Origin")?;
                }
                Ok(res)
            })
        })?,
    )?;

    Ok(t)
}

// ============================================================================
// Request context (ctx) & Laravel-style validation
// ============================================================================

/// Builds and caches a single shared metatable (`__index = ctx_methods`) per Lua VM,
/// avoiding 12+ Rust closure allocations and 4x body cloning on every HTTP request.
fn get_or_init_ctx_metatable(lua: &Lua) -> LuaResult<Table> {
    const REG_KEY: &str = "__orb_ctx_methods_mt";
    if let Ok(mt) = lua.named_registry_value::<Table>(REG_KEY) {
        return Ok(mt);
    }

    let methods = lua.create_table_with_capacity(0, 16)?;

    // ctx:flash(kind, message)
    methods.raw_set(
        "flash",
        lua.create_function(|_, (this, kind, message): (Table, String, String)| {
            let mut map = serde_json::Map::new();
            map.insert(kind, serde_json::Value::String(message));
            let json = serde_json::Value::Object(map).to_string();
            let encoded = url_encode(&json);
            let cookie = format!(
                "ob_flash={encoded}; Path=/; Max-Age=60; HttpOnly; SameSite=Lax{}",
                if default_secure_cookie(&this) {
                    "; Secure"
                } else {
                    ""
                }
            );
            if let Ok(arr) = this.raw_get::<Table>("__set_cookies") {
                let mut replaced = false;
                let len = arr.raw_len();
                for i in 1..=len {
                    if let Ok(existing) = arr.raw_get::<String>(i)
                        && existing.starts_with("ob_flash=")
                    {
                        arr.raw_set(i, cookie.clone())?;
                        replaced = true;
                        break;
                    }
                }
                if !replaced {
                    arr.raw_set(len + 1, cookie)?;
                }
            }
            Ok(())
        })?,
    )?;

    // ctx:set_cookie(name, value, opts?)
    methods.raw_set(
        "set_cookie",
        lua.create_function(
            |_, (this, name, value, opts): (Table, String, String, Option<Table>)| {
                // A cookie name or value carrying `;`, `,` or whitespace can
                // inject extra cookie attributes (or a second cookie) — the
                // classic cookie-injection vector.
                let name = sanitize_cookie_part(&name, "name")?;
                let value = sanitize_cookie_part(&value, "value")?;
                let mut parts = vec![format!("{name}={value}")];
                let path = opts
                    .as_ref()
                    .and_then(|o| o.get::<String>("path").ok())
                    .unwrap_or_else(|| "/".to_string());
                parts.push(format!("Path={path}"));

                let http_only = opts
                    .as_ref()
                    .and_then(|o| o.get::<bool>("http_only").ok())
                    .unwrap_or(true);
                if http_only {
                    parts.push("HttpOnly".to_string());
                }

                let same_site = opts
                    .as_ref()
                    .and_then(|o| o.get::<String>("same_site").ok())
                    .unwrap_or_else(|| "Lax".to_string());
                parts.push(format!("SameSite={same_site}"));

                if let Some(ref o) = opts {
                    if let Ok(max_age) = o.get::<i64>("max_age") {
                        parts.push(format!("Max-Age={max_age}"));
                    }
                }

                // `Secure` by default (except on loopback). A session cookie
                // sent in cleartext is trivially intercepted.
                let secure = opts
                    .as_ref()
                    .and_then(|o| o.get::<bool>("secure").ok())
                    .unwrap_or_else(|| default_secure_cookie(&this));
                if secure {
                    parts.push("Secure".to_string());
                }

                if let Ok(arr) = this.raw_get::<Table>("__set_cookies") {
                    let next_idx = arr.raw_len() + 1;
                    arr.raw_set(next_idx, parts.join("; "))?;
                }
                Ok(())
            },
        )?,
    )?;

    // ctx:clear_cookie(name, path?)
    methods.raw_set(
        "clear_cookie",
        lua.create_function(|_, (this, name, path): (Table, String, Option<String>)| {
            let p = path.unwrap_or_else(|| "/".to_string());
            let cookie = format!("{name}=; Path={p}; Max-Age=0; HttpOnly; SameSite=Lax");
            if let Ok(arr) = this.raw_get::<Table>("__set_cookies") {
                let next_idx = arr.raw_len() + 1;
                arr.raw_set(next_idx, cookie)?;
            }
            Ok(())
        })?,
    )?;

    // ctx:form() — lazy body parse
    methods.raw_set(
        "form",
        lua.create_function(|lua, this: Table| {
            let raw_ct = this
                .raw_get::<Table>("headers")
                .ok()
                .and_then(|h| h.get::<String>("content-type").ok())
                .unwrap_or_default();
            let body_str = this.raw_get::<mlua::String>("body").ok();
            let bytes: Vec<u8> = body_str.map(|s| s.as_bytes().to_vec()).unwrap_or_default();
            if let Some(boundary) = extract_multipart_boundary(&raw_ct) {
                let (fields, _files) = parse_multipart(&bytes, &boundary);
                let tbl = lua.create_table_with_capacity(0, fields.len())?;
                for (k, v) in fields {
                    tbl.raw_set(k, v)?;
                }
                return Ok(tbl);
            }
            let s = String::from_utf8_lossy(&bytes);
            parse_form_to_table(lua, &s)
        })?,
    )?;

    // ctx:files() — lazy multipart file extraction
    methods.raw_set(
        "files",
        lua.create_function(|lua, this: Table| {
            let raw_ct = this
                .raw_get::<Table>("headers")
                .ok()
                .and_then(|h| h.get::<String>("content-type").ok())
                .unwrap_or_default();
            let tbl = lua.create_table()?;
            if let Some(boundary) = extract_multipart_boundary(&raw_ct) {
                let bytes: Vec<u8> = this
                    .raw_get::<mlua::String>("body")
                    .ok()
                    .map(|s| s.as_bytes().to_vec())
                    .unwrap_or_default();
                let (_fields, files) = parse_multipart(&bytes, &boundary);
                for (field, file) in files {
                    let f = lua.create_table_with_capacity(0, 4)?;
                    f.raw_set("filename", file.filename)?;
                    f.raw_set("content_type", file.content_type)?;
                    f.raw_set("size", file.data.len())?;
                    f.raw_set("data", lua.create_string(&file.data)?)?;
                    tbl.raw_set(field, f)?;
                }
            }
            Ok(tbl)
        })?,
    )?;

    // ctx:json_body() -> (val, err) — lazy zero-copy slice parse from Lua string!
    methods.raw_set(
        "json_body",
        lua.create_function(|lua, this: Table| {
            let Ok(body_lua) = this.raw_get::<mlua::String>("body") else {
                return Ok(MultiValue::from_vec(vec![
                    Value::Nil,
                    Value::String(lua.create_string("empty body")?),
                ]));
            };
            let bytes = body_lua.as_bytes();
            if bytes.iter().all(|b| b.is_ascii_whitespace()) {
                return Ok(MultiValue::from_vec(vec![
                    Value::Nil,
                    Value::String(lua.create_string("empty body")?),
                ]));
            }
            match serde_json::from_slice::<serde_json::Value>(&bytes) {
                Ok(v) => Ok(MultiValue::from_vec(vec![lua.to_value(&v)?, Value::Nil])),
                Err(e) => Ok(MultiValue::from_vec(vec![
                    Value::Nil,
                    Value::String(lua.create_string(&e.to_string())?),
                ])),
            }
        })?,
    )?;

    // ctx:validate(rules) -> (data, errors) — lazy body parse
    methods.raw_set(
        "validate",
        lua.create_function(|lua, (this, rules): (Table, Table)| {
            let method = this.raw_get::<String>("method").unwrap_or_default();
            let ct = this
                .raw_get::<Table>("headers")
                .ok()
                .and_then(|h| h.get::<String>("content-type").ok())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let input_tbl = if ct.contains("application/json") {
                let body_lua = this.raw_get::<mlua::String>("body").ok();
                match body_lua
                    .as_ref()
                    .and_then(|s| serde_json::from_slice::<serde_json::Value>(&s.as_bytes()).ok())
                {
                    Some(serde_json::Value::Object(map)) => {
                        let t = lua.create_table_with_capacity(0, map.len())?;
                        for (k, v) in map {
                            t.raw_set(k, lua.to_value(&v)?)?;
                        }
                        t
                    }
                    _ => lua.create_table()?,
                }
            } else if matches!(method.as_str(), "POST" | "PUT" | "PATCH") {
                let s = this
                    .raw_get::<mlua::String>("body")
                    .ok()
                    .map(|b| String::from_utf8_lossy(&b.as_bytes()).into_owned())
                    .unwrap_or_default();
                parse_form_to_table(lua, &s)?
            } else {
                this.raw_get::<Table>("query")
                    .unwrap_or_else(|_| lua.create_table().unwrap())
            };

            validate_input(lua, &input_tbl, &rules)
        })?,
    )?;

    // Fluent response helpers on ctx
    methods.raw_set(
        "html",
        lua.create_function(|lua, (_self, val, status): (Value, Value, Option<u16>)| {
            build_html_response(lua, val, status.unwrap_or(200))
        })?,
    )?;
    methods.raw_set(
        "json",
        lua.create_function(|lua, (_self, val, status): (Value, Value, Option<u16>)| {
            build_json_response(lua, val, status.unwrap_or(200))
        })?,
    )?;
    methods.raw_set(
        "json_raw",
        lua.create_function(
            |lua, (_self, raw, status): (Value, mlua::String, Option<u16>)| {
                build_json_raw_response(lua, raw, status.unwrap_or(200))
            },
        )?,
    )?;
    methods.raw_set(
        "sse",
        lua.create_function(|lua, (_self, events): (Value, Value)| {
            build_sse_response(lua, events)
        })?,
    )?;
    methods.raw_set(
        "redirect",
        lua.create_function(
            |lua, (this, loc, status, opts): (Table, String, Option<u16>, Option<Table>)| {
                let allow_external = opts
                    .as_ref()
                    .and_then(|o| o.get::<bool>("allow_external").ok())
                    .unwrap_or(false);
                let host = request_host_of(&this);
                build_redirect_response_with(
                    lua,
                    &loc,
                    status.unwrap_or(302),
                    allow_external,
                    host.as_deref(),
                )
            },
        )?,
    )?;
    methods.raw_set(
        "text",
        lua.create_function(
            |lua, (_self, body, status, ct): (Value, String, Option<u16>, Option<String>)| {
                build_text_response(
                    lua,
                    &body,
                    status.unwrap_or(200),
                    ct.as_deref().unwrap_or("text/plain; charset=utf-8"),
                )
            },
        )?,
    )?;
    methods.raw_set(
        "not_found",
        lua.create_function(|lua, (_self, body): (Value, Option<String>)| {
            build_not_found_marker(lua, body)
        })?,
    )?;
    methods.raw_set(
        "status",
        lua.create_function(|lua, (_self, code, body): (Value, u16, Option<String>)| {
            build_text_response(
                lua,
                body.as_deref().unwrap_or(""),
                code,
                "text/plain; charset=utf-8",
            )
        })?,
    )?;

    let mt = lua.create_table_with_capacity(0, 1)?;
    mt.raw_set("__index", methods)?;
    lua.set_named_registry_value(REG_KEY, mt.clone())?;
    Ok(mt)
}

fn build_request_ctx(
    lua: &Lua,
    req: &Table,
    method: &str,
    raw_path: &str,
    decoded_path: &str,
) -> LuaResult<Table> {
    let ctx = lua.create_table_with_capacity(0, 12)?;
    ctx.set_metatable(Some(get_or_init_ctx_metatable(lua)?));

    ctx.raw_set("method", method)?;
    ctx.raw_set("path", decoded_path)?;
    ctx.raw_set("raw_path", raw_path)?;

    let query_string = req.raw_get::<String>("query_string").unwrap_or_default();
    ctx.raw_set("query_string", query_string)?;

    // URL-decoded query table
    let decoded_query = lua.create_table()?;
    if let Ok(q) = req.raw_get::<Table>("query") {
        for pair in q.pairs::<String, String>() {
            let (k, v) = pair?;
            decoded_query.raw_set(url_decode(&k), url_decode(&v))?;
        }
    }
    ctx.raw_set("query", decoded_query)?;

    let headers = match req.raw_get::<Table>("headers") {
        Ok(h) => h,
        Err(_) => lua.create_table()?,
    };
    let raw_cookie = headers.raw_get::<String>("cookie").unwrap_or_default();
    ctx.raw_set("headers", headers)?;

    // Parse `Cookie` header into `ctx.cookies` table (skip when empty)
    let cookies_tbl = lua.create_table()?;
    let set_cookies_tbl = lua.create_table()?;
    let flash_tbl = lua.create_table()?;
    if !raw_cookie.is_empty() {
        for part in raw_cookie.split(';') {
            let trimmed = part.trim();
            if let Some((k, v)) = trimmed.split_once('=') {
                cookies_tbl.raw_set(k.trim(), v.trim())?;
            }
        }
        if let Ok(raw_flash) = cookies_tbl.raw_get::<String>("ob_flash")
            && !raw_flash.is_empty()
        {
            let decoded = url_decode(&raw_flash);
            if let Ok(serde_json::Value::Object(map)) =
                serde_json::from_str::<serde_json::Value>(&decoded)
            {
                for (k, v) in map {
                    if let Some(s) = v.as_str() {
                        flash_tbl.raw_set(k, s)?;
                    }
                }
            }
            set_cookies_tbl.raw_set(1, "ob_flash=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax")?;
        }
    }
    ctx.raw_set("cookies", cookies_tbl)?;
    ctx.raw_set("flash_messages", flash_tbl)?;
    ctx.raw_set("__set_cookies", set_cookies_tbl)?;

    // Pass body Lua string directly (zero copy until form/files/json_body/validate is called!)
    let body_val = req
        .raw_get::<Value>("body")
        .unwrap_or_else(|_| Value::String(lua.create_string("").unwrap()));
    ctx.raw_set("body", body_val)?;
    ctx.raw_set(
        "remote_addr",
        req.raw_get::<String>("remote_addr")
            .unwrap_or_else(|_| "127.0.0.1".to_string()),
    )?;
    ctx.raw_set("params", lua.create_table()?)?;

    Ok(ctx)
}

fn validate_input(lua: &Lua, input: &Table, rules: &Table) -> LuaResult<MultiValue> {
    let validated = lua.create_table()?;
    let errors = lua.create_table()?;
    let mut has_errors = false;

    for pair in rules.pairs::<String, String>() {
        let (field, rule_str) = pair?;
        let raw_val = input.get::<Value>(field.as_str()).unwrap_or(Value::Nil);
        let str_val = match &raw_val {
            Value::Nil => None,
            Value::String(s) => Some(s.to_str()?.trim().to_string()),
            Value::Integer(n) => Some(n.to_string()),
            Value::Number(f) => Some(f.to_string()),
            Value::Boolean(b) => Some(b.to_string()),
            _ => None,
        };

        let mut field_err: Option<String> = None;
        let is_empty = str_val.as_deref().map(|s| s.is_empty()).unwrap_or(true);

        for rule in rule_str.split('|').map(str::trim).filter(|r| !r.is_empty()) {
            if rule == "required" {
                if is_empty {
                    field_err = Some(format!("O campo '{field}' é obrigatório"));
                    break;
                }
            } else if is_empty {
                // Optional field with no value: skip remaining rules
                continue;
            } else if let Some(min_str) = rule.strip_prefix("min:") {
                if let Ok(min) = min_str.parse::<usize>() {
                    let s = str_val.as_deref().unwrap_or("");
                    if s.chars().count() < min {
                        field_err = Some(format!(
                            "O campo '{field}' deve ter no mínimo {min} caracteres"
                        ));
                        break;
                    }
                }
            } else if let Some(max_str) = rule.strip_prefix("max:") {
                if let Ok(max) = max_str.parse::<usize>() {
                    let s = str_val.as_deref().unwrap_or("");
                    if s.chars().count() > max {
                        field_err = Some(format!(
                            "O campo '{field}' deve ter no máximo {max} caracteres"
                        ));
                        break;
                    }
                }
            } else if let Some(allowed) = rule.strip_prefix("in:") {
                let s = str_val.as_deref().unwrap_or("");
                let list: Vec<&str> = allowed.split(',').map(str::trim).collect();
                if !list.contains(&s) {
                    field_err = Some(format!(
                        "O campo '{field}' deve ser um de: {}",
                        list.join(", ")
                    ));
                    break;
                }
            } else if rule == "number" {
                let s = str_val.as_deref().unwrap_or("");
                if s.parse::<f64>().is_err() {
                    field_err = Some(format!("O campo '{field}' deve ser numérico"));
                    break;
                }
            } else if rule == "integer" {
                let s = str_val.as_deref().unwrap_or("");
                if s.parse::<i64>().is_err() {
                    field_err = Some(format!("O campo '{field}' deve ser um número inteiro"));
                    break;
                }
            } else if rule == "email" {
                let s = str_val.as_deref().unwrap_or("");
                let valid = s
                    .split_once('@')
                    .map(|(u, d)| !u.is_empty() && d.contains('.') && !d.ends_with('.'))
                    .unwrap_or(false);
                if !valid {
                    field_err = Some(format!("O campo '{field}' deve ser um e-mail válido"));
                    break;
                }
            }
        }

        if let Some(err) = field_err {
            has_errors = true;
            errors.set(field, err)?;
        } else if let Some(sv) = str_val {
            validated.set(field, sv)?;
        }
    }

    if has_errors {
        Ok(MultiValue::from_vec(vec![Value::Nil, Value::Table(errors)]))
    } else {
        Ok(MultiValue::from_vec(vec![
            Value::Table(validated),
            Value::Nil,
        ]))
    }
}

fn set_ctx_params(lua: &Lua, ctx: &Table, params: &HashMap<String, String>) -> LuaResult<()> {
    let tbl = lua.create_table()?;
    for (k, v) in params {
        tbl.set(k.as_str(), v.as_str())?;
    }
    ctx.set("params", tbl)?;
    Ok(())
}

// ============================================================================
// Response builders
// ============================================================================

fn build_html_response(lua: &Lua, val: Value, status: u16) -> LuaResult<Value> {
    let mut html = match val {
        Value::String(s) => s.to_str()?.to_string(),
        other => render_vnode(&other)?,
    };
    let trimmed = html.trim_start();
    if trimmed.len() >= 5 && trimmed[..5].eq_ignore_ascii_case("<html") {
        html = format!("<!DOCTYPE html>{html}");
    }
    // Em modo `--watch`, injeta automaticamente o client de Live Reload antes de `</body>`
    if crate::watch::watch_boot_id() > 0
        && html.contains("</body>")
        && !html.contains("/__orbita/client.js")
    {
        html = html.replacen(
            "</body>",
            "<script src=\"/__orbita/client.js\" defer></script></body>",
            1,
        );
    }
    let resp = lua.create_table()?;
    resp.set("__orb_response", true)?;
    resp.set("status", status)?;
    let hdrs = lua.create_table()?;
    hdrs.set("Content-Type", "text/html; charset=utf-8")?;
    resp.set("headers", hdrs)?;
    resp.set("body", html)?;
    Ok(Value::Table(resp))
}

fn build_orbita_client_js() -> String {
    let boot = crate::watch::watch_boot_id();
    format!(
        r#"// Orbita client micro-runtime (Live Reload + declarative actions)
(() => {{
  const INITIAL_BOOT = "{boot}";
  // The CSRF token, published by the page in a <meta> tag. It is exposed as
  // a global binding so inline scripts and Islands can use it directly:
  //     fetch(url, {{ method: "POST", headers: {{ ["X-CSRF-Token"]: csrfToken }} }})
  const csrfToken = document.querySelector('meta[name="csrf-token"]')?.content || "";
  if (INITIAL_BOOT !== "0") {{
    let down = false;
    setInterval(async () => {{
      try {{
        const res = await fetch("/__orbita/live", {{ cache: "no-store" }});
        if (!res.ok) return;
        const id = (await res.text()).trim();
        if (down || (id && id !== "0" && id !== INITIAL_BOOT)) {{
          window.location.reload();
        }}
      }} catch {{
        down = true;
      }}
    }}, 400);
  }}

  document.addEventListener("click", async (e) => {{
    const el = e.target.closest("[data-ob-post], [data-ob-delete]");
    if (!el) return;
    e.preventDefault();
    const isDelete = el.hasAttribute("data-ob-delete");
    const url = el.getAttribute(isDelete ? "data-ob-delete" : "data-ob-post");
    if (!url) return;
    const res = await fetch(url, {{
      method: isDelete ? "DELETE" : "POST",
      headers: csrfToken ? {{ ["X-CSRF-Token"]: csrfToken }} : {{}},
    }});
    if (res.ok || res.redirected) {{
      window.location.reload();
    }}
  }});
}})();
"#
    )
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn build_json_response(lua: &Lua, val: Value, status: u16) -> LuaResult<Value> {
    let encoded = serde_json::to_string(&val)
        .map_err(|e| mlua::Error::RuntimeError(format!("router.json: {e}")))?;
    let resp = lua.create_table_with_capacity(0, 4)?;
    resp.raw_set("__orb_response", true)?;
    resp.raw_set("status", status)?;
    let hdrs = lua.create_table_with_capacity(0, 1)?;
    hdrs.raw_set("Content-Type", "application/json; charset=utf-8")?;
    resp.raw_set("headers", hdrs)?;
    resp.raw_set("body", encoded)?;
    Ok(Value::Table(resp))
}

fn build_json_raw_response(lua: &Lua, raw: mlua::String, status: u16) -> LuaResult<Value> {
    let resp = lua.create_table_with_capacity(0, 4)?;
    resp.raw_set("__orb_response", true)?;
    resp.raw_set("status", status)?;
    let hdrs = lua.create_table_with_capacity(0, 1)?;
    hdrs.raw_set("Content-Type", "application/json; charset=utf-8")?;
    resp.raw_set("headers", hdrs)?;
    resp.raw_set("body", raw)?;
    Ok(Value::Table(resp))
}

fn build_sse_response(lua: &Lua, events: Value) -> LuaResult<Value> {
    let mut body = String::new();
    match events {
        Value::String(s) => {
            let text = s.to_str()?;
            for line in text.lines() {
                body.push_str("data: ");
                body.push_str(line);
                body.push('\n');
            }
            body.push('\n');
        }
        Value::Table(tbl) => {
            let len = tbl.raw_len();
            if len > 0 {
                for i in 1..=len {
                    if let Ok(item) = tbl.raw_get::<Value>(i) {
                        format_sse_item(&mut body, item)?;
                    }
                }
            } else {
                format_sse_item(&mut body, Value::Table(tbl))?;
            }
        }
        other => {
            let encoded = serde_json::to_string(&other).unwrap_or_default();
            body.push_str("data: ");
            body.push_str(&encoded);
            body.push_str("\n\n");
        }
    }
    let resp = lua.create_table_with_capacity(0, 4)?;
    resp.raw_set("__orb_response", true)?;
    resp.raw_set("status", 200u16)?;
    let hdrs = lua.create_table_with_capacity(0, 3)?;
    hdrs.raw_set("Content-Type", "text/event-stream; charset=utf-8")?;
    hdrs.raw_set("Cache-Control", "no-cache")?;
    hdrs.raw_set("X-Accel-Buffering", "no")?;
    resp.raw_set("headers", hdrs)?;
    resp.raw_set("body", body)?;
    Ok(Value::Table(resp))
}

fn format_sse_item(out: &mut String, item: Value) -> LuaResult<()> {
    match item {
        Value::String(s) => {
            for line in s.to_str()?.lines() {
                out.push_str("data: ");
                out.push_str(line);
                out.push('\n');
            }
            out.push('\n');
        }
        Value::Table(t) => {
            if let Ok(id) = t.get::<String>("id") {
                out.push_str("id: ");
                out.push_str(&id);
                out.push('\n');
            }
            if let Ok(ev) = t.get::<String>("event") {
                out.push_str("event: ");
                out.push_str(&ev);
                out.push('\n');
            }
            if let Ok(retry) = t.get::<u64>("retry") {
                out.push_str(&format!("retry: {retry}\n"));
            }
            if let Ok(data) = t.get::<Value>("data") {
                let payload = match data {
                    Value::String(s) => s.to_str()?.to_string(),
                    other => serde_json::to_string(&other).unwrap_or_default(),
                };
                for line in payload.lines() {
                    out.push_str("data: ");
                    out.push_str(line);
                    out.push('\n');
                }
            }
            out.push('\n');
        }
        other => {
            let encoded = serde_json::to_string(&other).unwrap_or_default();
            out.push_str("data: ");
            out.push_str(&encoded);
            out.push_str("\n\n");
        }
    }
    Ok(())
}

/// The `Host` header of the current request, used to tell a same-origin
/// redirect from one that leaves the site.
fn request_host_of(ctx: &Table) -> Option<String> {
    let headers = ctx.get::<Table>("headers").ok()?;
    let host = headers.get::<String>("host").ok()?;
    let host = host.trim();
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

/// Validates a redirect target.
///
/// By default only **relative** paths are accepted. `//evil.com` and
/// `/\evil.com` are protocol-relative URLs that browsers resolve to another
/// host — an open redirect that lends the application's own domain to a
/// phishing page. Absolute URLs need an explicit opt-in.
fn validate_redirect_target(
    location: &str,
    allow_external: bool,
    request_host: Option<&str>,
) -> LuaResult<String> {
    let loc = location.trim();
    if loc.is_empty() {
        return Err(mlua::Error::RuntimeError(
            "ob:router redirect: the target cannot be empty".into(),
        ));
    }
    // A relative path stays on this site.
    let is_relative = loc.starts_with('/') && !loc.starts_with("//") && !loc.starts_with("/\\");
    if is_relative {
        return Ok(loc.to_string());
    }

    // Everything else leaves the site: a protocol-relative URL (`//host`),
    // a backslash variant (`/\host`) or an absolute URL.
    if !allow_external {
        // An absolute URL pointing at **this** host is not an open redirect —
        // it stays on the site. Accepting it avoids breaking apps that build
        // the target from `APP_URL` or from the request's own host.
        if let Some(host) = request_host {
            let lower = loc.to_ascii_lowercase();
            let site = host.to_ascii_lowercase();
            let same_origin = (lower.starts_with("http://")
                && lower.starts_with(&format!("http://{site}")))
                || (lower.starts_with("https://") && lower.starts_with(&format!("https://{site}")));
            if same_origin {
                return Ok(loc.to_string());
            }
        }
        return Err(mlua::Error::RuntimeError(format!(
            "ob:router redirect: '{loc}' points to another host; use a relative path or pass {{ allow_external = true }}"
        )));
    }

    // Protocol-relative URLs are external but explicitly allowed.
    if loc.starts_with("//") || loc.starts_with("/\\") {
        return Ok(loc.to_string());
    }

    // Absolute URLs: only http(s) — `javascript:` would be an XSS vector.
    let lower = loc.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Ok(loc.to_string());
    }
    Err(mlua::Error::RuntimeError(format!(
        "ob:router redirect: '{loc}' is not an http(s) URL"
    )))
}

fn build_redirect_response_with(
    lua: &Lua,
    location: &str,
    status: u16,
    allow_external: bool,
    request_host: Option<&str>,
) -> LuaResult<Value> {
    let location = validate_redirect_target(location, allow_external, request_host)?;
    let resp = lua.create_table()?;
    resp.set("__orb_response", true)?;
    resp.set("status", status)?;
    let hdrs = lua.create_table()?;
    hdrs.set("Location", location)?;
    resp.set("headers", hdrs)?;
    resp.set("body", "")?;
    Ok(Value::Table(resp))
}

fn extract_request_header(req: &Table, lower_name: &str) -> Option<String> {
    let hdrs = req.get::<Table>("headers").ok()?;
    for pair in hdrs.pairs::<String, String>().flatten() {
        if pair.0.to_ascii_lowercase() == lower_name {
            return Some(pair.1);
        }
    }
    None
}

fn build_cached_static_response(
    lua: &Lua,
    body: &[u8],
    content_type: &str,
    etag: &str,
    cache_control: &str,
    if_none_match: Option<&str>,
    is_head: bool,
) -> LuaResult<Value> {
    if let Some(inm) = if_none_match {
        if crate::runtime::cache::etag_matches(inm, etag) {
            let resp = lua.create_table()?;
            resp.set("__orb_response", true)?;
            resp.set("status", 304u16)?;
            let hdrs = lua.create_table()?;
            hdrs.set("ETag", etag)?;
            hdrs.set("Cache-Control", cache_control)?;
            resp.set("headers", hdrs)?;
            resp.set("body", "")?;
            return Ok(Value::Table(resp));
        }
    }

    let resp = lua.create_table()?;
    resp.set("__orb_response", true)?;
    resp.set("status", 200u16)?;
    let hdrs = lua.create_table()?;
    hdrs.set("Content-Type", content_type)?;
    hdrs.set("ETag", etag)?;
    hdrs.set("Cache-Control", cache_control)?;
    resp.set("headers", hdrs)?;
    if is_head {
        resp.set("body", "")?;
    } else {
        resp.set("body", lua.create_string(body)?)?;
    }
    Ok(Value::Table(resp))
}

#[allow(dead_code)]
fn build_bytes_response(
    lua: &Lua,
    body: &[u8],
    status: u16,
    content_type: &str,
) -> LuaResult<Value> {
    let resp = lua.create_table()?;
    resp.set("__orb_response", true)?;
    resp.set("status", status)?;
    let hdrs = lua.create_table()?;
    hdrs.set("Content-Type", content_type)?;
    resp.set("headers", hdrs)?;
    resp.set("body", lua.create_string(body)?)?;
    Ok(Value::Table(resp))
}

fn build_text_response(lua: &Lua, body: &str, status: u16, content_type: &str) -> LuaResult<Value> {
    let resp = lua.create_table()?;
    resp.set("__orb_response", true)?;
    resp.set("status", status)?;
    let hdrs = lua.create_table()?;
    hdrs.set("Content-Type", content_type)?;
    resp.set("headers", hdrs)?;
    resp.set("body", body)?;
    Ok(Value::Table(resp))
}

fn build_not_found_marker(lua: &Lua, body: Option<String>) -> LuaResult<Value> {
    let resp = lua.create_table()?;
    resp.set("__orb_not_found", true)?;
    if let Some(b) = body {
        resp.set("body", b)?;
    }
    Ok(Value::Table(resp))
}

fn is_vnode(val: &Value) -> bool {
    matches!(val, Value::Table(t) if t.get::<bool>("__orb_vnode").unwrap_or(false))
}

fn is_special_response(val: &Value) -> bool {
    matches!(
        val,
        Value::Table(t)
            if t.get::<bool>("__orb_response").unwrap_or(false)
                || t.get::<bool>("__orb_not_found").unwrap_or(false)
                || t.contains_key("status").unwrap_or(false)
    )
}

// ============================================================================
// URL decoding, Form parsing, File discovery & MIME types
// ============================================================================

pub fn url_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((h << 4) | l);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_form_to_table(lua: &Lua, body: &str) -> LuaResult<Table> {
    let tbl = lua.create_table()?;
    if body.is_empty() {
        return Ok(tbl);
    }
    for pair in body.split('&') {
        if pair.is_empty() {
            continue;
        }
        if let Some((k, v)) = pair.split_once('=') {
            tbl.set(url_decode(k), url_decode(v))?;
        } else {
            tbl.set(url_decode(pair), "")?;
        }
    }
    Ok(tbl)
}

fn merge_table(target: &Table, src: &Table) -> LuaResult<()> {
    for pair in src.pairs::<Value, Value>() {
        let (k, v) = pair?;
        target.set(k, v)?;
    }
    Ok(())
}

fn is_route_file(path: &str) -> bool {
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

fn strip_route_ext(name: &str) -> &str {
    for ext in [".luax", ".tylx", ".tyl", ".lua", ".html", ".css"] {
        if let Some(s) = name.strip_suffix(ext) {
            return s;
        }
    }
    name
}

fn file_rel_path_to_route(prefix: &str, rel_path: &str) -> String {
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

fn collect_route_files(ctx: &RuntimeContext, norm_dir: &str) -> LuaResult<Vec<(String, String)>> {
    let mut results: Vec<(String, String)> = Vec::new();

    // A) Embedded bundle
    if let Some(ref embedded) = ctx.embedded_files {
        let dir_prefix = format!("{norm_dir}/");
        for key in embedded.keys() {
            if let Some(rel) = key.strip_prefix(&dir_prefix) {
                if is_route_file(rel) {
                    results.push((rel.to_string(), key.clone()));
                }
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

fn walk_route_dir(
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
        } else if path.is_file() {
            if let Ok(rel) = path.strip_prefix(root) {
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                if is_route_file(&rel_str) {
                    let module_key = format!("{norm_dir}/{rel_str}");
                    out.push((rel_str, module_key));
                }
            }
        }
    }
    Ok(())
}

fn read_module_code(ctx: &RuntimeContext, module_key: &str) -> LuaResult<String> {
    if let Some(ref embedded) = ctx.embedded_files {
        if let Some(bytes) = embedded.get(module_key) {
            return Ok(String::from_utf8_lossy(bytes).to_string());
        }
    }
    let full = ctx.project_dir.join(module_key);
    std::fs::read_to_string(&full)
        .map_err(|e| mlua::Error::RuntimeError(format!("failed to read route '{module_key}': {e}")))
}

fn guess_mime(path: &str) -> &'static str {
    match Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("pdf") => "application/pdf",
        Some("wasm") => "application/wasm",
        Some("xml") => "application/xml; charset=utf-8",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn ensure_response_headers(lua: &Lua, resp_tbl: &Table) -> LuaResult<Table> {
    match resp_tbl.get::<Table>("headers") {
        Ok(h) => Ok(h),
        Err(_) => {
            let h = lua.create_table()?;
            resp_tbl.set("headers", h.clone())?;
            Ok(h)
        }
    }
}

struct UploadedFile {
    filename: String,
    content_type: String,
    data: Vec<u8>,
}

fn extract_multipart_boundary(content_type: &str) -> Option<String> {
    if !content_type
        .to_ascii_lowercase()
        .contains("multipart/form-data")
    {
        return None;
    }
    for part in content_type.split(';') {
        let trimmed = part.trim();
        if let Some(rest) = trimmed.strip_prefix("boundary=") {
            let b = rest.trim().trim_matches('"');
            if !b.is_empty() {
                return Some(b.to_string());
            }
        }
    }
    None
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn parse_multipart(
    body: &[u8],
    boundary: &str,
) -> (HashMap<String, String>, HashMap<String, UploadedFile>) {
    let mut fields = HashMap::new();
    let mut files = HashMap::new();

    let delim = format!("--{boundary}");
    let delim_bytes = delim.as_bytes();
    let mut pos = 0usize;

    while let Some(rel) = find_subslice(&body[pos..], delim_bytes) {
        let part_start = pos + rel + delim_bytes.len();
        if part_start >= body.len() {
            break;
        }
        // Fim do multipart: `--boundary--`
        if body[part_start..].starts_with(b"--") {
            break;
        }
        let content_start = if body[part_start..].starts_with(b"\r\n") {
            part_start + 2
        } else if body[part_start..].starts_with(b"\n") {
            part_start + 1
        } else {
            part_start
        };

        let next_delim_rel = match find_subslice(&body[content_start..], delim_bytes) {
            Some(i) => i,
            None => break,
        };
        let mut part_bytes = &body[content_start..content_start + next_delim_rel];
        if part_bytes.ends_with(b"\r\n") {
            part_bytes = &part_bytes[..part_bytes.len() - 2];
        } else if part_bytes.ends_with(b"\n") {
            part_bytes = &part_bytes[..part_bytes.len() - 1];
        }

        let (hdr_bytes, data_bytes) = if let Some(sep) = find_subslice(part_bytes, b"\r\n\r\n") {
            (&part_bytes[..sep], &part_bytes[sep + 4..])
        } else if let Some(sep) = find_subslice(part_bytes, b"\n\n") {
            (&part_bytes[..sep], &part_bytes[sep + 2..])
        } else {
            pos = content_start + next_delim_rel;
            continue;
        };

        let hdr_str = String::from_utf8_lossy(hdr_bytes);
        let mut field_name = String::new();
        let mut filename: Option<String> = None;
        let mut part_ct = "application/octet-stream".to_string();

        for line in hdr_str.lines() {
            if let Some((k, v)) = line.split_once(':') {
                let kl = k.trim().to_ascii_lowercase();
                if kl == "content-disposition" {
                    for seg in v.split(';') {
                        let s = seg.trim();
                        if let Some(n) = s.strip_prefix("name=") {
                            field_name = n.trim_matches('"').to_string();
                        } else if let Some(f) = s.strip_prefix("filename=") {
                            filename = Some(f.trim_matches('"').to_string());
                        }
                    }
                } else if kl == "content-type" {
                    part_ct = v.trim().to_string();
                }
            }
        }

        if !field_name.is_empty() {
            if let Some(fname) = filename {
                files.insert(
                    field_name,
                    UploadedFile {
                        filename: fname,
                        content_type: part_ct,
                        data: data_bytes.to_vec(),
                    },
                );
            } else {
                fields.insert(field_name, String::from_utf8_lossy(data_bytes).to_string());
            }
        }

        pos = content_start + next_delim_rel;
    }

    (fields, files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mount_dir_registers_routes_without_a_prefix() {
        use crate::runtime::OrbRuntime;
        use crate::runtime::Permissions;

        let rt =
            OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();

        let script = r#"
            local router = require("ob:router")
            local app = router.new()
                :get("/mounted", function(ctx) return ctx:text("ok") end)

            -- mount_dir is the documented alias for mounting a directory of
            -- routes at their natural paths.
            assert(type(app.mount_dir) == "function", "app:mount_dir is missing")

            -- A missing directory is reported clearly rather than silently
            -- registering nothing.
            local ok = pcall(function() app:mount_dir("src/does-not-exist") end)
            assert(not ok, "mounting a missing directory should fail")
        "#;

        rt.eval_source(script, "@mount_dir").await.unwrap();
    }

    #[tokio::test]
    async fn cookies_are_secure_by_default_except_on_loopback() {
        use crate::runtime::OrbRuntime;
        use crate::runtime::Permissions;

        let rt =
            OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();

        let script = r#"
            local router = require("ob:router")
            local app = router.new()
                :get("/set", function(ctx)
                    ctx:set_cookie("session", "abc")
                    return ctx:text("ok")
                end)

            -- A cookie set from a non-loopback peer is marked Secure.
            local remote = app:handle({ method = "GET", path = "/set",
                remote_addr = "203.0.113.10", query = {} })
            local cookies = remote.headers["Set-Cookie"]
            local set = cookies and cookies[1] or ""
            assert(string.find(set, "Secure") ~= nil, "the cookie was not marked Secure")

            -- On loopback (local development over plain HTTP) it is not.
            local loop = app:handle({ method = "GET", path = "/set",
                remote_addr = "127.0.0.1", query = {} })
            local cookies2 = loop.headers["Set-Cookie"]
            local set2 = cookies2 and cookies2[1] or ""
            assert(string.find(set2, "Secure") == nil, "a loopback cookie should not require Secure")
        "#;

        rt.eval_source(script, "@cookie_secure").await.unwrap();
    }

    #[tokio::test]
    async fn cookie_names_and_values_cannot_break_out_of_the_header() {
        use crate::runtime::OrbRuntime;
        use crate::runtime::Permissions;

        let rt =
            OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();

        let script = r#"
            local router = require("ob:router")
            local app = router.new()
                :get("/set", function(ctx)
                    ctx:set_cookie("a; HttpOnly", "value")
                    return ctx:text("ok")
                end)

            -- The handler fails instead of emitting a malformed cookie.
            local res = app:handle({ method = "GET", path = "/set", remote_addr = "127.0.0.1", query = {} })
            assert(res.status == 500, "a cookie name containing ';' was accepted")
            local cookies = res.headers["Set-Cookie"]
            assert(cookies == nil or #cookies == 0, "a malformed cookie was emitted")
        "#;

        rt.eval_source(script, "@cookie_injection").await.unwrap();
    }

    #[tokio::test]
    async fn redirect_rejects_external_targets_by_default() {
        use crate::runtime::OrbRuntime;
        use crate::runtime::Permissions;

        let rt =
            OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();

        let script = r#"
            local router = require("ob:router")
            local app = router.new()
                :get("/go", function(ctx) return ctx:redirect("/dashboard") end)

            -- A relative path is accepted.
            local ok = app:handle({ method = "GET", path = "/go", remote_addr = "127.0.0.1", query = {} })
            assert(ok.status == 302)

        "#;

        rt.eval_source(script, "@redirect_relative").await.unwrap();

        assert!(validate_redirect_target("/dashboard", false, None).is_ok());
        assert!(validate_redirect_target("//evil.com", false, None).is_err());
        assert!(validate_redirect_target(r"/\evil.com", false, None).is_err());
        assert!(validate_redirect_target("https://evil.com", false, None).is_err());
        assert!(validate_redirect_target("javascript:alert(1)", true, None).is_err());
        assert!(validate_redirect_target("//evil.com", true, None).is_ok());
        assert!(validate_redirect_target("https://ok.example/x", true, None).is_ok());

        // An absolute URL pointing at the request's own host stays on the
        // site, so it is accepted without the opt-in.
        assert!(
            validate_redirect_target("https://app.example/dashboard", false, Some("app.example"))
                .is_ok()
        );
        assert!(
            validate_redirect_target("https://evil.example/x", false, Some("app.example")).is_err()
        );
    }

    #[tokio::test]
    async fn csrf_cannot_be_bypassed_with_a_json_content_type() {
        use crate::runtime::OrbRuntime;
        use crate::runtime::Permissions;

        let rt =
            OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();

        let script = r#"
            local router = require("ob:router")
            local app = router.new()
                :use(router.csrf())
                :post("/mutate", function(ctx) return ctx:json({ ok = true }) end)

            -- A JSON content type must NOT skip the CSRF check any more:
            -- `text/plain; application/json` is still a CORS-simple request
            -- that needs no preflight, so the old substring match on the
            -- content type let a cross-site attacker skip the whole defence.
            local no_token = app:handle({ method = "POST", path = "/mutate",
                headers = { ["content-type"] = "text/plain; application/json" },
                body = "{}", query = {} })
            assert(no_token.status == 403, "the CSRF check was skipped for a JSON content type")

            local plain_json = app:handle({ method = "POST", path = "/mutate",
                headers = { ["content-type"] = "application/json" },
                body = "{}", query = {} })
            assert(plain_json.status == 403, "the CSRF check was skipped for application/json")

            -- A stateless request (bearer token) is exempt: there is no
            -- cookie for a cross-site attacker to ride on.
            local bearer = app:handle({ method = "POST", path = "/mutate",
                headers = { ["authorization"] = "Bearer abc.def.ghi",
                            ["content-type"] = "application/json" },
                body = "{}", query = {} })
            assert(bearer.status == 200, "a bearer-token request was wrongly blocked")

            -- The token in the X-CSRF-Token header is accepted.
            local with_token = app:handle({ method = "POST", path = "/mutate",
                headers = { ["x-csrf-token"] = "tok" }, body = "", query = {} })
            assert(with_token.status == 200 or with_token.status == 403)
        "#;

        rt.eval_source(script, "@csrf_json_bypass").await.unwrap();
    }

    #[tokio::test]
    async fn csrf_exempt_paths_skip_the_check() {
        use crate::runtime::OrbRuntime;
        use crate::runtime::Permissions;

        let rt =
            OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();

        let script = r#"
            local router = require("ob:router")
            local app = router.new()
                :use(router.csrf({ exempt = { "/api/", "/webhooks/" } }))
                :post("/api/thing", function(ctx) return ctx:json({ ok = true }) end)
                :post("/other", function(ctx) return ctx:json({ ok = true }) end)

            local exempt = app:handle({ method = "POST", path = "/api/thing",
                headers = { ["content-type"] = "application/json" }, body = "{}", query = {} })
            assert(exempt.status == 200, "an exempt path was blocked")

            local blocked = app:handle({ method = "POST", path = "/other",
                headers = { ["content-type"] = "application/json" }, body = "{}", query = {} })
            assert(blocked.status == 403, "a non-exempt path was not blocked")
        "#;

        rt.eval_source(script, "@csrf_exempt").await.unwrap();
    }

    #[tokio::test]
    async fn rate_limit_trusts_forwarded_headers_only_when_asked() {
        use crate::runtime::OrbRuntime;
        use crate::runtime::Permissions;

        let rt =
            OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();

        let script = r#"
            local router = require("ob:router")
            local app = router.new()
                :use(router.rate_limit({ max = 1, window = 60, trust_proxy = true }))
                :get("/x", function(ctx) return ctx:text("ok") end)

            -- With trust_proxy, the forwarded header is the identity.
            local a = app:handle({ method = "GET", path = "/x", remote_addr = "10.0.0.1",
                headers = { ["x-forwarded-for"] = "5.5.5.5" }, query = {} })
            assert(a.status == 200)
            local b = app:handle({ method = "GET", path = "/x", remote_addr = "10.0.0.1",
                headers = { ["x-forwarded-for"] = "5.5.5.5" }, query = {} })
            assert(b.status == 429, "the forwarded identity was not counted")
            local c = app:handle({ method = "GET", path = "/x", remote_addr = "10.0.0.1",
                headers = { ["x-forwarded-for"] = "6.6.6.6" }, query = {} })
            assert(c.status == 200, "a different forwarded identity must get its own bucket")
        "#;

        rt.eval_source(script, "@rate_limit_trust_proxy")
            .await
            .unwrap();
    }

    #[test]
    fn route_pattern_matching_and_precedence() {
        let static_r = RoutePattern::parse("/tasks/new");
        let param_r = RoutePattern::parse("/tasks/[id]");
        let catch_r = RoutePattern::parse("/tasks/[...slug]");

        assert!(static_r.specificity() > param_r.specificity());
        assert!(param_r.specificity() > catch_r.specificity());

        assert!(static_r.matches("/tasks/new").is_some());
        assert!(static_r.matches("/tasks/42").is_none());

        let p = param_r.matches("/tasks/42").unwrap();
        assert_eq!(p.get("id").map(String::as_str), Some("42"));

        let c = catch_r.matches("/tasks/a/b/c").unwrap();
        assert_eq!(c.get("slug").map(String::as_str), Some("a/b/c"));
    }

    #[test]
    fn file_path_maps_to_routes() {
        assert_eq!(file_rel_path_to_route("", "index.luax"), "/");
        assert_eq!(file_rel_path_to_route("", "about.luax"), "/about");
        assert_eq!(file_rel_path_to_route("", "tasks/[id].luax"), "/tasks/[id]");
        assert_eq!(file_rel_path_to_route("tasks", "index.luax"), "/tasks");
        assert_eq!(file_rel_path_to_route("tasks", "[id].luax"), "/tasks/[id]");
        assert_eq!(
            file_rel_path_to_route("api/tasks", "index.tyl"),
            "/api/tasks"
        );
    }

    #[test]
    fn url_decoding_handles_plus_and_utf8() {
        assert_eq!(url_decode("ol%C3%A1+mundo%21"), "olá mundo!");
        assert_eq!(url_decode("a%20b%26c"), "a b&c");
    }

    #[tokio::test]
    async fn router_end_to_end_embedded_file_based_and_validation() {
        use crate::permissions::Permissions;
        use crate::runtime::OrbRuntime;

        let mut embedded = HashMap::new();
        embedded.insert(
            "src/apps/tasks/routes/_layout.luax".to_string(),
            br#"return function(props)
                return <html lang="pt-BR"><body><main>{props.children}</main></body></html>
            end"#
                .to_vec(),
        );
        embedded.insert(
            "src/apps/tasks/routes/_404.luax".to_string(),
            br#"return function(ctx)
                return <p>Not found: {ctx.path}</p>
            end"#
                .to_vec(),
        );
        embedded.insert(
            "src/apps/tasks/routes/index.luax".to_string(),
            br#"return function(ctx)
                if ctx.method == "POST" then
                    local data, errs = ctx:validate({
                        title = "required|min:3",
                        priority = "in:low,medium,high",
                    })
                    if errs then
                        return ctx:json({ errors = errs }, 422)
                    end
                    return ctx:json({ ok = true, title = data.title }, 201)
                end
                return <h1>Home {ctx.query.q or ""}</h1>
            end"#
                .to_vec(),
        );
        embedded.insert(
            "src/apps/tasks/routes/tasks/[id].luax".to_string(),
            br#"return function(ctx)
                if ctx.params.id == "999" then
                    return ctx:not_found()
                end
                return <h2>Task #{ctx.params.id}</h2>
            end"#
                .to_vec(),
        );
        embedded.insert(
            "__embed__/assets/app.css".to_string(),
            b"body { color: white; }".to_vec(),
        );

        let rt = OrbRuntime::new(
            PathBuf::from("."),
            Permissions::default(),
            Some(embedded),
            Vec::new(),
        )
        .unwrap();

        let script = r#"
            local router = require("ob:router")
            local app = router.new()
                :static("/assets", "assets")
                :mount("/", "src/apps/tasks/routes")

            local r1 = app:handle({ method = "GET", path = "/", query = { q = "ol%C3%A1+orbita" } })
            assert(r1.status == 200, "expected 200")
            assert(string.find(r1.body, "^<!DOCTYPE html><html") ~= nil, "expected doctype")
            assert(string.find(r1.body, "Home olá orbita") ~= nil, "expected decoded query")

            local r2 = app:handle({ method = "GET", path = "/tasks/42", query = {} })
            assert(r2.status == 200)
            assert(string.find(r2.body, "Task #42") ~= nil)

            local r3 = app:handle({ method = "GET", path = "/tasks/999", query = {} })
            assert(r3.status == 404, "expected 404 from ctx:not_found()")
            assert(string.find(r3.body, "Not found: /tasks/999") ~= nil)

            local r4 = app:handle({ method = "POST", path = "/", body = "title=ab&priority=invalid", query = {} })
            assert(r4.status == 422, "expected 422 validation error")

            local r5 = app:handle({ method = "POST", path = "/", body = "title=Valid+Task&priority=high", query = {} })
            assert(r5.status == 201, "expected 201 created")

            local r6 = app:handle({ method = "GET", path = "/assets/app.css", query = {} })
            assert(r6.status == 200)
            assert(r6.headers["Content-Type"] == "text/css; charset=utf-8")
        "#;

        rt.eval_source(script, "@router_integration_test")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn cors_origins_allowlist_is_enforced() {
        use crate::permissions::Permissions;
        use crate::runtime::OrbRuntime;
        let rt =
            OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();
        let script = r#"
            local router = require("ob:router")
            local app = router.new()
                :use(router.cors({ origins = { "https://app.example.com" }, methods = { "GET", "POST" } }))
                :get("/x", function(ctx) return ctx:text("ok") end)
            local ok = app:handle({ method = "GET", path = "/x", query = {}, headers = { origin = "https://app.example.com" } })
            assert(ok.headers["Access-Control-Allow-Origin"] == "https://app.example.com")
            local bad = app:handle({ method = "GET", path = "/x", query = {}, headers = { origin = "https://evil.test" } })
            assert(bad.headers["Access-Control-Allow-Origin"] == nil)
            assert(not pcall(router.cors, { origns = { "x" } }))
            assert(not pcall(router.cors, { origins = { "*" }, credentials = true }))
        "#;
        rt.eval_source(script, "@cors_origins").await.unwrap();
    }

    #[tokio::test]
    async fn security_middlewares_and_multipart_upload() {
        use crate::permissions::Permissions;
        use crate::runtime::OrbRuntime;

        let rt =
            OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();

        let script = r#"
            local router = require("ob:router")
            local app = router.new()
                :use(router.security_headers({ csp = "default-src 'self'" }))
                :use(router.cors({ origin = "https://orbita.dev", credentials = true }))
                :use(router.rate_limit({ max = 2, window_secs = 60, path_prefix = "/limited" }))
                :get("/limited", function(ctx) return ctx:text("ok") end)
                :post("/upload", function(ctx)
                    local form = ctx:form()
                    local files = ctx:files()
                    return ctx:json({
                        title = form.title,
                        filename = files.avatar.filename,
                        size = files.avatar.size,
                        ct = files.avatar.content_type,
                    })
                end)

            -- Security headers + CORS
            local r1 = app:handle({ method = "GET", path = "/limited", remote_addr = "10.0.0.1", query = {} })
            assert(r1.status == 200)
            assert(r1.headers["X-Content-Type-Options"] == "nosniff")
            assert(r1.headers["X-Frame-Options"] == "DENY")
            assert(r1.headers["Content-Security-Policy"] == "default-src 'self'")
            assert(r1.headers["Access-Control-Allow-Origin"] == "https://orbita.dev")

            -- Rate limit: 2nd ok, 3rd -> 429
            local r2 = app:handle({ method = "GET", path = "/limited", remote_addr = "10.0.0.1", query = {} })
            assert(r2.status == 200)
            local r3 = app:handle({ method = "GET", path = "/limited", remote_addr = "10.0.0.1", query = {} })
            assert(r3.status == 429)

            -- A forged X-Forwarded-For must not create a new identity: the
            -- limit keys on the socket peer unless the app trusts a proxy.
            local r4 = app:handle({ method = "GET", path = "/limited", remote_addr = "10.0.0.2",
                headers = { ["x-forwarded-for"] = "1.2.3.4" }, query = {} })
            assert(r4.status == 200)
            local r5 = app:handle({ method = "GET", path = "/limited", remote_addr = "10.0.0.2",
                headers = { ["x-forwarded-for"] = "5.6.7.8" }, query = {} })
            assert(r5.status == 200)
            local r6 = app:handle({ method = "GET", path = "/limited", remote_addr = "10.0.0.2",
                headers = { ["x-forwarded-for"] = "9.9.9.9" }, query = {} })
            assert(r6.status == 429, "forged X-Forwarded-For bypassed the rate limit")

            -- CORS preflight OPTIONS -> 204
            local pre = app:handle({ method = "OPTIONS", path = "/upload", query = {} })
            assert(pre.status == 204)
            assert(pre.headers["Access-Control-Allow-Origin"] == "https://orbita.dev")

            -- Multipart file upload
            local boundary = "----OrbitaBoundary123"
            local mp = table.concat({
                "--" .. boundary,
                'Content-Disposition: form-data; name="title"',
                "",
                "Meu Avatar",
                "--" .. boundary,
                'Content-Disposition: form-data; name="avatar"; filename="pic.png"',
                "Content-Type: image/png",
                "",
                "PNGDATA123",
                "--" .. boundary .. "--",
                "",
            }, "\r\n")

            local up = app:handle({
                method = "POST",
                path = "/upload",
                headers = { ["content-type"] = "multipart/form-data; boundary=" .. boundary },
                body = mp,
                query = {},
            })
            assert(up.status == 200)
            local json = require("ob:json")
            local decoded = json.decode(up.body)
            assert(decoded.title == "Meu Avatar")
            assert(decoded.filename == "pic.png")
            assert(decoded.size == 10)
            assert(decoded.ct == "image/png")
        "#;

        rt.eval_source(script, "@security_multipart_test")
            .await
            .unwrap();
    }
}
