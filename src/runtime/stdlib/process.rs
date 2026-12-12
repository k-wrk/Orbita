use super::*;

// ============================================================================
// orb:process
// ============================================================================

pub(super) fn build_process_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;

    let args_tbl = lua.create_table()?;
    for (i, arg) in ctx.script_args.iter().enumerate() {
        args_tbl.set(i + 1, arg.as_str())?;
    }
    t.set("args", args_tbl)?;

    let perms = ctx.permissions.clone();
    t.set(
        "exec",
        lua.create_async_function(move |lua, (cmd, args): (String, Option<Table>)| {
            let perms = perms.clone();
            async move {
                perms
                    .check_run(&cmd)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;

                let mut arg_list = Vec::new();
                if let Some(tbl) = args {
                    let len = tbl.raw_len();
                    for i in 1..=len {
                        if let Ok(s) = tbl.raw_get::<String>(i) {
                            arg_list.push(s);
                        }
                    }
                }

                let output = tokio::process::Command::new(&cmd)
                    .args(&arg_list)
                    .output()
                    .await
                    .map_err(|e| {
                        mlua::Error::RuntimeError(format!("process.exec('{cmd}'): {e}"))
                    })?;

                let res = lua.create_table()?;
                res.set("code", output.status.code().unwrap_or(1))?;
                res.set("ok", output.status.success())?;
                res.set(
                    "stdout",
                    String::from_utf8_lossy(&output.stdout).to_string(),
                )?;
                res.set(
                    "stderr",
                    String::from_utf8_lossy(&output.stderr).to_string(),
                )?;
                Ok(res)
            }
        })?,
    )?;

    t.set(
        "exit",
        lua.create_function(|_, code: Option<i32>| -> LuaResult<()> {
            std::process::exit(code.unwrap_or(0));
        })?,
    )?;

    Ok(t)
}
