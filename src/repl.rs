use std::io::{self, BufRead, Write};
use std::path::Path;

use anyhow::Result;
use mlua::Value;

use crate::permissions::Permissions;
use crate::runtime::OrbRuntime;

/// Starts the project interactive console (`ob console` / `ob tinker`, Rails Console / Laravel Tinker style),
/// preloading `config`, `cache`, `auth`, `i18n`, `json`, `crypto` and `db` (the project default connection).
pub async fn run_console(project_dir: &Path, permissions: Permissions) -> Result<()> {
    let rt = OrbRuntime::new(project_dir.to_path_buf(), permissions, None, Vec::new())?;
    let preload = r#"
        config = require("ob:config")
        cache = require("ob:cache")
        auth = require("ob:auth")
        i18n = require("ob:i18n")
        json = require("ob:json")
        crypto = require("ob:crypto")
        db_mod = require("ob:db")
        local ok, conn = pcall(function() return db_mod.default() end)
        if ok then db = conn end
    "#;
    let _ = rt.eval_source(preload, "=console_preload").await;

    println!(
        "Orbita v{} Console (tinker) — preloaded: db, config, cache, auth, i18n, json, crypto",
        env!("CARGO_PKG_VERSION")
    );
    println!("Type Lua/TypeLua expressions, `.help` for help, or `.exit` to quit.\n");
    run_interactive_loop(&rt, "console> ").await
}

/// Starts the interactive Orbita REPL (Luau + TypeLua).
pub async fn run_repl(project_dir: &Path, permissions: Permissions) -> Result<()> {
    let rt = OrbRuntime::new(project_dir.to_path_buf(), permissions, None, Vec::new())?;

    println!(
        "Orbita v{} (Luau / TypeLua REPL)",
        env!("CARGO_PKG_VERSION")
    );
    println!("Type Lua/TypeLua code, `.help` for help, or `.exit` to quit.\n");

    run_interactive_loop(&rt, "ob> ").await
}

async fn run_interactive_loop(rt: &OrbRuntime, prompt: &str) -> Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut line = String::new();

    loop {
        print!("{prompt}");
        stdout.flush()?;
        line.clear();

        let bytes = reader.read_line(&mut line)?;
        if bytes == 0 {
            println!();
            break;
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == ".exit" || trimmed == ".quit" {
            break;
        }
        if trimmed == ".help" {
            println!("REPL / Console commands:");
            println!("  .help   Show this help message");
            println!("  .exit   Exit the session");
            println!("Built-in modules via require(\"ob:<mod>\"):");
            println!(
                "  http, router, db, cache, auth, i18n, config, fs, json, crypto, embed, html, queue, cron"
            );
            continue;
        }

        let expr_attempt = format!("return {trimmed}");
        match rt.eval_value(&expr_attempt, "=repl").await {
            Ok(val) => {
                if !matches!(val, Value::Nil) {
                    println!("{}", format_lua_value(rt.lua(), &val));
                }
            }
            Err(_) => {
                if let Err(err) = rt.eval_source(trimmed, "=repl").await {
                    eprintln!("error: {err}");
                }
            }
        }
    }

    Ok(())
}

fn format_lua_value(lua: &mlua::Lua, val: &Value) -> String {
    match val {
        Value::Nil => "nil".to_string(),
        Value::Boolean(b) => b.to_string(),
        Value::Integer(n) => n.to_string(),
        Value::Number(f) => f.to_string(),
        Value::String(s) => match s.to_str() {
            Ok(str_val) => format!("{str_val:?}"),
            Err(_) => "<string>".to_string(),
        },
        Value::Table(_) => {
            if let Ok(jv) = mlua::LuaSerdeExt::from_value::<serde_json::Value>(lua, val.clone())
                && let Ok(pretty) = serde_json::to_string_pretty(&jv)
            {
                return pretty;
            }
            "<table>".to_string()
        }
        Value::Function(_) => "<function>".to_string(),
        other => format!("{other:?}"),
    }
}
