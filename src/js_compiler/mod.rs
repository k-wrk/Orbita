use anyhow::Result;

use crate::luax::{is_luax_extension, transpile_luax};

mod expr;
mod islands;
mod lines;
mod split;

use expr::*;
pub use islands::*;
use lines::*;
use split::*;

const JS_RUNTIME_PREAMBLE: &str = include_str!("../../assets/ob_runtime.js");

/// Compiles Lua / TypeLua (`.tyl`) / `.luax` code to modern JavaScript (Gleam → JS style).
pub fn compile_to_js(source: &str, filename: &str) -> Result<String> {
    // 1. If it is `.luax` / `.tylx`, transpile JSX to `ob_jsx(...)` calls first
    let lua_source = if is_luax_extension(filename) {
        transpile_luax(source)?
    } else {
        source.to_string()
    };

    // 2. Remove the shebang if present
    let cleaned = if let Some(rest) = lua_source.strip_prefix("#!") {
        match rest.find('\n') {
            Some(i) => &rest[i + 1..],
            None => "",
        }
    } else {
        &lua_source
    };

    let mut out = String::with_capacity(JS_RUNTIME_PREAMBLE.len() + cleaned.len() * 2);
    out.push_str(JS_RUNTIME_PREAMBLE);
    out.push('\n');

    let mut indent = 0usize;
    let mut paren_depth = 0isize;
    let mut brace_depth = 0isize;
    let lines: Vec<&str> = cleaned.lines().collect();
    let mut i = 0usize;

    while i < lines.len() {
        let raw_line = lines[i].trim();
        i += 1;

        if raw_line.is_empty() {
            out.push('\n');
            continue;
        }

        // Lua line comment
        if let Some(comment) = raw_line.strip_prefix("--") {
            push_indent(&mut out, indent);
            out.push_str("//");
            out.push_str(comment);
            out.push('\n');
            continue;
        }

        // Ignores pure Luau type declarations (`type Foo = ...` / `export type Foo = ...`)
        if raw_line.starts_with("type ") || raw_line.starts_with("export type ") {
            if raw_line.contains('{') && !raw_line.contains('}') {
                while i < lines.len() && !lines[i].contains('}') {
                    i += 1;
                }
                if i < lines.len() {
                    i += 1;
                }
            }
            continue;
        }

        // Block close of a function passed as an argument: `end)`, `end))`, `end,`, `end);`
        if let Some(rest) = raw_line.strip_prefix("end")
            && rest.starts_with([')', ','])
        {
            indent = indent.saturating_sub(1);
            push_indent(&mut out, indent);
            out.push('}');
            out.push_str(rest);
            if !rest.ends_with([',', ';']) {
                out.push(';');
            }
            out.push('\n');
            continue;
        }

        // Block close: `end`
        if raw_line == "end" {
            indent = indent.saturating_sub(1);
            push_indent(&mut out, indent);
            out.push_str("}\n");
            continue;
        }

        // `else`
        if raw_line == "else" {
            indent = indent.saturating_sub(1);
            push_indent(&mut out, indent);
            out.push_str("} else {\n");
            indent += 1;
            continue;
        }

        // `elseif <cond> then`
        if let Some(rest) = raw_line.strip_prefix("elseif ") {
            let cond = rest.strip_suffix(" then").unwrap_or(rest).trim();
            indent = indent.saturating_sub(1);
            push_indent(&mut out, indent);
            out.push_str(&format!("}} else if ({}) {{\n", translate_expr(cond)));
            indent += 1;
            continue;
        }

        // `if <cond> then` (bloco ou inline)
        if let Some(rest) = raw_line.strip_prefix("if ") {
            if let Some(before_end) = rest.strip_suffix(" end")
                && let Some((cond, body)) = before_end.split_once(" then ")
            {
                push_indent(&mut out, indent);
                out.push_str(&format!(
                    "if ({}) {{ {}; }}\n",
                    translate_expr(cond.trim()),
                    translate_statement(body.trim())
                ));
                continue;
            }
            let cond = rest.strip_suffix(" then").unwrap_or(rest).trim();
            push_indent(&mut out, indent);
            out.push_str(&format!("if ({}) {{\n", translate_expr(cond)));
            indent += 1;
            continue;
        }

        // `while <cond> do`
        if let Some(rest) = raw_line.strip_prefix("while ") {
            let cond = rest.strip_suffix(" do").unwrap_or(rest).trim();
            push_indent(&mut out, indent);
            out.push_str(&format!("while ({}) {{\n", translate_expr(cond)));
            indent += 1;
            continue;
        }

        // `for i = start, stop[, step] do` or `for k, v in ipairs/pairs(t) do`
        if let Some(rest) = raw_line.strip_prefix("for ") {
            let header = rest.strip_suffix(" do").unwrap_or(rest).trim();
            if let Some((var, bounds)) = header.split_once('=') {
                let var = strip_type_annotation(var.trim());
                let parts: Vec<&str> = bounds.split(',').map(str::trim).collect();
                let start = parts.first().copied().unwrap_or("0");
                let stop = parts.get(1).copied().unwrap_or("0");
                let step = parts.get(2).copied().unwrap_or("1");
                push_indent(&mut out, indent);
                out.push_str(&format!(
                    "for (let {var} = {}; {var} <= {}; {var} += {}) {{\n",
                    translate_expr(start),
                    translate_expr(stop),
                    translate_expr(step)
                ));
                indent += 1;
                continue;
            } else if let Some((vars, iter_expr)) = header.split_once(" in ") {
                let vars_list: Vec<&str> = vars
                    .split(',')
                    .map(|v| strip_type_annotation(v.trim()))
                    .collect();
                let iter_trimmed = iter_expr.trim();
                push_indent(&mut out, indent);
                if let Some(inner) = iter_trimmed
                    .strip_prefix("ipairs(")
                    .and_then(|s| s.strip_suffix(')'))
                {
                    let idx = vars_list.first().copied().unwrap_or("_i");
                    let val = vars_list.get(1).copied().unwrap_or("_v");
                    out.push_str(&format!(
                        "for (const [{idx}, {val}] of ({}).entries()) {{\n",
                        translate_expr(inner)
                    ));
                } else if let Some(inner) = iter_trimmed
                    .strip_prefix("pairs(")
                    .and_then(|s| s.strip_suffix(')'))
                {
                    let k = vars_list.first().copied().unwrap_or("_k");
                    let v = vars_list.get(1).copied().unwrap_or("_v");
                    out.push_str(&format!(
                        "for (const [{k}, {v}] of Object.entries({})) {{\n",
                        translate_expr(inner)
                    ));
                } else {
                    let v = vars_list.first().copied().unwrap_or("_v");
                    out.push_str(&format!(
                        "for (const {v} of {}) {{\n",
                        translate_expr(iter_trimmed)
                    ));
                }
                indent += 1;
                continue;
            }
        }

        // Top-level `local Foo = require("./bar")` -> `import Foo from "./bar.js";`
        if indent == 0
            && raw_line.starts_with("local ")
            && let Some(import_stmt) = try_translate_require_import(raw_line)
        {
            out.push_str(&import_stmt);
            out.push('\n');
            continue;
        }

        // Top-level `return function(args)` -> `export default function(args) {`
        if indent == 0
            && raw_line.starts_with("return function(")
            && let Some(after_fn) = raw_line.strip_prefix("return function(")
            && let Some((params_raw, after_close)) = after_fn.split_once(')')
        {
            let params = strip_param_types(params_raw);
            if let Some(body) = one_line_body(after_close) {
                out.push_str(&format!(
                    "export default function({params}) {{{}}}\n",
                    one_line_js(&body)
                ));
                continue;
            }
            out.push_str(&format!("export default function({params}) {{\n"));
            indent += 1;
            continue;
        }

        // Top-level `return <Expr>` -> `export default <Expr>;`
        if indent == 0 && paren_depth == 0 && brace_depth == 0 && raw_line.starts_with("return ") {
            let rest = raw_line.strip_prefix("return ").unwrap().trim();
            let translated = translate_expr(rest);
            paren_depth += paren_delta(&translated);
            brace_depth += brace_delta(&translated);
            out.push_str("export default ");
            out.push_str(&translated);
            if paren_depth <= 0 && brace_depth <= 0 {
                paren_depth = 0;
                brace_depth = 0;
                out.push(';');
            }
            out.push('\n');
            continue;
        }

        // `local function nome(args): RetType` ou `function nome(args): RetType`
        if raw_line.starts_with("local function ") || raw_line.starts_with("function ") {
            let is_local = raw_line.starts_with("local function ");
            let rest = raw_line
                .strip_prefix("local function ")
                .or_else(|| raw_line.strip_prefix("function "))
                .unwrap();

            if let Some((name_part, after_paren)) = rest.split_once('(')
                && let Some((params_raw, after_close)) = after_paren.split_once(')')
            {
                let name = name_part.trim();
                let params = strip_param_types(params_raw);
                let export_kw = if !is_local && indent == 0 {
                    "export "
                } else {
                    ""
                };
                push_indent(&mut out, indent);
                if let Some(body) = one_line_body(after_close) {
                    out.push_str(&format!(
                        "{export_kw}function {name}({params}) {{{}}}\n",
                        one_line_js(&body)
                    ));
                    continue;
                }
                out.push_str(&format!("{export_kw}function {name}({params}) {{\n"));
                indent += 1;
                continue;
            }
        }

        // A function passed as an argument that opens a block: `onMount(function()`, `local stop = on(function(a)`,
        // or one that is returned: `return function()`.
        if let Some(pos) = raw_line.rfind("function(")
            && !raw_line.starts_with("local function ")
            && !raw_line.starts_with("function ")
            && raw_line.ends_with(')')
            && let Some(params_raw) = raw_line[pos + 9..].strip_suffix(')')
            && !params_raw.contains(')')
        {
            let prefix = &raw_line[..pos];
            let params = strip_param_types(params_raw);
            push_indent(&mut out, indent);
            let prefix = match prefix.strip_prefix("local ") {
                Some(rest) => format!("let {rest}"),
                None => prefix.to_string(),
            };
            out.push_str(&format!("{prefix}({params}) => {{\n"));
            indent += 1;
            continue;
        }

        // Plain statement (`local x: number = ...`, `return ...`, calls, lines inside `return (...)` or `{ ... }`)
        let translated = if brace_depth > 0 {
            translate_multiline_table_line(raw_line)
        } else {
            translate_statement(raw_line)
        };
        paren_depth += paren_delta(&translated);
        brace_depth += brace_delta(&translated);
        push_indent(&mut out, indent);
        out.push_str(&translated);
        if paren_depth <= 0 && brace_depth <= 0 {
            paren_depth = 0;
            brace_depth = 0;
            out.push(';');
        }
        out.push('\n');
    }

    Ok(out)
}

