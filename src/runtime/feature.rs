use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};

use mlua::{Function, Lua, RegistryKey, Result as LuaResult, Table, Value};
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};

use crate::runtime::stdlib::RuntimeContext;

struct FeatureStore {
    conn: Mutex<Connection>,
    resolvers: RwLock<HashMap<String, RegistryKey>>,
}

impl FeatureStore {
    fn open(path: &str) -> Result<Self, String> {
        if path != ":memory:" {
            if let Some(parent) = Path::new(path).parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
        }
        let conn = Connection::open(path).map_err(|e| format!("ob:feature open('{path}'): {e}"))?;
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA busy_timeout = 5000;
            CREATE TABLE IF NOT EXISTS _orbita_features (
                name TEXT NOT NULL,
                scope TEXT NOT NULL,
                active INTEGER NOT NULL,
                updated_at INTEGER NOT NULL DEFAULT (strftime('%s','now')),
                PRIMARY KEY (name, scope)
            );
            "#,
        )
        .map_err(|e| format!("ob:feature init: {e}"))?;
        Ok(Self {
            conn: Mutex::new(conn),
            resolvers: RwLock::new(HashMap::new()),
        })
    }

    fn get_override(&self, name: &str, scope: &str) -> Result<Option<bool>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare_cached("SELECT active FROM _orbita_features WHERE name = ?1 AND scope = ?2")
            .map_err(|e| e.to_string())?;
        match stmt.query_row(params![name, scope], |row| row.get::<_, i64>(0)) {
            Ok(v) => Ok(Some(v != 0)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set_override(&self, name: &str, scope: &str, active: bool) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO _orbita_features (name, scope, active, updated_at)
             VALUES (?1, ?2, ?3, strftime('%s','now'))
             ON CONFLICT(name, scope) DO UPDATE SET active = excluded.active, updated_at = excluded.updated_at",
            params![name, scope, if active { 1i64 } else { 0i64 }],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn forget(&self, name: &str, scope: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM _orbita_features WHERE name = ?1 AND scope = ?2",
            params![name, scope],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn list_all(&self, scope: Option<&str>) -> Result<Vec<(String, String, bool)>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        if let Some(sc) = scope {
            let mut stmt = conn
                .prepare("SELECT name, scope, active FROM _orbita_features WHERE scope = ?1 ORDER BY name")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![sc], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)? != 0,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for r in rows.flatten() {
                out.push(r);
            }
        } else {
            let mut stmt = conn
                .prepare("SELECT name, scope, active FROM _orbita_features ORDER BY name, scope")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)? != 0,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for r in rows.flatten() {
                out.push(r);
            }
        }
        Ok(out)
    }
}

fn scope_key_from_value(val: &Value) -> String {
    match val {
        Value::Nil => "global".into(),
        Value::String(s) => s
            .to_str()
            .map(|x| x.to_string())
            .unwrap_or_else(|_| "global".into()),
        Value::Integer(n) => n.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Table(tbl) => {
            if let Ok(id) = tbl.get::<Value>("id") {
                if !matches!(id, Value::Nil) {
                    return scope_key_from_value(&id);
                }
            }
            "global".into()
        }
        _ => "global".into(),
    }
}

/// Bucket determinístico 0..100 para rollout gradual baseado em SHA-256(name:subject).
pub fn rollout_bucket(name: &str, subject: &str) -> u8 {
    let mut hasher = Sha256::new();
    hasher.update(name.as_bytes());
    hasher.update(b":");
    hasher.update(subject.as_bytes());
    let digest = hasher.finalize();
    let v = u16::from_be_bytes([digest[0], digest[1]]);
    (v % 100) as u8
}

fn default_feature_db(ctx: &RuntimeContext) -> String {
    if let Ok(p) = std::env::var("ORBITA_DB") {
        if !p.is_empty() {
            return p;
        }
    }
    let candidate = ctx.project_dir.join("storage/app.db");
    if ctx.permissions.check_write(&candidate).is_ok() {
        candidate.to_string_lossy().to_string()
    } else {
        ":memory:".into()
    }
}

