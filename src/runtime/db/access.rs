//! SQL access for other runtime modules (the job queue).
//!
//! `ob:queue` stores its jobs in the application database. When it uses the *default* database it
//! shares the connection `db.default()` hands out, so a job dispatched inside `db:transaction(...)`
//! is written in the same transaction as the data around it.

use super::*;

/// One database connection, as the queue sees it: run a statement, read rows, know the dialect.
#[derive(Clone)]
pub(crate) struct SqlAccess {
    db: OrbDb,
}

impl SqlAccess {
    pub(crate) fn dialect(&self) -> DbDialect {
        self.db.dialect
    }

    /// Runs a statement and returns the number of rows it changed.
    pub(crate) fn exec(&self, sql: &str, params: &[SqlValue]) -> LuaResult<usize> {
        self.db.exec_sql(sql, params)
    }

    /// Runs a query and returns its rows as a Lua array of tables.
    pub(crate) fn query(&self, lua: &Lua, sql: &str, params: &[SqlValue]) -> LuaResult<Table> {
        self.db.query_rows(lua, sql, params)
    }

    /// Runs an `INSERT` and returns the generated value of `pk_col`.
    pub(crate) fn insert_id(&self, sql: &str, params: &[SqlValue], pk_col: &str) -> LuaResult<i64> {
        self.db.exec_insert_id(sql, params, pk_col)
    }
}

/// Holds the application's default connection for one Lua state: `db.default()` and the queue
/// must hand out the same one.
#[derive(Default)]
struct DefaultSlot(Mutex<Option<OrbDb>>);

pub(super) fn default_orb_db_for(
    lua: &Lua,
    project_dir: &Path,
    perms: &crate::permissions::Permissions,
) -> LuaResult<OrbDb> {
    default_orb_db(lua, project_dir, perms)
}

fn default_orb_db(
    lua: &Lua,
    project_dir: &Path,
    perms: &crate::permissions::Permissions,
) -> LuaResult<OrbDb> {
    if lua.app_data_ref::<DefaultSlot>().is_none() {
        lua.set_app_data(DefaultSlot::default());
    }
    let slot = lua
        .app_data_ref::<DefaultSlot>()
        .ok_or_else(|| mlua::Error::RuntimeError("ob:db default slot missing".into()))?;
    let mut guard = slot
        .0
        .lock()
        .map_err(|_| mlua::Error::RuntimeError("ob:db default slot poisoned".into()))?;
    if let Some(existing) = guard.as_ref() {
        return Ok(existing.clone());
    }
    let cfg = crate::config::AppConfig::load(project_dir);
    let db = open_orb_db(&cfg.database.path, perms)?;
    let probe = db.clone();
    crate::runtime::health::register("database", move || probe.ping());
    *guard = Some(db.clone());
    Ok(db)
}

/// The application's default connection (the one `db.default()` returns).
pub(crate) fn default_access(lua: &Lua, ctx: &RuntimeContext) -> LuaResult<SqlAccess> {
    Ok(SqlAccess {
        db: default_orb_db(lua, &ctx.project_dir, &ctx.permissions)?,
    })
}

/// A separate connection to `target` (a SQLite path, `:memory:`, `postgres://...`, `mysql://...`).
pub(crate) fn open_access(
    target: &str,
    perms: &crate::permissions::Permissions,
) -> LuaResult<SqlAccess> {
    Ok(SqlAccess {
        db: open_orb_db(target, perms)?,
    })
}

type Hook = Box<dyn FnOnce(&Lua) -> LuaResult<()> + Send>;

/// Work to run when the transaction in progress ends.
#[derive(Default)]
struct TxHooks {
    on_commit: Vec<Hook>,
    on_rollback: Vec<Hook>,
}

/// Whether the application's default connection is inside `db:transaction(...)`.
pub(crate) fn in_default_transaction(lua: &Lua) -> bool {
    lua.app_data_ref::<DefaultSlot>()
        .and_then(|slot| {
            slot.0
                .lock()
                .ok()
                .and_then(|g| g.as_ref().map(|db| db.in_tx.load(Ordering::Relaxed)))
        })
        .unwrap_or(false)
}

/// Runs `commit` after the current transaction commits, or `rollback` if it does not.
/// Used for work that cannot be part of the transaction (a job pushed to Redis).
pub(crate) fn after_transaction(lua: &Lua, commit: Hook, rollback: Hook) {
    if lua.app_data_ref::<Mutex<TxHooks>>().is_none() {
        lua.set_app_data(Mutex::new(TxHooks::default()));
    }
    if let Some(h) = lua.app_data_ref::<Mutex<TxHooks>>()
        && let Ok(mut h) = h.lock()
    {
        h.on_commit.push(commit);
        h.on_rollback.push(rollback);
    }
}

/// Called by `db:transaction` when the outermost transaction ends.
pub(super) fn finish_transaction(lua: &Lua, committed: bool) -> LuaResult<()> {
    let hooks = match lua.app_data_ref::<Mutex<TxHooks>>() {
        Some(h) => h
            .lock()
            .map(|mut h| std::mem::take(&mut *h))
            .unwrap_or_default(),
        None => return Ok(()),
    };
    if committed {
        for hook in hooks.on_commit {
            hook(lua)?;
        }
    } else {
        for hook in hooks.on_rollback {
            let _ = hook(lua);
        }
    }
    Ok(())
}
