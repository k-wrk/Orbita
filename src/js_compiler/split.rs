pub(super) fn split_top_level_commas(s: &str) -> Vec<&str> {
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

pub(super) fn has_top_level_equals(s: &str) -> bool {
    split_top_level_equals(s).is_some()
}

pub(super) fn split_top_level_equals(s: &str) -> Option<(&str, &str)> {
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

pub(super) fn strip_type_annotation(s: &str) -> &str {
    s.split_once(':').map(|(name, _)| name.trim()).unwrap_or(s)
}

pub(super) fn strip_param_types(params: &str) -> String {
    split_top_level_commas(params)
        .into_iter()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(strip_type_annotation)
        .collect::<Vec<_>>()
        .join(", ")
}
