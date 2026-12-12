use anyhow::Result;

use crate::luax::{is_luax_extension, transpile_luax};

const JS_RUNTIME_PREAMBLE: &str = include_str!("../assets/ob_runtime.js");

/// Compila código Lua / TypeLua (`.tyl`) / `.luax` para JavaScript moderno (estilo Gleam → JS).
pub fn compile_to_js(source: &str, filename: &str) -> Result<String> {
    // 1. Se for `.luax` / `.tylx`, transpila JSX para chamadas `ob_jsx(...)` primeiro
    let lua_source = if is_luax_extension(filename) {
        transpile_luax(source)?
    } else {
        source.to_string()
    };

    // 2. Remove shebang se existir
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

        // Comentário de linha Lua
        if let Some(comment) = raw_line.strip_prefix("--") {
            push_indent(&mut out, indent);
            out.push_str("//");
            out.push_str(comment);
            out.push('\n');
            continue;
        }

        // Ignora declarações puras de tipo Luau (`type Foo = ...` / `export type Foo = ...`)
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

        // Fechamento de bloco: `end`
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

        // `for i = start, stop[, step] do` ou `for k, v in ipairs/pairs(t) do`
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
            && let Some((params_raw, _after_close)) = after_fn.split_once(')')
        {
            let params = strip_param_types(params_raw);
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
                && let Some((params_raw, _after_close)) = after_paren.split_once(')')
            {
                let name = name_part.trim();
                let params = strip_param_types(params_raw);
                let export_kw = if !is_local && indent == 0 {
                    "export "
                } else {
                    ""
                };
                push_indent(&mut out, indent);
                out.push_str(&format!("{export_kw}function {name}({params}) {{\n"));
                indent += 1;
                continue;
            }
        }

        // Statement comum (`local x: number = ...`, `return ...`, chamadas, linhas dentro de `return (...)` ou `{ ... }`)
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

fn try_translate_require_import(line: &str) -> Option<String> {
    let rest = line.strip_prefix("local ")?.trim();
    let (lhs, rhs) = rest.split_once('=')?;
    let ident = strip_type_annotation(lhs.trim()).trim();
    if ident.is_empty() || !ident.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    let rhs = rhs.trim();
    let inner = rhs.strip_prefix("require(")?.strip_suffix(')')?.trim();
    let raw_spec = if (inner.starts_with('"') && inner.ends_with('"'))
        || (inner.starts_with('\'') && inner.ends_with('\''))
    {
        &inner[1..inner.len() - 1]
    } else {
        return None;
    };
    if raw_spec.starts_with("ob:") {
        return None;
    }
    let stripped = raw_spec
        .strip_suffix(".luax")
        .or_else(|| raw_spec.strip_suffix(".tylx"))
        .or_else(|| raw_spec.strip_suffix(".tyl"))
        .or_else(|| raw_spec.strip_suffix(".lua"))
        .unwrap_or(raw_spec);
    let spec = if stripped.ends_with(".js") || stripped.ends_with(".mjs") {
        stripped.to_string()
    } else {
        format!("{stripped}.js")
    };
    Some(format!("import {ident} from \"{spec}\";"))
}

fn brace_delta(s: &str) -> isize {
    let bytes = s.as_bytes();
    let mut delta = 0isize;
    let mut i = 0usize;
    let mut in_str: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_str {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                in_str = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' || b == b'`' {
            in_str = Some(b);
        } else if b == b'{' {
            delta += 1;
        } else if b == b'}' {
            delta -= 1;
        }
        i += 1;
    }
    delta
}

fn translate_multiline_table_line(line: &str) -> String {
    let trimmed = line.trim();
    if trimmed.starts_with('}') {
        return translate_expr(trimmed);
    }
    let has_trailing_comma = trimmed.ends_with(',');
    let body = trimmed.strip_suffix(',').unwrap_or(trimmed).trim();
    if let Some((lhs, rhs)) = split_top_level_assign(body) {
        let key = lhs.trim();
        let val = translate_expr(rhs.trim());
        // Convert empty `{}` array fallback inside reactive stores safely
        let comma = if has_trailing_comma { "," } else { "" };
        return format!("{key}: {val}{comma}");
    }
    translate_expr(trimmed)
}

fn split_top_level_assign(s: &str) -> Option<(&str, &str)> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut depth = 0isize;
    let mut in_str: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_str {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                in_str = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => in_str = Some(b),
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'=' if depth == 0 => {
                let prev = if i > 0 { bytes[i - 1] } else { 0 };
                let next = bytes.get(i + 1).copied().unwrap_or(0);
                if prev != b'='
                    && prev != b'~'
                    && prev != b'!'
                    && prev != b'<'
                    && prev != b'>'
                    && next != b'='
                {
                    return Some((&s[..i], &s[i + 1..]));
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn paren_delta(s: &str) -> isize {
    let bytes = s.as_bytes();
    let mut delta = 0isize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let q = bytes[i];
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == q {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                continue;
            }
            b'(' | b'[' => delta += 1,
            b')' | b']' => delta -= 1,
            _ => {}
        }
        i += 1;
    }
    delta
}

fn translate_statement(stmt: &str) -> String {
    // Suporte a desestruturação múltipla estilo Lua: `local count, setCount = useState(0)`
    if let Some(rest) = stmt.strip_prefix("local ") {
        if let Some((lhs, rhs)) = rest.split_once('=') {
            let lhs_trim = lhs.trim();
            if lhs_trim.contains(',') {
                let names: Vec<&str> = lhs_trim
                    .split(',')
                    .map(|p| strip_type_annotation(p.trim()))
                    .collect();
                return format!(
                    "let [{}] = {}",
                    names.join(", "),
                    translate_expr(rhs.trim())
                );
            }
            let var_name = strip_type_annotation(lhs_trim);
            return format!("let {var_name} = {}", translate_expr(rhs.trim()));
        }
        return format!("let {}", strip_type_annotation(rest.trim()));
    }

    if let Some(rest) = stmt.strip_prefix("return ") {
        return format!("return {}", translate_expr(rest.trim()));
    }
    if stmt == "return" {
        return "return".to_string();
    }

    translate_expr(stmt)
}

fn translate_expr(expr: &str) -> String {
    // Expressão ternária inline do Luau: `if <cond> then <a> else <b>`
    let trimmed = expr.trim();
    if let Some(after_if) = trimmed.strip_prefix("if ")
        && let Some((cond, rest)) = after_if.split_once(" then ")
        && let Some((then_branch, else_branch)) = rest.split_once(" else ")
    {
        return format!(
            "({} ? {} : {})",
            translate_expr(cond.trim()),
            translate_expr(then_branch.trim()),
            translate_expr(else_branch.trim())
        );
    }

    let mut out = String::with_capacity(expr.len() + 16);
    let bytes = expr.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let ch = bytes[i];

        // Preserva strings literais sem alterar conteúdo interno (com suporte completo a UTF-8)
        if ch == b'"' || ch == b'\'' {
            let quote = ch as char;
            out.push(quote);
            i += 1;
            while i < bytes.len() {
                let c = expr[i..].chars().next().unwrap();
                out.push(c);
                i += c.len_utf8();
                if c == '\\' && i < bytes.len() {
                    let esc = expr[i..].chars().next().unwrap();
                    out.push(esc);
                    i += esc.len_utf8();
                } else if c == quote {
                    break;
                }
            }
            continue;
        }

        // Função anônima inline Lua: `function(args) body end` -> `(args) => { body }`
        if expr[i..].starts_with("function(")
            && let Some((js_fn, next_i)) = extract_inline_lua_function(expr, i)
        {
            out.push_str(&js_fn);
            i = next_i;
            continue;
        }

        // Converte tabelas Lua `{ ... }` em objetos ou arrays JS
        if ch == b'{'
            && let Some((block, next_i)) = extract_braced_block(expr, i)
        {
            out.push_str(&translate_lua_table(block));
            i = next_i;
            continue;
        }

        // Operadores de 2 caracteres
        if i + 1 < bytes.len() {
            let two = &bytes[i..i + 2];
            if two == b".." {
                out.push('+');
                i += 2;
                continue;
            }
            if two == b"~=" {
                out.push_str("!==");
                i += 2;
                continue;
            }
            if two == b"==" {
                out.push_str("===");
                i += 2;
                continue;
            }
        }

        // Operador `#(expr)` ou `#ident` -> `(expr).length` / `ident.length`
        if ch == b'#' {
            if bytes.get(i + 1) == Some(&b'(') {
                let mut depth = 0isize;
                let mut end = i + 1;
                while end < bytes.len() {
                    if bytes[end] == b'(' {
                        depth += 1;
                    } else if bytes[end] == b')' {
                        depth -= 1;
                        if depth == 0 {
                            end += 1;
                            break;
                        }
                    }
                    end += 1;
                }
                if depth == 0 && end > i + 2 {
                    let inner = &expr[i + 2..end - 1];
                    out.push('(');
                    out.push_str(&translate_expr(inner));
                    out.push_str(").length");
                    i = end;
                    continue;
                }
            }
            let start = i + 1;
            let mut end = start;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'_' | b'.'))
            {
                end += 1;
            }
            if end > start {
                out.push_str(&expr[start..end]);
                out.push_str(".length");
                i = end;
                continue;
            }
        }

        // Palavras-chave Lua -> JS
        if ch.is_ascii_alphabetic() || ch == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &expr[start..i];
            match word {
                "and" => out.push_str("&&"),
                "or" => out.push_str("||"),
                "not" => out.push('!'),
                "nil" => out.push_str("null"),
                other => out.push_str(other),
            }
            continue;
        }

        let c = expr[i..].chars().next().unwrap();
        out.push(c);
        i += c.len_utf8();
    }

    out
}

