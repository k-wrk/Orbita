pub mod admin;
#[cfg(test)]
mod audit_regressions;
pub mod auth;
pub mod broadcast;
mod broadcast_testing;
pub mod cache;
pub mod cli_mod;
pub mod context;
pub mod db;
pub mod feature;
pub mod health;
pub mod i18n;
pub mod jobs;
pub mod mail;
#[cfg(feature = "mongo")]
pub mod mongo;
pub mod observability;
pub mod problem;
pub mod queue;
#[cfg(feature = "redis")]
pub(crate) mod redis_conn;
pub mod relay;
pub mod request_id;
pub mod router;
pub(crate) mod sqlite_core;
pub mod stdlib;
#[cfg(test)]
mod stdlib_tests;
pub mod storage;
pub mod time;
pub mod upload;
pub(crate) mod validation_messages;
pub(crate) mod validation_rules;
pub mod workflow;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use mlua::{Lua, RegistryKey, Value};

use crate::luax::{is_luax_extension, transpile_luax};
use crate::permissions::Permissions;
use crate::pkg_cache::packages_dir;
use crate::runtime::stdlib::{RuntimeContext, create_jsx_fn, load_builtin_module};

/// Orbita Luau execution engine, with support for `.lua`, `.tyl` (TypeLua) e `.luax`/`.tylx`.
/// Tracks compiled Lua chunks when `ob test --coverage` is enabled.
#[derive(Clone)]
pub struct CoverageTracker(pub Arc<Mutex<Vec<(String, mlua::RegistryKey)>>>);

pub struct OrbRuntime {
    lua: Lua,
    ctx: RuntimeContext,
}

impl OrbRuntime {
    pub fn new(
        project_dir: PathBuf,
        permissions: Permissions,
        embedded_files: Option<HashMap<String, Vec<u8>>>,
        script_args: Vec<String>,
    ) -> Result<Self> {
        let lua = Lua::new();
        let ctx = RuntimeContext {
            project_dir,
            permissions: Arc::new(permissions),
            embedded_files: embedded_files.map(Arc::new),
            script_args: Arc::new(script_args),
        };

        // Native helpers that only get the `Lua` handle (for example the text of validation
        // errors) read the project from here.
        lua.set_app_data(ctx.clone());
        setup_globals_and_require(&lua, &ctx)?;

        Ok(Self { lua, ctx })
    }

    pub fn lua(&self) -> &Lua {
        &self.lua
    }

    /// Runs a `.lua`, `.tyl`, `.luax` or `.tylx` file asynchronously.
    pub async fn run_file(&self, entry_path: &Path) -> Result<()> {
        let display_name = entry_path.to_string_lossy().to_string();
        let raw_source = std::fs::read_to_string(entry_path).map_err(|e| {
            anyhow::anyhow!(
                "failed to read '{}': {e}{}",
                entry_path.display(),
                crate::style::missing_file_hint(entry_path)
            )
        })?;

        let source = prepare_source(&raw_source, &display_name)?;
        self.eval_source(&source, &format!("@{display_name}")).await
    }

    /// Runs an entry file directly from the in-memory embedded bundle.
    pub async fn run_embedded_entry(&self, entry_key: &str) -> Result<()> {
        let embedded = self
            .ctx
            .embedded_files
            .as_ref()
            .context("no embedded bundle loaded")?;
        let bytes = embedded
            .get(entry_key)
            .with_context(|| format!("entry point '{entry_key}' not found in bundle"))?;
        let raw_source = String::from_utf8_lossy(bytes).to_string();
        let source = prepare_source(&raw_source, entry_key)?;
        self.eval_source(&source, &format!("@{entry_key}")).await
    }

    /// Enables Luau statement-level code coverage (`coverage_level = 1`) for
    /// every chunk loaded in this runtime.
    pub fn enable_coverage(&self) -> CoverageTracker {
        self.lua
            .set_compiler(mlua::Compiler::default().set_coverage_level(1));
        let tracker = CoverageTracker(Arc::new(Mutex::new(Vec::new())));
        self.lua.set_app_data(tracker.clone());
        tracker
    }

