use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::sync::{Arc, Mutex};

use mlua::{
    AnyUserData, Function, Lua, RegistryKey, Result as LuaResult, Table, UserData, UserDataMethods,
    Value,
};

use crate::runtime::stdlib::RuntimeContext;

// ============================================================================
// Pure Formatting Helpers (Charm Lipgloss + SymfonyStyle inspired)
// ============================================================================

fn ansi_wrap(code: &str, text: &str) -> String {
    crate::style::Style::stdout().paint(code, text)
}

pub fn render_box(title: &str, body: &str) -> String {
    let lines: Vec<&str> = body.lines().collect();
    let max_body = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    let inner_w = max_body.max(title.chars().count() + 2).max(20);

    let mut out = String::new();
    if title.is_empty() {
        out.push_str(&format!("╭{}╮\n", "─".repeat(inner_w + 2)));
    } else {
        let title_len = title.chars().count();
        let right_dashes = inner_w.saturating_sub(title_len + 1);
        out.push_str(&format!(
            "╭─ {} {}╮\n",
            ansi_wrap("1;36", title),
            "─".repeat(right_dashes)
        ));
    }
    for line in &lines {
        let pad = inner_w.saturating_sub(line.chars().count());
        out.push_str(&format!("│ {}{} │\n", line, " ".repeat(pad)));
    }
    if lines.is_empty() {
        out.push_str(&format!("│ {} │\n", " ".repeat(inner_w)));
    }
    out.push_str(&format!("╰{}╯", "─".repeat(inner_w + 2)));
    out
}

pub fn render_table(headers: &[String], rows: &[Vec<String>]) -> String {
    let cols = headers
        .len()
        .max(rows.iter().map(|r| r.len()).max().unwrap_or(0));
    if cols == 0 {
        return String::new();
    }
    let mut widths = vec![0usize; cols];
    for (i, h) in headers.iter().enumerate() {
        widths[i] = widths[i].max(h.chars().count());
    }
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            widths[i] = widths[i].max(cell.chars().count());
        }
    }

    let make_border = |left: &str, mid: &str, right: &str| -> String {
        let segs: Vec<String> = widths.iter().map(|w| "─".repeat(w + 2)).collect();
        format!("{left}{}{right}", segs.join(mid))
    };

    let mut out = String::new();
    out.push_str(&make_border("┌", "┬", "┐"));
    out.push('\n');

    if !headers.is_empty() {
        out.push('│');
        for (i, w) in widths.iter().enumerate() {
            let h = headers.get(i).map(|s| s.as_str()).unwrap_or("");
            let pad = w.saturating_sub(h.chars().count());
            out.push_str(&format!(" {}{} │", ansi_wrap("1;34", h), " ".repeat(pad)));
        }
        out.push('\n');
        out.push_str(&make_border("├", "┼", "┤"));
        out.push('\n');
    }

    for row in rows {
        out.push('│');
        for (i, w) in widths.iter().enumerate() {
            let cell = row.get(i).map(|s| s.as_str()).unwrap_or("");
            let pad = w.saturating_sub(cell.chars().count());
            out.push_str(&format!(" {}{} │", cell, " ".repeat(pad)));
        }
        out.push('\n');
    }
    out.push_str(&make_border("└", "┴", "┘"));
    out
}

pub fn render_progress_bar(current: u64, total: u64, width: usize, label: &str) -> String {
    let total = total.max(1);
    let clamped = current.min(total);
    let pct = (clamped * 100) / total;
    let filled = ((clamped as usize) * width) / (total as usize);
    let empty = width.saturating_sub(filled);
    format!(
        "[{}{}] {:>3}% ({}/{}) {}",
        "█".repeat(filled),
        "░".repeat(empty),
        pct,
        clamped,
        total,
        label
    )
}

// ============================================================================
// Command Option & Parser
// ============================================================================

#[derive(Clone)]
struct OptSpec {
    name: String,
    flag: String,
    short: Option<String>,
    val_type: String,
    default: Option<serde_json::Value>,
    required: bool,
    description: String,
}

struct CmdEntry {
    name: String,
    description: String,
    options: Vec<OptSpec>,
    handler: RegistryKey,
}

#[derive(Clone)]
struct OrbCliApp {
    name: String,
    version: String,
    description: String,
    commands: Arc<Mutex<Vec<CmdEntry>>>,
    default_args: Arc<Vec<String>>,
}