/// The body of a function written on one line (`local function inc() n = n + 1 end`): what follows the parameter list,
/// without the closing `end` and without a return type. `None` when the line only opens a block.
fn one_line_body(after_close: &str) -> Option<String> {
    let tail = after_close.trim();
    let body = if tail == "end" {
        ""
    } else {
        tail.strip_suffix(" end")?
    };
    let mut body = body.trim();
    // `function f(): number return 1 end`: drop a one-word return type.
    if let Some(rest) = body.strip_prefix(':') {
        body = rest.trim().split_once(' ').map_or("", |(_, b)| b.trim());
    }
    Some(body.to_string())
}

fn one_line_js(body: &str) -> String {
    if body.is_empty() {
        String::new()
    } else {
        format!(" {}; ", translate_statement(body))
    }
}

fn push_indent(out: &mut String, indent: usize) {
    for _ in 0..indent {
        out.push_str("  ");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_typelua_and_luax_to_js() {
        let src = r#"
type User = {
    name: string,
}

function Greeting(props: { name: string })
    local msg: string = "Olá, " .. props.name
    return <div class="badge"><span>{msg}</span></div>
end
"#;
        let js = compile_to_js(src, "greeting.luax").unwrap();
        assert!(js.contains("export function Greeting(props) {"));
        assert!(js.contains(r#"let msg = "Olá, " + props.name;"#));
        assert!(js.contains(r#"ob_jsx("div", { "class": "badge" }, [ob_jsx("span", {}, [msg])])"#));
    }

    #[test]
    fn handles_multiline_return_export_default_and_island_hooks() {
        let src = r#"
local function Counter(props: { initial: number })
    local count, setCount = useState(props.initial or 0)
    return (
        <button onClick={function() setCount(count + 1) end}>
            Clicks: {count}
        </button>
    )
end

return Counter
"#;
        let js = compile_to_js(src, "counter.luax").unwrap();
        assert!(
            !js.contains("return (;"),
            "must not emit invalid 'return (;'"
        );
        assert!(js.contains("let [count, setCount] = useState(props.initial || 0);"));
        assert!(js.contains("() => { setCount(count + 1); }"));
        assert!(js.contains("export default Counter;"));
    }

    #[test]
    fn supports_reactive_signal_and_require_es_imports() {
        let src = r#"
local store = require("./kanban_store")
local Card = require("./kanban_card.luax")

return function(props)
    local state = reactive({ open = false })
    local count = signal(0)
    return (
        <div>
            <Card title={store.title} count={count()} />
            <button onClick={function() state.open = not state.open end}>Toggle</button>
        </div>
    )
end
"#;
        let js = compile_to_js(src, "board.luax").unwrap();
        assert!(js.contains(r#"import store from "./kanban_store.js";"#));
        assert!(js.contains(r#"import Card from "./kanban_card.js";"#));
        assert!(js.contains("export function reactive(initial)"));
        assert!(js.contains("export function signal(initial)"));
        assert!(js.contains("globalThis.__ob_rt"));
        assert!(js.contains("let state = reactive({ open: false });"));
    }
}

#[cfg(test)]
mod one_line_functions {
    use super::*;

    /// A function written on one line used to leave its block open, so the next function nested inside it and the
    /// island never ran, with no error from the compiler.
    #[test]
    fn a_function_on_one_line_closes_itself() {
        let src = "local state = reactive({ n = 0 })\n\
local function inc() state.n = state.n + 1 end\n\
local function dec() state.n = state.n - 1 end\n\
local function noop() end\n\
return function() return <b>{state.n}</b> end\n";
        let js = compile_to_js(src, "c.luax").unwrap();
        assert!(
            js.contains("function inc() { state.n = state.n + 1; }"),
            "{js}"
        );
        assert!(
            js.contains("function dec() { state.n = state.n - 1; }"),
            "{js}"
        );
        assert!(js.contains("function noop() {}"), "{js}");
        assert!(
            js.contains("export default function() { return ob_jsx(\"b\""),
            "{js}"
        );
        let opens = js.matches('{').count();
        let closes = js.matches('}').count();
        assert_eq!(opens, closes, "unbalanced braces:\n{js}");
    }

    /// `onMount(function() ... end)` spans several lines: it used to come out as `onMount(function()` followed by
    /// loose statements and a second `export default`.
    #[test]
    fn a_function_passed_as_an_argument_can_span_lines() {
        let src = "local box = ref()\nonMount(function()\n    log(1)\n    return function() log(2) end\nend)\nlocal stop = watch(function(a, b)\n    log(a)\nend, 5)\nreturn function() return <i>x</i> end\n";
        let js = compile_to_js(src, "c.luax").unwrap();
        assert!(
            js.contains("onMount(() => {\n  log(1);\n  return () => { log(2); }"),
            "{js}"
        );
        assert!(js.contains("\n});\n"), "{js}");
        assert!(js.contains("let stop = watch((a, b) => {"), "{js}");
        assert!(js.contains("\n}, 5);"), "{js}");
        assert_eq!(js.matches("export default").count(), 1, "{js}");
        assert_eq!(js.matches('{').count(), js.matches('}').count(), "{js}");
    }

    #[test]
    fn the_runtime_exports_the_lifecycle_hooks() {
        for name in ["ref", "onMount", "onCleanup"] {
            assert!(
                JS_RUNTIME_PREAMBLE.contains(&format!("export function {name}(")),
                "{name}"
            );
        }
        assert!(JS_RUNTIME_PREAMBLE.contains("return unmount;"));
    }

    #[test]
    fn a_function_that_opens_a_block_still_does() {
        let js = compile_to_js("local function f(a)\n    return a\nend\n", "c.tyl").unwrap();
        assert!(js.contains("function f(a) {\n"), "{js}");
    }
}

#[cfg(test)]
mod fuzz_regressions {
    use super::*;

    /// Found by `cargo fuzz run luax`: slicing a `&str` two bytes wide panicked when a
    /// multibyte character sat at the cut.
    #[test]
    fn multibyte_characters_do_not_panic_the_expression_translator() {
        let _ = compile_to_js(
            "local x = \u{9b}iv class=ss=\"a\">{local x = \u{9b}iv nr",
            "t.tyl",
        );
        let _ = compile_to_js("local s = \"é\" .. \"ü\" == 1 ~= 2", "t.tyl");
    }
}