    /// Evaluates Lua/TypeLua/Luax code directly.
    pub async fn eval_source(&self, source: &str, chunk_name: &str) -> Result<()> {
        let tracker = self
            .lua
            .app_data_ref::<CoverageTracker>()
            .map(|t| t.clone());
        if let Some(tracker) = tracker
            && let Some(file_name) = chunk_name.strip_prefix('@')
            && !file_name.starts_with("ob:")
        {
            let func = self
                .lua
                .load(source)
                .set_name(chunk_name)
                .into_function()
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            if let Ok(key) = self.lua.create_registry_value(func.clone()) {
                tracker.0.lock().unwrap().push((file_name.to_string(), key));
            }
            func.call_async::<()>(())
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            return Ok(());
        }
        let chunk = self.lua.load(source).set_name(chunk_name);
        chunk
            .exec_async()
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(())
    }

    /// Evaluates an expression and returns the value (used by the REPL).
    pub async fn eval_value(&self, source: &str, chunk_name: &str) -> Result<Value> {
        let chunk = self.lua.load(source).set_name(chunk_name);
        chunk
            .eval_async::<Value>()
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))
    }
}

pub fn prepare_source(raw: &str, filename: &str) -> Result<String> {
    // Remove shebang (`#!/usr/bin/env orb`) se presente na primeira linha
    let stripped = if let Some(rest) = raw.strip_prefix("#!") {
        match rest.find('\n') {
            Some(idx) => &rest[idx..],
            None => "",
        }
    } else {
        raw
    };

    if is_luax_extension(filename) {
        let transpiled = transpile_luax(stripped)
            .with_context(|| format!("failed to transpile '{filename}'"))?;
        Ok(transpiled)
    } else {
        Ok(stripped.to_string())
    }
}