impl OrbCliApp {
    fn format_help(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "{} {}\n",
            ansi_wrap("1;34", &self.name),
            self.version
        ));
        if !self.description.is_empty() {
            out.push_str(&format!("{}\n", self.description));
        }
        out.push_str(&format!("\nUsage:\n  {} <command> [options]\n", self.name));
        let guard = self.commands.lock().unwrap();
        if !guard.is_empty() {
            out.push_str("\nCommands:\n");
            let max_len = guard.iter().map(|c| c.name.len()).max().unwrap_or(10);
            for c in guard.iter() {
                let pad = max_len.saturating_sub(c.name.len()) + 2;
                out.push_str(&format!(
                    "  {}{}{}\n",
                    ansi_wrap("1;36", &c.name),
                    " ".repeat(pad),
                    c.description
                ));
            }
        }
        out.push_str(
            "\nGlobal Flags:\n  -h, --help      Show help\n  -V, --version   Show version\n",
        );
        out
    }

    fn format_cmd_help(&self, cmd: &CmdEntry) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "{} {} — {}\n",
            ansi_wrap("1;34", &self.name),
            ansi_wrap("1;36", &cmd.name),
            cmd.description
        ));
        out.push_str(&format!(
            "\nUsage:\n  {} {} [options]\n",
            self.name, cmd.name
        ));
        if !cmd.options.is_empty() {
            out.push_str("\nOptions:\n");
            for opt in &cmd.options {
                let short_str = opt
                    .short
                    .as_ref()
                    .map(|s| format!("{s}, "))
                    .unwrap_or_else(|| "    ".to_string());
                let req = if opt.required { " (required)" } else { "" };
                out.push_str(&format!(
                    "  {}{:<16} [{}]{} {}\n",
                    short_str, opt.flag, opt.val_type, req, opt.description
                ));
            }
        }
        out
    }
}

fn parse_cmd_args(lua: &Lua, specs: &[OptSpec], raw_args: &[String]) -> LuaResult<Table> {
    let parsed = lua.create_table()?;
    let positional = lua.create_table()?;
    let mut pos_idx = 1usize;

    // Set defaults first
    let mut flag_map: HashMap<String, usize> = HashMap::new();
    for (idx, opt) in specs.iter().enumerate() {
        flag_map.insert(opt.flag.clone(), idx);
        if let Some(ref s) = opt.short {
            flag_map.insert(s.clone(), idx);
        }
        if let Some(ref def) = opt.default {
            parsed.set(opt.name.as_str(), mlua::LuaSerdeExt::to_value(lua, def)?)?;
        } else if opt.val_type == "boolean" {
            parsed.set(opt.name.as_str(), false)?;
        }
    }

    let mut i = 0usize;
    while i < raw_args.len() {
        let tok = &raw_args[i];
        if tok.starts_with('-') {
            let (flag_part, inline_val) = match tok.split_once('=') {
                Some((f, v)) => (f, Some(v.to_string())),
                None => (tok.as_str(), None),
            };
            if let Some(&spec_idx) = flag_map.get(flag_part) {
                let spec = &specs[spec_idx];
                if spec.val_type == "boolean" {
                    let b = match inline_val.as_deref() {
                        Some("false" | "0" | "no") => false,
                        _ => true,
                    };
                    parsed.set(spec.name.as_str(), b)?;
                } else {
                    let raw_val = if let Some(v) = inline_val {
                        v
                    } else if i + 1 < raw_args.len() {
                        i += 1;
                        raw_args[i].clone()
                    } else {
                        return Err(mlua::Error::RuntimeError(format!(
                            "ob:cli option '{flag_part}' expects a value"
                        )));
                    };
                    if spec.val_type == "number" {
                        let num: f64 = raw_val.parse().map_err(|_| {
                            mlua::Error::RuntimeError(format!(
                                "ob:cli option '{flag_part}' expects a number, got '{raw_val}'"
                            ))
                        })?;
                        if num.fract() == 0.0 && num >= i32::MIN as f64 && num <= i32::MAX as f64 {
                            parsed.set(spec.name.as_str(), num as i32)?;
                        } else {
                            parsed.set(spec.name.as_str(), num)?;
                        }
                    } else {
                        parsed.set(spec.name.as_str(), raw_val)?;
                    }
                }
            } else {
                // Unknown flag: store best-effort by stripped name
                let key = flag_part.trim_start_matches('-').replace('-', "_");
                if let Some(v) = inline_val {
                    parsed.set(key, v)?;
                } else {
                    parsed.set(key, true)?;
                }
            }
        } else {
            positional.set(pos_idx, tok.as_str())?;
            pos_idx += 1;
        }
        i += 1;
    }

    // Validate required options
    for opt in specs {
        if opt.required {
            let val: Value = parsed.get(opt.name.as_str())?;
            if matches!(val, Value::Nil) {
                return Err(mlua::Error::RuntimeError(format!(
                    "ob:cli missing required option '{}'",
                    opt.flag
                )));
            }
        }
    }

    parsed.set("_", positional)?;
    Ok(parsed)
}

