pub mod cache;
pub mod db;
pub mod jobs;
pub mod observability;
pub mod router;
pub mod stdlib;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use mlua::{Lua, RegistryKey, Value};

use crate::cache::packages_dir;
use crate::luax::{is_luax_extension, transpile_luax};
use crate::permissions::Permissions;
use crate::runtime::stdlib::{RuntimeContext, create_jsx_fn, load_builtin_module};

/// Motor de execução Luau do Orbita, com suporte a `.lua`, `.tyl` (TypeLua) e `.luax`/`.tylx`.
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

        setup_globals_and_require(&lua, &ctx)?;

        Ok(Self { lua, ctx })
    }

    pub fn lua(&self) -> &Lua {
        &self.lua
    }

    /// Executa um arquivo `.lua`, `.tyl`, `.luax` ou `.tylx` de forma assíncrona.
    pub async fn run_file(&self, entry_path: &Path) -> Result<()> {
        let display_name = entry_path.to_string_lossy().to_string();
        let raw_source = std::fs::read_to_string(entry_path)
            .with_context(|| format!("failed to read '{}'", entry_path.display()))?;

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

    /// Avalia código Lua/TypeLua/Luax diretamente.
    pub async fn eval_source(&self, source: &str, chunk_name: &str) -> Result<()> {
        let chunk = self.lua.load(source).set_name(chunk_name);
        chunk
            .exec_async()
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(())
    }

    /// Avalia expressão e retorna o valor (usado pelo REPL).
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

    // Global `ob_jsx` para arquivos `.luax` / `.tylx`
    let jsx_fn = create_jsx_fn(lua)?;
    globals.set("ob_jsx", jsx_fn.clone())?;

    // Namespace global `ob`
    let ob_tbl = lua.create_table()?;
    ob_tbl.set("version", env!("CARGO_PKG_VERSION"))?;
    ob_tbl.set("jsx", jsx_fn)?;
    ob_tbl.set("class", create_class_fn(lua)?)?;
    let args_tbl = lua.create_table()?;
    for (i, a) in ctx.script_args.iter().enumerate() {
        args_tbl.set(i + 1, a.as_str())?;
    }
    ob_tbl.set("args", args_tbl)?;
    globals.set("ob", ob_tbl)?;

    // Cache de módulos carregados via `require()`
    let module_cache: Arc<Mutex<HashMap<String, RegistryKey>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let ctx_clone = ctx.clone();

    let require_fn = lua.create_function(move |lua, spec: String| {
        // 1. Verifica cache
        {
            let guard = module_cache
                .lock()
                .map_err(|_| mlua::Error::RuntimeError("require cache lock poisoned".into()))?;
            if let Some(key) = guard.get(&spec) {
                return lua.registry_value::<Value>(key);
            }
        }

        // 2. Módulos nativos `ob:*`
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

        // 3. Resolução em bundle embutido ou sistema de arquivos (.tyl, .lua, .luax, .ob/packages)
        let (module_name, raw_code) = resolve_module_source(&ctx_clone, &spec)
            .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;

        let prepared = prepare_source(&raw_code, &module_name)
            .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;

        let result: Value = lua
            .load(&prepared)
            .set_name(&format!("@{module_name}"))
            .eval()?;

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

/// Resolve módulos locais (`./foo`, `src/utils`), TypeLua (`.tyl`), `.luax` e pacotes `.orb/packages/<alias>`.
fn resolve_module_source(ctx: &RuntimeContext, spec: &str) -> Result<(String, String)> {
    let extensions = ["", ".tyl", ".lua", ".luax", ".tylx"];
    let init_files = ["init.tyl", "init.lua", "init.luax", "init.tylx"];

    let normalized = spec.replace('\\', "/");
    let dot_as_path = if normalized.starts_with("./")
        || normalized.starts_with("../")
        || normalized.contains('/')
    {
        normalized.trim_start_matches("./").to_string()
    } else {
        normalized.replace('.', "/")
    };

    // A) Se houver bundle embutido, busca primeiro na memória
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

    // Se `spec` for um alias de pacote direto (ex: `require("json")`), busca também em `.orb/packages/<alias>/src/`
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

/// Construtor nativo `ob.class(base?)`: abstrai `__index`, `setmetatable`, `new(...)` e herança.
fn create_class_fn(lua: &Lua) -> mlua::Result<mlua::Function> {
    lua.create_function(|lua, base: Option<mlua::Table>| {
        let cls = lua.create_table()?;
        cls.set("__index", cls.clone())?;

        // Método `Cls.new(...)`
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

        // Metatable da própria classe: permite chamar `Cls(...)` como atalho para `Cls.new(...)`
        // e herdar métodos de `base` quando informado (`ob.class(Base)`).
        let cls_mt = lua.create_table()?;
        if let Some(base_tbl) = base {
            cls_mt.set("__index", base_tbl)?;
        }
        cls_mt.set(
            "__call",
            lua.create_function(move |_, args: mlua::MultiValue| {
                let mut v = args.into_vec();
                if !v.is_empty() {
                    v.remove(0); // descarta o próprio `cls` passado pelo `__call`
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
    async fn ob_class_supports_init_call_and_inheritance() {
        let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new())
            .unwrap();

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
}