fn setup_globals_and_require(lua: &Lua, ctx: &RuntimeContext) -> Result<()> {
    let globals = lua.globals();

    // A thrown table prints its fields, not `table: 0x...`.
    lua.load(include_str!("thrown.lua"))
        .set_name("__orb_thrown")
        .exec()?;

    // Global `ob_jsx` for `.luax` / `.tylx` files
    let jsx_fn = create_jsx_fn(lua)?;
    globals.set("ob_jsx", jsx_fn.clone())?;

    // Namespace global `ob`
    let ob_tbl = lua.create_table()?;
    ob_tbl.set("version", env!("CARGO_PKG_VERSION"))?;
    ob_tbl.set("jsx", jsx_fn)?;
    // ob.deprecate(what, instead [, removed_in]): warn once that `what` is going away.
    ob_tbl.set(
        "deprecate",
        lua.create_function(
            |_, (what, instead, removed_in): (String, String, Option<String>)| {
                let removed_in = removed_in
                    .unwrap_or_else(|| crate::deprecation::DEFAULT_REMOVED_IN.to_string());
                crate::deprecation::warn_in(&what, &removed_in, &instead);
                Ok(())
            },
        )?,
    )?;
    ob_tbl.set("class", create_class_fn(lua)?)?;
    let args_tbl = lua.create_table()?;
    for (i, a) in ctx.script_args.iter().enumerate() {
        args_tbl.set(i + 1, a.as_str())?;
    }
    ob_tbl.set("args", args_tbl)?;
    globals.set("ob", ob_tbl)?;

    // Cache of modules loaded through `require()`
    let module_cache: Arc<Mutex<HashMap<String, RegistryKey>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let ctx_clone = ctx.clone();

    let require_fn = lua.create_function(move |lua, spec: String| {
        // 0. `./x` and `../x` are relative to the calling file (docs/runtime/modules.md); the
        //    cache is keyed by the resolved project-relative path so two `./model` don't collide.
        let (spec, fallback) = match caller_relative_spec(lua, &ctx_clone, &spec) {
            Some(resolved) => (resolved, Some(spec)),
            None => (spec, None),
        };

        // 1. Verifica cache
        {
            let guard = module_cache
                .lock()
                .map_err(|_| mlua::Error::RuntimeError("require cache lock poisoned".into()))?;
            if let Some(key) = guard.get(&spec) {
                return lua.registry_value::<Value>(key);
            }
        }

        // 2. Native modules `ob:*`
        if spec.starts_with("ob:") {
            if let Some(module_tbl) = load_builtin_module(lua, &spec, &ctx_clone)? {
                let val = Value::Table(module_tbl);
                let key = lua.create_registry_value(val.clone())?;
                module_cache.lock().unwrap().insert(spec, key);
                return Ok(val);
            }
            return Err(mlua::Error::RuntimeError(format!(
                "built-in module '{spec}' does not exist"
            )));
        }

        // 3. Resolution in the embedded bundle or the file system (.tyl, .lua, .luax, .ob/packages)
        let (module_name, raw_code) = resolve_module_source(&ctx_clone, &spec)
            .or_else(|first| match &fallback {
                // Not found next to the caller: keep the old project-root / `src/` lookup.
                Some(original) => resolve_module_source(&ctx_clone, original),
                None => Err(first),
            })
            .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;

        let prepared = prepare_source(&raw_code, &module_name)
            .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;

        let tracker = lua.app_data_ref::<CoverageTracker>().map(|t| t.clone());
        let result: Value = if let Some(tracker) = tracker {
            let func = lua
                .load(&prepared)
                .set_name(format!("@{module_name}"))
                .into_function()?;
            if let Ok(key) = lua.create_registry_value(func.clone()) {
                tracker.0.lock().unwrap().push((module_name.clone(), key));
            }
            func.call::<Value>(())?
        } else {
            lua.load(&prepared)
                .set_name(format!("@{module_name}"))
                .eval()?
        };

        let cached_val = match result {
            Value::Nil => Value::Boolean(true),
            other => other,
        };

        let key = lua.create_registry_value(cached_val.clone())?;
        module_cache.lock().unwrap().insert(spec, key);
        Ok(cached_val)
    })?;

    globals.set("require", require_fn)?;
    Ok(())
}

/// Turns `./x` / `../x` into a project-relative spec (`src/apps/items/x`) using the file that
/// called `require`. `None` when the spec is not relative, the caller is not a file inside the
/// project (e.g. `eval`), or the result would leave the project directory.
fn caller_relative_spec(lua: &Lua, ctx: &RuntimeContext, spec: &str) -> Option<String> {
    if !(spec.starts_with("./") || spec.starts_with("../")) {
        return None;
    }
    // Level 0 is this Rust function; level 1 is the Lua chunk that called `require`.
    let chunk = lua.inspect_stack(1)?.source().source?.into_owned();
    let caller = chunk.strip_prefix('@')?;
    resolve_relative_to_caller(&ctx.project_dir, caller, spec)
}

fn resolve_relative_to_caller(
    project_dir: &std::path::Path,
    caller: &str,
    spec: &str,
) -> Option<String> {
    use std::path::{Component, Path, PathBuf};

    let caller = Path::new(caller);
    let caller_abs = if caller.is_absolute() {
        caller.to_path_buf()
    } else {
        project_dir.join(caller)
    };
    let mut path: PathBuf = caller_abs.parent()?.join(spec.replace('\\', "/"));
    // Lexical normalisation: no filesystem access, no symlink surprises.
    let mut norm = PathBuf::new();
    for c in std::mem::take(&mut path).components() {
        match c {
            Component::ParentDir => {
                if !norm.pop() {
                    return None;
                }
            }
            Component::CurDir => {}
            other => norm.push(other.as_os_str()),
        }
    }
    let rel = norm.strip_prefix(project_dir).ok()?;
    let rel = rel.to_string_lossy().replace('\\', "/");
    (!rel.is_empty()).then_some(rel)
}