impl UserData for OrbCliApp {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // app:command(name, description, opts_or_fn, fn?) -> app
        methods.add_function(
            "command",
            |lua,
             (ud, name, desc, third, fourth): (
                AnyUserData,
                String,
                String,
                Value,
                Option<Function>,
            )| {
                let app = ud.borrow::<OrbCliApp>()?.clone();
                let (opts_tbl, handler_fn) = match (third, fourth) {
                    (Value::Function(f), None) => (None, f),
                    (Value::Table(t), Some(f)) => (Some(t), f),
                    (Value::Nil, Some(f)) => (None, f),
                    _ => {
                        return Err(mlua::Error::RuntimeError(
                            "ob:cli command(name, desc, [options], handler) invalid arguments"
                                .into(),
                        ));
                    }
                };

                let mut options = Vec::new();
                if let Some(tbl) = opts_tbl {
                    for pair in tbl.sequence_values::<Table>() {
                        let o = pair?;
                        let opt_name: String = o.get("name")?;
                        let flag: String = o
                            .get::<String>("flag")
                            .unwrap_or_else(|_| format!("--{}", opt_name.replace('_', "-")));
                        let short: Option<String> = o.get("short").ok();
                        let val_type: String = o
                            .get::<String>("type")
                            .unwrap_or_else(|_| "string".to_string());
                        let required: bool = o.get("required").unwrap_or(false);
                        let description: String = o.get("description").unwrap_or_default();
                        let default_val: Value = o.get("default").unwrap_or(Value::Nil);
                        let default = if matches!(default_val, Value::Nil) {
                            None
                        } else {
                            Some(mlua::LuaSerdeExt::from_value(lua, default_val)?)
                        };
                        options.push(OptSpec {
                            name: opt_name,
                            flag,
                            short,
                            val_type,
                            default,
                            required,
                            description,
                        });
                    }
                }

                let key = lua.create_registry_value(handler_fn)?;
                app.commands.lock().unwrap().push(CmdEntry {
                    name,
                    description: desc,
                    options,
                    handler: key,
                });
                Ok(ud)
            },
        );

        // app:help() -> string
        methods.add_method("help", |_, this, ()| Ok(this.format_help()));

        // app:run(args?) -> result
        methods.add_method("run", |lua, this, args_opt: Option<Table>| {
            let argv: Vec<String> = if let Some(tbl) = args_opt {
                let mut v = Vec::new();
                for item in tbl.sequence_values::<String>() {
                    v.push(item?);
                }
                v
            } else {
                (*this.default_args).clone()
            };

            if argv.is_empty() || argv[0] == "-h" || argv[0] == "--help" || argv[0] == "help" {
                println!("\n{}", this.format_help());
                return Ok(Value::Nil);
            }
            if argv[0] == "-V" || argv[0] == "--version" {
                println!("\n{} {}\n", this.name, this.version);
                return Ok(Value::Nil);
            }

            let cmd_name = &argv[0];
            let rest = &argv[1..];

            let (specs, handler_fn, cmd_help) = {
                let guard = this.commands.lock().unwrap();
                let Some(entry) = guard.iter().find(|c| c.name == *cmd_name) else {
                    return Err(mlua::Error::RuntimeError(format!(
                        "unknown command '{cmd_name}'. Run with --help to list commands."
                    )));
                };
                let help = this.format_cmd_help(entry);
                let func = lua.registry_value::<Function>(&entry.handler)?;
                (entry.options.clone(), func, help)
            };

            if rest.iter().any(|a| a == "-h" || a == "--help") {
                println!("\n{cmd_help}");
                return Ok(Value::Nil);
            }

            let parsed_args = parse_cmd_args(lua, &specs, rest)?;
            let io_tbl = build_io_table(lua)?;
            println!();
            let res = handler_fn.call::<Value>((parsed_args, io_tbl));
            println!();
            res
        });
    }
}

