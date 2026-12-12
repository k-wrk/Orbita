use super::*;

pub(super) fn try_translate_require_import(line: &str) -> Option<String> {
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

pub(super) fn brace_delta(s: &str) -> isize {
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

pub(super) fn translate_multiline_table_line(line: &str) -> String {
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

pub(super) fn split_top_level_assign(s: &str) -> Option<(&str, &str)> {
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

pub(super) fn paren_delta(s: &str) -> isize {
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

pub(super) fn translate_statement(stmt: &str) -> String {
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
