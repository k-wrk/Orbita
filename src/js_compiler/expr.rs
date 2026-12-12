use super::*;

pub(super) fn translate_expr(expr: &str) -> String {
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

pub(super) fn extract_inline_lua_function(s: &str, start: usize) -> Option<(String, usize)> {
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

pub(super) fn translate_lua_table(inner: &str) -> String {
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

pub(super) fn extract_braced_block(s: &str, start: usize) -> Option<(&str, usize)> {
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