// ============================================================================
// Terminal IO Helpers (Charm + SymfonyStyle)
// ============================================================================

fn build_io_table(lua: &Lua) -> LuaResult<Table> {
    let io_tbl = lua.create_table()?;

    io_tbl.set(
        "title",
        lua.create_function(|_, text: String| {
            println!(
                "{}\n{}\n",
                ansi_wrap("1;34", &text),
                "═".repeat(text.chars().count().max(4))
            );
            Ok(())
        })?,
    )?;

    io_tbl.set(
        "info",
        lua.create_function(|_, msg: String| {
            println!("{} {msg}", ansi_wrap("1;36", "ℹ"));
            Ok(())
        })?,
    )?;

    io_tbl.set(
        "success",
        lua.create_function(|_, msg: String| {
            println!("{} {msg}", ansi_wrap("1;32", "✓"));
            Ok(())
        })?,
    )?;

    io_tbl.set(
        "warn",
        lua.create_function(|_, msg: String| {
            println!("{} {msg}", ansi_wrap("1;33", "⚠"));
            Ok(())
        })?,
    )?;

    io_tbl.set(
        "error",
        lua.create_function(|_, msg: String| {
            eprintln!("{} {msg}", crate::style::Style::stderr().paint("1;31", "✖"));
            Ok(())
        })?,
    )?;

    io_tbl.set(
        "box",
        lua.create_function(|_, (title, body): (String, String)| {
            let rendered = render_box(&title, &body);
            println!("{rendered}\n");
            Ok(rendered)
        })?,
    )?;

    io_tbl.set(
        "table",
        lua.create_function(|_, (headers_tbl, rows_tbl): (Table, Table)| {
            let mut headers = Vec::new();
            for h in headers_tbl.sequence_values::<Value>() {
                headers.push(lua_val_display(h?));
            }
            let mut rows = Vec::new();
            for r in rows_tbl.sequence_values::<Table>() {
                let mut cells = Vec::new();
                for c in r?.sequence_values::<Value>() {
                    cells.push(lua_val_display(c?));
                }
                rows.push(cells);
            }
            let rendered = render_table(&headers, &rows);
            println!("{rendered}\n");
            Ok(rendered)
        })?,
    )?;

    io_tbl.set(
        "progress",
        lua.create_function(|_, (current, total, label): (u64, u64, Option<String>)| {
            let bar = render_progress_bar(current, total, 24, label.as_deref().unwrap_or(""));
            if current >= total {
                println!("\r{bar}");
            } else {
                print!("\r{bar}");
                let _ = io::stdout().flush();
            }
            Ok(bar)
        })?,
    )?;

    io_tbl.set(
        "ask",
        lua.create_function(|_, (prompt, default): (String, Option<String>)| {
            if let Some(ref d) = default {
                print!("{} {} [{}]: ", ansi_wrap("1;34", "?"), prompt, d);
            } else {
                print!("{} {}: ", ansi_wrap("1;34", "?"), prompt);
            }
            let _ = io::stdout().flush();
            let mut line = String::new();
            io::stdin()
                .lock()
                .read_line(&mut line)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:cli ask: {e}")))?;
            let trimmed = line.trim().to_string();
            if trimmed.is_empty() {
                Ok(default.unwrap_or_default())
            } else {
                Ok(trimmed)
            }
        })?,
    )?;

    io_tbl.set(
        "confirm",
        lua.create_function(|_, (prompt, default): (String, Option<bool>)| {
            let def = default.unwrap_or(false);
            let hint = if def { "Y/n" } else { "y/N" };
            print!("{} {} [{}]: ", ansi_wrap("1;34", "?"), prompt, hint);
            let _ = io::stdout().flush();
            let mut line = String::new();
            io::stdin()
                .lock()
                .read_line(&mut line)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:cli confirm: {e}")))?;
            let ans = line.trim().to_ascii_lowercase();
            if ans.is_empty() {
                Ok(def)
            } else {
                Ok(matches!(
                    ans.as_str(),
                    "y" | "yes" | "s" | "sim" | "1" | "true"
                ))
            }
        })?,
    )?;

    io_tbl.set(
        "choose",
        lua.create_function(|lua, (prompt, choices_tbl): (String, Table)| {
            let mut choices = Vec::new();
            for c in choices_tbl.sequence_values::<String>() {
                choices.push(c?);
            }
            if choices.is_empty() {
                return Ok(Value::Nil);
            }
            println!("{} {}", ansi_wrap("1;34", "?"), prompt);
            for (i, c) in choices.iter().enumerate() {
                println!("  {}. {}", ansi_wrap("1;36", &(i + 1).to_string()), c);
            }
            print!("Select [1-{}]: ", choices.len());
            let _ = io::stdout().flush();
            let mut line = String::new();
            io::stdin()
                .lock()
                .read_line(&mut line)
                .map_err(|e| mlua::Error::RuntimeError(format!("ob:cli choose: {e}")))?;
            let idx = line
                .trim()
                .parse::<usize>()
                .ok()
                .filter(|&n| n >= 1 && n <= choices.len())
                .unwrap_or(1);
            Ok(Value::String(lua.create_string(choices[idx - 1].as_str())?))
        })?,
    )?;

    Ok(io_tbl)
}