pub fn build_feature_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let store_holder: Arc<RwLock<Option<Arc<FeatureStore>>>> = Arc::new(RwLock::new(None));
    let default_path = default_feature_db(&ctx);

    let ensure_store = {
        let holder = store_holder.clone();
        let default_path = default_path.clone();
        move || -> LuaResult<Arc<FeatureStore>> {
            if let Some(s) = holder.read().unwrap().as_ref() {
                return Ok(s.clone());
            }
            let s = Arc::new(FeatureStore::open(&default_path).map_err(mlua::Error::RuntimeError)?);
            *holder.write().unwrap() = Some(s.clone());
            Ok(s)
        }
    };

    let t = lua.create_table()?;

    // feature.configure(db_path)
    {
        let holder = store_holder.clone();
        t.set(
            "configure",
            lua.create_function(move |_, db_path: String| {
                let s = Arc::new(FeatureStore::open(&db_path).map_err(mlua::Error::RuntimeError)?);
                *holder.write().unwrap() = Some(s);
                Ok(())
            })?,
        )?;
    }

    // feature.define(name, fn(scope) -> bool)
    {
        let get_store = ensure_store.clone();
        t.set(
            "define",
            lua.create_function(move |lua, (name, resolver): (String, Function)| {
                let s = get_store()?;
                let key = lua.create_registry_value(resolver)?;
                s.resolvers.write().unwrap().insert(name, key);
                Ok(())
            })?,
        )?;
    }

    // feature.active(name, scope?) -> bool
    {
        let get_store = ensure_store.clone();
        t.set(
            "active",
            lua.create_function(move |lua, (name, scope): (String, Option<Value>)| {
                let s = get_store()?;
                let scope_val = scope.unwrap_or(Value::Nil);
                let sk = scope_key_from_value(&scope_val);

                if sk != "global" {
                    if let Some(v) = s
                        .get_override(&name, &sk)
                        .map_err(mlua::Error::RuntimeError)?
                    {
                        return Ok(v);
                    }
                }
                if let Some(v) = s
                    .get_override(&name, "global")
                    .map_err(mlua::Error::RuntimeError)?
                {
                    return Ok(v);
                }

                let resolvers = s.resolvers.read().unwrap();
                if let Some(reg_key) = resolvers.get(&name) {
                    let func: Function = lua.registry_value(reg_key)?;
                    let res: bool = func.call(scope_val)?;
                    return Ok(res);
                }
                Ok(false)
            })?,
        )?;
    }

    // feature.activate(name, scope?)
    {
        let get_store = ensure_store.clone();
        t.set(
            "activate",
            lua.create_function(move |_, (name, scope): (String, Option<Value>)| {
                let s = get_store()?;
                let sk = scope
                    .as_ref()
                    .map(scope_key_from_value)
                    .unwrap_or_else(|| "global".into());
                s.set_override(&name, &sk, true)
                    .map_err(mlua::Error::RuntimeError)
            })?,
        )?;
    }

    // feature.deactivate(name, scope?)
    {
        let get_store = ensure_store.clone();
        t.set(
            "deactivate",
            lua.create_function(move |_, (name, scope): (String, Option<Value>)| {
                let s = get_store()?;
                let sk = scope
                    .as_ref()
                    .map(scope_key_from_value)
                    .unwrap_or_else(|| "global".into());
                s.set_override(&name, &sk, false)
                    .map_err(mlua::Error::RuntimeError)
            })?,
        )?;
    }

    // feature.forget(name, scope?)
    {
        let get_store = ensure_store.clone();
        t.set(
            "forget",
            lua.create_function(move |_, (name, scope): (String, Option<Value>)| {
                let s = get_store()?;
                let sk = scope
                    .as_ref()
                    .map(scope_key_from_value)
                    .unwrap_or_else(|| "global".into());
                s.forget(&name, &sk).map_err(mlua::Error::RuntimeError)
            })?,
        )?;
    }

    // feature.rollout(name, percentage, subject) -> bool
    t.set(
        "rollout",
        lua.create_function(|_, (name, percentage, subject): (String, i64, Value)| {
            let pct = percentage.clamp(0, 100) as u8;
            if pct == 0 {
                return Ok(false);
            }
            if pct >= 100 {
                return Ok(true);
            }
            let subj = scope_key_from_value(&subject);
            Ok(rollout_bucket(&name, &subj) < pct)
        })?,
    )?;

    // feature.all(scope?) -> list of { name, scope, active }
    {
        let get_store = ensure_store.clone();
        t.set(
            "all",
            lua.create_function(move |lua, scope: Option<String>| {
                let s = get_store()?;
                let items = s
                    .list_all(scope.as_deref())
                    .map_err(mlua::Error::RuntimeError)?;
                let out = lua.create_table()?;
                for (idx, (name, sc, active)) in items.into_iter().enumerate() {
                    let row = lua.create_table()?;
                    row.set("name", name)?;
                    row.set("scope", sc)?;
                    row.set("active", active)?;
                    out.set(idx + 1, row)?;
                }
                Ok(out)
            })?,
        )?;
    }

    Ok(t)
}