/// Expands built-in `@src/...` and custom `[paths]` aliases from `ob.toml` (e.g. `@posts/model` -> `src/apps/posts/model`).
fn expand_path_alias(ctx: &RuntimeContext, spec: &str) -> String {
    let raw_manifest = ctx
        .embedded_files
        .as_ref()
        .and_then(|map| map.get("ob.toml").or_else(|| map.get("__embed__/ob.toml")))
        .map(|b| String::from_utf8_lossy(b).to_string())
        .or_else(|| std::fs::read_to_string(ctx.project_dir.join("ob.toml")).ok());

    if let Some(raw) = raw_manifest
        && let Ok(manifest) = toml::from_str::<crate::manifest::Manifest>(&raw)
        && !manifest.paths.is_empty()
    {
        let mut entries: Vec<(&String, &String)> = manifest.paths.iter().collect();
        entries.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        for (alias, target) in entries {
            let clean_alias = alias.trim_end_matches('/');
            let clean_target = target
                .trim_start_matches("./")
                .trim_end_matches('/')
                .replace('\\', "/");
            if spec == clean_alias {
                return clean_target;
            }
            if let Some(rest) = spec.strip_prefix(&format!("{clean_alias}/")) {
                return format!("{clean_target}/{rest}");
            }
        }
    }

    // Built-in zero-config alias: `@src/...` -> `src/...`
    if let Some(rest) = spec.strip_prefix("@src/") {
        return format!("src/{rest}");
    }
    if spec == "@src" {
        return "src".to_string();
    }

    spec.to_string()
}

/// Resolves local modules (`./foo`, `@src/utils`, `src/utils`), TypeLua (`.tyl`), `.luax` and `.ob/packages/<alias>` packages.
fn resolve_module_source(ctx: &RuntimeContext, spec: &str) -> Result<(String, String)> {
    let extensions = ["", ".tyl", ".lua", ".luax", ".tylx"];
    let init_files = ["init.tyl", "init.lua", "init.luax", "init.tylx"];

    let normalized = expand_path_alias(ctx, &spec.replace('\\', "/"));
    let dot_as_path = if normalized.starts_with("./")
        || normalized.starts_with("../")
        || normalized.contains('/')
    {
        normalized.trim_start_matches("./").to_string()
    } else {
        normalized.replace('.', "/")
    };

    // A module spec must stay inside the project: no `..` segments and no absolute paths
    // (`require("../../etc/x")` or `require("/etc/x")` would otherwise read any file).
    if dot_as_path.starts_with('/')
        || dot_as_path.contains(':')
        || dot_as_path.split('/').any(|seg| seg == "..")
    {
        anyhow::bail!(
            "module '{spec}' is outside the project: require() paths cannot contain '..' or be absolute"
        );
    }

    // A) If there is an embedded bundle, look in memory first
    if let Some(ref embedded) = ctx.embedded_files {
        let mut candidates = Vec::new();
        for ext in &extensions {
            candidates.push(format!("{dot_as_path}{ext}"));
            candidates.push(format!("src/{dot_as_path}{ext}"));
            candidates.push(format!(".ob/packages/{dot_as_path}{ext}"));
        }
        for init in &init_files {
            candidates.push(format!("{dot_as_path}/{init}"));
            candidates.push(format!("src/{dot_as_path}/{init}"));
            candidates.push(format!(".ob/packages/{dot_as_path}/{init}"));
            candidates.push(format!(".ob/packages/{dot_as_path}/src/{init}"));
        }
        for cand in candidates {
            if let Some(bytes) = embedded.get(&cand) {
                return Ok((cand, String::from_utf8_lossy(bytes).to_string()));
            }
        }
    }

    // B) Busca no filesystem local do projeto e em `.orb/packages/`
    let pkg_root = packages_dir(&ctx.project_dir);
    let mut search_roots = vec![
        ctx.project_dir.clone(),
        ctx.project_dir.join("src"),
        pkg_root.clone(),
    ];

    // If `spec` is a direct package alias (e.g. `require("json")`), also look in `.orb/packages/<alias>/src/`
    if !normalized.contains('/') && !normalized.starts_with('.') {
        search_roots.push(pkg_root.join(&normalized));
        search_roots.push(pkg_root.join(&normalized).join("src"));
    }

    for root in &search_roots {
        for ext in &extensions {
            let candidate = root.join(format!("{dot_as_path}{ext}"));
            if candidate.is_file() {
                let code = std::fs::read_to_string(&candidate)?;
                return Ok((candidate.to_string_lossy().to_string(), code));
            }
        }
        for init in &init_files {
            let candidate = root.join(&dot_as_path).join(init);
            if candidate.is_file() {
                let code = std::fs::read_to_string(&candidate)?;
                return Ok((candidate.to_string_lossy().to_string(), code));
            }
            let pkg_src_init = root.join(&dot_as_path).join("src").join(init);
            if pkg_src_init.is_file() {
                let code = std::fs::read_to_string(&pkg_src_init)?;
                return Ok((pkg_src_init.to_string_lossy().to_string(), code));
            }
        }
    }

    anyhow::bail!(
        "module '{spec}' not found (checked '{}', 'src/', and '.ob/packages/')",
        ctx.project_dir.display()
    )
}

