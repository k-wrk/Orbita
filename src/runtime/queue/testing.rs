//! Test helpers: `queue.fake()` records dispatches instead of storing them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use mlua::{Function, Lua, LuaSerdeExt, Result as LuaResult, Table, Value};

use super::job::{Job, JobId};

#[derive(Clone)]
struct Recorded {
    id: i64,
    name: String,
    queue: String,
    payload: serde_json::Value,
}

/// One recording per project directory, so two projects (or two tests) never see each other's jobs.
type Fakes = HashMap<PathBuf, Vec<Recorded>>;

static FAKE: OnceLock<Mutex<Fakes>> = OnceLock::new();

fn fakes() -> &'static Mutex<Fakes> {
    FAKE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// While `queue.fake()` is active, records `job` and returns its fake id.
pub fn record(project: &Path, job: &Job) -> Option<JobId> {
    let mut guard = fakes().lock().ok()?;
    let list = guard.get_mut(project)?;
    let id = list.len() as i64 + 1;
    list.push(Recorded {
        id,
        name: job.name.clone(),
        queue: job.queue.clone(),
        payload: serde_json::from_str(&job.payload).unwrap_or(serde_json::Value::Null),
    });
    Some(JobId::Int(id))
}

fn err(msg: String) -> mlua::Error {
    mlua::Error::RuntimeError(msg)
}

fn matching(
    lua: &Lua,
    project: &Path,
    name: &str,
    check: Option<Function>,
) -> LuaResult<Vec<Recorded>> {
    let guard = fakes()
        .lock()
        .map_err(|_| err("queue fake poisoned".into()))?;
    let Some(list) = guard.get(project) else {
        return Err(err("call queue.fake() first".into()));
    };
    let mut out = Vec::new();
    for r in list.iter().filter(|r| r.name == name) {
        if let Some(f) = &check
            && !f.call::<bool>(lua.to_value(&r.payload)?)?
        {
            continue;
        }
        out.push(r.clone());
    }
    Ok(out)
}

pub fn install(lua: &Lua, t: &Table, project: &Path) -> LuaResult<()> {
    let p = project.to_path_buf();
    t.set(
        "fake",
        lua.create_function(move |_, ()| {
            fakes()
                .lock()
                .map_err(|_| err("queue fake poisoned".into()))?
                .insert(p.clone(), Vec::new());
            Ok(true)
        })?,
    )?;
    let p = project.to_path_buf();
    t.set(
        "restore",
        lua.create_function(move |_, ()| {
            fakes()
                .lock()
                .map_err(|_| err("queue fake poisoned".into()))?
                .remove(&p);
            Ok(true)
        })?,
    )?;
    // queue.pushed(name?) -> list of { id, name, job_type, queue, payload }
    let p = project.to_path_buf();
    t.set(
        "pushed",
        lua.create_function(move |lua, name: Option<String>| {
            let guard = fakes()
                .lock()
                .map_err(|_| err("queue fake poisoned".into()))?;
            let out = lua.create_table()?;
            for (i, r) in guard.get(&p).into_iter().flatten().enumerate() {
                if name.as_deref().is_some_and(|n| n != r.name) {
                    continue;
                }
                let row = lua.create_table()?;
                row.set("id", r.id)?;
                row.set("name", r.name.as_str())?;
                row.set("job_type", r.name.as_str())?;
                row.set("queue", r.queue.as_str())?;
                row.set("payload", lua.to_value(&r.payload)?)?;
                out.raw_set(i + 1, row)?;
            }
            Ok(out)
        })?,
    )?;
    // queue.assert_pushed(name, count_or_check?)
    let p = project.to_path_buf();
    t.set(
        "assert_pushed",
        lua.create_function(move |lua, (name, expect): (String, Value)| {
            let (check, count) = match expect {
                Value::Function(f) => (Some(f), None),
                Value::Integer(n) => (None, Some(n as usize)),
                _ => (None, None),
            };
            let found = matching(lua, &p, &name, check)?.len();
            match count {
                Some(n) if n != found => Err(err(format!(
                    "queue.assert_pushed('{name}'): expected {n} job(s), found {found}"
                ))),
                None if found == 0 => Err(err(format!(
                    "queue.assert_pushed('{name}'): expected at least 1 job, found 0"
                ))),
                _ => Ok(true),
            }
        })?,
    )?;
    let p = project.to_path_buf();
    t.set(
        "assert_not_pushed",
        lua.create_function(move |lua, (name, check): (String, Option<Function>)| {
            let found = matching(lua, &p, &name, check)?.len();
            if found > 0 {
                return Err(err(format!(
                    "queue.assert_not_pushed('{name}'): found {found} job(s)"
                )));
            }
            Ok(true)
        })?,
    )?;
    let p = project.to_path_buf();
    t.set(
        "assert_nothing_pushed",
        lua.create_function(move |_, ()| {
            let guard = fakes()
                .lock()
                .map_err(|_| err("queue fake poisoned".into()))?;
            let n = guard.get(&p).map_or(0, Vec::len);
            if n > 0 {
                return Err(err(format!(
                    "queue.assert_nothing_pushed(): {n} job(s) were pushed"
                )));
            }
            Ok(true)
        })?,
    )?;
    Ok(())
}