fn extract_inline_lua_function(s: &str, start: usize) -> Option<(String, usize)> {
    let rest = &s[start + "function(".len()..];
    let close_paren = rest.find(')')?;
    let params = strip_param_types(&rest[..close_paren]);
    let after_params = &rest[close_paren + 1..];

    // Localiza o `end` correspondente respeitando strings e blocos aninhados
    let bytes = after_params.as_bytes();
    let mut depth = 1usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let q = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let ws = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &after_params[ws..i];
            if matches!(word, "function" | "if" | "for" | "while" | "do") {
                depth += 1;
            } else if word == "end" {
                depth -= 1;
                if depth == 0 {
                    let body_raw = after_params[..ws].trim();
                    let body_js = if body_raw.is_empty() {
                        String::new()
                    } else {
                        format!(" {}; ", translate_statement(body_raw))
                    };
                    let consumed = start + "function(".len() + close_paren + 1 + i;
                    return Some((format!("({params}) => {{{body_js}}}"), consumed));
                }
            }
            continue;
        }
        i += 1;
    }
    None
}

fn translate_lua_table(inner: &str) -> String {
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return "{}".to_string();
    }

    let entries = split_top_level_commas(trimmed);
    let is_object = entries.iter().any(|e| has_top_level_equals(e));

    if !is_object {
        let items: Vec<String> = entries
            .iter()
            .filter(|e| !e.trim().is_empty())
            .map(|e| translate_expr(e.trim()))
            .collect();
        return format!("[{}]", items.join(", "));
    }

    let mut props = Vec::new();
    for entry in entries {
        let e = entry.trim();
        if e.is_empty() {
            continue;
        }
        if let Some((k, v)) = split_top_level_equals(e) {
            let key_clean = k.trim();
            let js_key = if let Some(bracketed) = key_clean
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
            {
                bracketed.trim().to_string()
            } else {
                key_clean.to_string()
            };
            props.push(format!("{js_key}: {}", translate_expr(v.trim())));
        } else {
            props.push(translate_expr(e));
        }
    }

    format!("{{ {} }}", props.join(", "))
}