/// Native constructor `ob.class(base?)`: abstracts `__index`, `setmetatable`, `new(...)` and inheritance.
fn create_class_fn(lua: &Lua) -> mlua::Result<mlua::Function> {
    lua.create_function(|lua, base: Option<mlua::Table>| {
        let cls = lua.create_table()?;
        cls.set("__index", cls.clone())?;

        // The `Cls.new(...)` method
        let cls_for_new = cls.clone();
        let new_fn = lua.create_function(move |lua, args: mlua::MultiValue| {
            let instance = lua.create_table()?;
            instance.set_metatable(Some(cls_for_new.clone()));
            if let Ok(init_fn) = cls_for_new.get::<mlua::Function>("init") {
                let mut call_args = vec![Value::Table(instance.clone())];
                call_args.extend(args.into_vec());
                init_fn.call::<()>(mlua::MultiValue::from_vec(call_args))?;
            }
            Ok(instance)
        })?;
        cls.set("new", new_fn.clone())?;

        // Metatable of the class itself: lets you call `Cls(...)` as a shortcut for `Cls.new(...)`
        // and inherit methods from `base` when given (`ob.class(Base)`).
        let cls_mt = lua.create_table()?;
        if let Some(base_tbl) = base {
            cls_mt.set("__index", base_tbl)?;
        }
        cls_mt.set(
            "__call",
            lua.create_function(move |_, args: mlua::MultiValue| {
                let mut v = args.into_vec();
                if !v.is_empty() {
                    v.remove(0); // drops the `cls` that `__call` passes in
                }
                new_fn.call::<Value>(mlua::MultiValue::from_vec(v))
            })?,
        )?;
        cls.set_metatable(Some(cls_mt));

        Ok(cls)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn resolves_builtin_src_alias_and_custom_manifest_paths() {
        let mut embedded = HashMap::new();
        embedded.insert(
            "ob.toml".to_string(),
            br#"[package]
name = "alias-test"
version = "0.1.0"

[paths]
"@posts" = "src/apps/posts"
"#
            .to_vec(),
        );
        embedded.insert(
            "src/shared/math.tyl".to_string(),
            b"return { double = function(n) return n * 2 end }".to_vec(),
        );
        embedded.insert(
            "src/apps/posts/model.tyl".to_string(),
            b"return { table_name = 'posts' }".to_vec(),
        );

        let rt = OrbRuntime::new(
            PathBuf::from("."),
            Permissions::default(),
            Some(embedded),
            vec![],
        )
        .unwrap();

        rt.eval_source(
            r#"
            local m = require("@src/shared/math")
            local p = require("@posts/model")
            assert(m.double(21) == 42)
            assert(p.table_name == "posts")
            "#,
            "@alias_test",
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn ob_class_supports_init_call_and_inheritance() {
        let rt =
            OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();

        let script = r#"
            local Animal = ob.class()
            function Animal:init(name)
                self.name = name
            end
            function Animal:speak()
                return self.name .. " makes a sound"
            end

            local Dog = ob.class(Animal)
            function Dog:bark()
                return self.name .. ": woof!"
            end

            local d1 = Dog.new("Rex")
            local d2 = Dog("Luna")
            assert(d1:speak() == "Rex makes a sound")
            assert(d1:bark() == "Rex: woof!")
            assert(d2:bark() == "Luna: woof!")
        "#;

        rt.eval_source(script, "@ob_class_test").await.unwrap();
    }

    #[tokio::test]
    async fn v040_context_feature_signed_urls_and_test_request() {
        let rt = OrbRuntime::new(
            PathBuf::from("."),
            Permissions::allow_all(),
            None,
            Vec::new(),
        )
        .unwrap();

        let script = r#"
            local context = require("ob:context")
            local feature = require("ob:feature")
            local router = require("ob:router")
            local queue = require("ob:queue")

            -- 1. ob:context
            context.clear()
            context.add("tenant_id", "acme")
            assert(context.has("tenant_id") == true)
            assert(context.get("tenant_id") == "acme")
            context.forget("tenant_id")
            assert(context.has("tenant_id") == false)

            -- 2. ob:feature
            feature.configure(":memory:")
            feature.define("pro_ai", function(u) return u and u.plan == "pro" end)
            assert(feature.active("pro_ai", { id = "u1", plan = "pro" }) == true)
            assert(feature.active("pro_ai", { id = "u2", plan = "free" }) == false)
            feature.activate("pro_ai", "u2")
            assert(feature.active("pro_ai", { id = "u2", plan = "free" }) == true)
            feature.deactivate("pro_ai", "u2")
            assert(feature.active("pro_ai", { id = "u2", plan = "free" }) == false)
            assert(feature.rollout("beta", 100, "u1") == true)
            assert(feature.rollout("beta", 0, "u1") == false)

            -- 3. Signed URLs + app:test_request + queue.fake()
            local secret = "orbita-secret-key"
            local app = router.new()
            local q = queue.open(":memory:")
            queue.fake()

            app:post("/api/orders", function(ctx)
                local payload = ctx:json_body()
                q:push("send_receipt", { order_id = payload.id })
                return ctx:json({ created = true, id = payload.id }, 201)
            end)

            app:get("/invites/accept", router.require_signed(secret), function(ctx)
                return ctx:json({ invite = ctx.query.invite_id })
            end)

            local res = app:test_request("POST", "/api/orders", { json = { id = 77 } })
            assert(res.status == 201)
            local data = res:json()
            assert(data.created == true and data.id == 77)
            assert(queue.assert_pushed("send_receipt", 1) == true)
            queue.restore()

            local signed = router.signed_url("/invites/accept", {
                query = { invite_id = "99" },
                expires_in = "10m",
                secret = secret,
            })
            local ok_res = app:test_request("GET", signed)
            assert(ok_res.status == 200)
            assert(ok_res:json().invite == "99")

            local bad_res = app:test_request("GET", "/invites/accept?invite_id=99&signature=tampered")
            assert(bad_res.status == 403)
        "#;

        rt.eval_source(script, "@v040_tier3_test").await.unwrap();
    }

    #[tokio::test]
    async fn v040_durable_workflow_memoization_and_signal() {
        let rt = OrbRuntime::new(
            PathBuf::from("."),
            Permissions::allow_all(),
            None,
            Vec::new(),
        )
        .unwrap();

        let script = r#"
            local wf = require("ob:workflow")
            wf.configure(":memory:")

            local charge_calls = 0

            wf.define("order_flow", function(run, order)
                local charge = run:step("charge", function()
                    charge_calls = charge_calls + 1
                    return { id = "ch_" .. tostring(order.id), amount = order.total }
                end)

                local approval = run:wait("approved", { timeout = "1h" })

                local done = run:step("finish", function()
                    return { charge_id = charge.id, by = approval.by }
                end)

                return done
            end)

            local run_id = wf.start("order_flow", { id = 42, total = 5000 })
            local st1 = wf.status(run_id)
            assert(st1.status == "waiting")
            assert(st1.waiting_event == "approved")
            assert(charge_calls == 1)

            -- Deliver signal: workflow replays from start, MUST NOT re-run charge step!
            local new_status = wf.signal(run_id, "approved", { by = "manager" })
            assert(new_status == "completed")
            assert(charge_calls == 1)

            local st2 = wf.status(run_id)
            assert(st2.status == "completed")
            assert(st2.output.charge_id == "ch_42")
            assert(st2.output.by == "manager")
        "#;

        rt.eval_source(script, "@v040_workflow_test").await.unwrap();
    }

    #[tokio::test]
    async fn v040_storage_mail_and_broadcast_fakes() {
        let tmp = std::env::temp_dir().join(format!("orbita_v040_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("welcome.html"), "<h1>Hello {{ name }}</h1>").unwrap();

        let rt = OrbRuntime::new(tmp.clone(), Permissions::allow_all(), None, Vec::new()).unwrap();

        let script = r#"
            local storage = require("ob:storage")
            local mail = require("ob:mail")
            local broadcast = require("ob:broadcast")

            -- 1. Storage fake + S3 presigned URL
            storage.configure({
                default = "s3",
                disks = {
                    s3 = {
                        driver = "s3",
                        bucket = "my-bucket",
                        region = "us-east-1",
                        access_key = "AKIAEXAMPLE",
                        secret_key = "SECRETEXAMPLE",
                    },
                },
            })
            storage.fake()
            local disk = storage.disk("s3")
            disk:put("docs/hello.txt", "orbita-v040")
            assert(disk:exists("docs/hello.txt") == true)
            assert(disk:get("docs/hello.txt") == "orbita-v040")
            local signed = disk:signed_url("docs/hello.txt", { expires_in = "15m" })
            assert(signed:find("X-Amz-Signature=", 1, true) ~= nil)
            assert(disk:delete("docs/hello.txt") == true)
            assert(disk:exists("docs/hello.txt") == false)
            storage.restore()

            -- 2. Mail template render + fake
            mail.fake()
            mail.send({
                to = "ricardo@example.com",
                subject = "Welcome to Orbita",
                template = "welcome.html",
                data = { name = "Ricardo" },
            })
            assert(mail.assert_sent("ricardo@example.com", "Welcome") == true)
            local sent = mail.sent()
            assert(#sent == 1)
            assert(sent[1].html == "<h1>Hello Ricardo</h1>")
            mail.restore()

            -- 3. Broadcast authorize + presence + fake
            broadcast.authorize("private:order.*", function(req, order_id)
                return order_id == "42"
            end)
            local ok1 = broadcast.check_auth("private:order.42", {})
            local ok2 = broadcast.check_auth("private:order.99", {})
            assert(ok1 == true and ok2 == false)

            broadcast.join_presence("presence:room.1", "u1", { id = "u1", name = "Alice" })
            local members = broadcast.members("presence:room.1")
            assert(#members == 1 and members[1].name == "Alice")
            broadcast.leave_presence("presence:room.1", "u1")
            assert(#broadcast.members("presence:room.1") == 0)

            broadcast.fake()
            broadcast.to("private:order.42", "payment.confirmed", { status = "paid" })
            assert(broadcast.assert_sent("private:order.42", "payment.confirmed") == true)
            broadcast.restore()
        "#;

        rt.eval_source(script, "@v040_batteries_test")
            .await
            .unwrap();

        // Also verify AI-First scaffold in ob init
        let init_dir = tmp.join("new_app");
        std::fs::create_dir_all(&init_dir).unwrap();
        crate::generator::init_web_project(&init_dir, Some("demo".into())).unwrap();
        assert!(init_dir.join("AGENTS.md").exists());
        assert!(init_dir.join(".agents/skills/orbita/SKILL.md").exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