fn lua_val_display(v: Value) -> String {
    match v {
        Value::Nil => String::new(),
        Value::Boolean(b) => b.to_string(),
        Value::Integer(n) => n.to_string(),
        Value::Number(f) => f.to_string(),
        Value::String(s) => s.to_str().map(|x| x.to_string()).unwrap_or_default(),
        other => format!("{other:?}"),
    }
}

/// Builds `require("ob:cli")`: subcommand parser + Charm/SymfonyStyle terminal UI.
pub fn build_cli_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;
    let script_args = ctx.script_args.clone();

    t.set(
        "new",
        lua.create_function(
            move |lua, (name, version, description): (String, Option<String>, Option<String>)| {
                lua.create_userdata(OrbCliApp {
                    name,
                    version: version.unwrap_or_else(|| "0.1.0".to_string()),
                    description: description.unwrap_or_default(),
                    commands: Arc::new(Mutex::new(Vec::new())),
                    default_args: script_args.clone(),
                })
            },
        )?,
    )?;

    let io_tbl = build_io_table(lua)?;
    // Expose `cli.io` and also mirror top-level `cli.box`, `cli.table`, `cli.title`, etc.
    for pair in io_tbl.pairs::<String, Value>() {
        let (k, v) = pair?;
        t.set(k, v)?;
    }
    t.set("io", io_tbl)?;

    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_box_table_and_progress_cleanly() {
        let b = render_box("Orbita", "Hello\nWorld");
        assert!(b.contains("╭─"));
        assert!(b.contains("Hello"));
        assert!(b.contains("╰"));

        let tbl = render_table(
            &["Name".into(), "Status".into()],
            &[vec!["db".into(), "ok".into()]],
        );
        assert!(tbl.contains("┌"));
        assert!(tbl.contains("db"));
        assert!(tbl.contains("└"));

        let bar = render_progress_bar(5, 10, 10, "sync");
        assert!(bar.contains("50%"));
        assert!(bar.contains("(5/10)"));
    }

    #[tokio::test]
    async fn cli_app_parses_flags_and_dispatches_subcommand() {
        use crate::permissions::Permissions;
        use crate::runtime::OrbRuntime;

        let rt = OrbRuntime::new(
            std::path::PathBuf::from("."),
            Permissions::default(),
            None,
            vec![],
        )
        .unwrap();

        rt.eval_source(
            r#"
            local cli = require("ob:cli")
            local app = cli.new("demo", "1.0.0", "Demo CLI")
            local captured = nil

            app:command("prune", "Prune old items", {
                { name = "days", flag = "--days", type = "number", default = 30 },
                { name = "dry_run", flag = "--dry-run", type = "boolean", default = false },
            }, function(args, io)
                captured = { days = args.days, dry = args.dry_run, pos = args._[1] }
                return captured
            end)

            local res = app:run({ "prune", "--days=45", "--dry-run", "users" })
            assert(res.days == 45)
            assert(res.dry == true)
            assert(res.pos == "users")
            "#,
            "@cli_test",
        )
        .await
        .unwrap();
    }
}