fn extract_braced_block(s: &str, start: usize) -> Option<(&str, usize)> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let q = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if b == b'{' {
            depth += 1;
        } else if b == b'}' {
            depth -= 1;
            if depth == 0 {
                return Some((&s[start + 1..i], i + 1));
            }
        }
        i += 1;
    }
    None
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let q = bytes[i];
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == q {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                continue;
            }
            b'(' | b'{' | b'[' => depth += 1,
            b')' | b'}' | b']' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&s[start..]);
    out
}

fn has_top_level_equals(s: &str) -> bool {
    split_top_level_equals(s).is_some()
}

fn split_top_level_equals(s: &str) -> Option<(&str, &str)> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let q = bytes[i];
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == q {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                continue;
            }
            b'(' | b'{' | b'[' => depth += 1,
            b')' | b'}' | b']' => depth = depth.saturating_sub(1),
            b'=' if depth == 0 => {
                let prev_special = i > 0 && matches!(bytes[i - 1], b'=' | b'~' | b'<' | b'>');
                let next_eq = i + 1 < bytes.len() && bytes[i + 1] == b'=';
                if !prev_special && !next_eq {
                    return Some((&s[..i], &s[i + 1..]));
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn strip_type_annotation(s: &str) -> &str {
    s.split_once(':').map(|(name, _)| name.trim()).unwrap_or(s)
}

fn strip_param_types(params: &str) -> String {
    split_top_level_commas(params)
        .into_iter()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(strip_type_annotation)
        .collect::<Vec<_>>()
        .join(", ")
}

fn push_indent(out: &mut String, indent: usize) {
    for _ in 0..indent {
        out.push_str("  ");
    }
}

/// Automatically scans `src/**/islands/*.{luax,tylx,tyl}` and compiles each file
/// to `public/islands/<stem>.js`. Returns the number of compiled island files.
pub fn compile_project_islands(project_dir: &std::path::Path) -> Result<usize> {
    let src_dir = project_dir.join("src");
    if !src_dir.is_dir() {
        return Ok(0);
    }
    let mut files = Vec::new();
    collect_island_files(&src_dir, &mut files);
    if files.is_empty() {
        return Ok(0);
    }
    let out_dir = project_dir.join("public/islands");
    std::fs::create_dir_all(&out_dir)?;
    let mut compiled = 0usize;
    for path in files {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let src = std::fs::read_to_string(&path)?;
        let fname = path.to_string_lossy();
        let js = compile_to_js(&src, &fname)?;
        let out_path = out_dir.join(format!("{stem}.js"));
        let needs_write = std::fs::read_to_string(&out_path)
            .map(|existing| existing != js)
            .unwrap_or(true);
        if needs_write {
            std::fs::write(&out_path, js)?;
        }
        compiled += 1;
    }
    Ok(compiled)
}

fn collect_island_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_island_files(&p, out);
        } else if p.is_file()
            && p.parent()
                .and_then(|d| d.file_name())
                .and_then(|n| n.to_str())
                == Some("islands")
            && let Some(ext) = p.extension().and_then(|e| e.to_str())
            && matches!(ext, "luax" | "tylx" | "tyl")
        {
            out.push(p);
        }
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
