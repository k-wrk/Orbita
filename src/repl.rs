use std::io::{self, BufRead, Write};
use std::path::Path;

use anyhow::Result;
use mlua::Value;

use crate::permissions::Permissions;
use crate::runtime::OrbRuntime;

/// Inicia o REPL interativo do Orbita (Luau + TypeLua).
pub async fn run_repl(project_dir: &Path, permissions: Permissions) -> Result<()> {
    let rt = OrbRuntime::new(project_dir.to_path_buf(), permissions, None, Vec::new())?;

    println!("Orbita v{} (Luau / TypeLua REPL)", env!("CARGO_PKG_VERSION"));
    println!("Type Lua/TypeLua code, `.help` for help, or `.exit` to quit.\n");

    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut line = String::new();

    loop {
        print!("ob> ");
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
            println!("REPL commands:");
            println!("  .help   Show this help message");
            println!("  .exit   Exit the REPL");
            println!("Built-in modules via require(\"ob:<mod>\"):");
            println!("  fs, json, env, http, sqlite, embed, html, crypto, path, process");
            continue;
        }

        let expr_attempt = format!("return {trimmed}");
        match rt.eval_value(&expr_attempt, "=repl").await {
            Ok(val) => {
                if !matches!(val, Value::Nil) {
                    println!("{}", format_lua_value(&val));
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

fn format_lua_value(val: &Value) -> String {
    match val {
        Value::Nil => "nil".to_string(),
        Value::Boolean(b) => b.to_string(),
        Value::Integer(n) => n.to_string(),
        Value::Number(f) => f.to_string(),
        Value::String(s) => match s.to_str() {
            Ok(str_val) => format!("{str_val:?}"),
            Err(_) => "<string>".to_string(),
        },
        Value::Table(_) => "<table>".to_string(),
        Value::Function(_) => "<function>".to_string(),
        other => format!("{other:?}"),
    }
}
