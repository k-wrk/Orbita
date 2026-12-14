#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbDialect {
    Sqlite,
    Postgres,
    Mysql,
}

impl DbDialect {
    pub fn from_target(target: &str) -> Self {
        let lower = target.trim().to_ascii_lowercase();
        if lower.starts_with("postgres://") || lower.starts_with("postgresql://") {
            Self::Postgres
        } else if lower.starts_with("mysql://") {
            Self::Mysql
        } else {
            Self::Sqlite
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
            Self::Mysql => "mysql",
        }
    }
}

/// Rewrites SQLite/MySQL `?` placeholders into PostgreSQL `$1, $2, ...`
/// while ignoring `?` inside single or double-quoted string literals.
pub fn rewrite_pg_placeholders(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len() + 16);
    let mut chars = sql.chars().peekable();
    let mut in_quote: Option<char> = None;
    let mut idx = 1usize;
    let mut in_line_comment = false;
    let mut in_block_comment = false;
    let mut dollar_tag: Option<String> = None;

    while let Some(ch) = chars.next() {
        if in_line_comment {
            out.push(ch);
            if ch == '\n' {
                in_line_comment = false;
            }
            continue;
        }
        if in_block_comment {
            out.push(ch);
            if ch == '*' && chars.peek() == Some(&'/') {
                out.push(chars.next().unwrap());
                in_block_comment = false;
            }
            continue;
        }
        if dollar_tag.is_some() {
            out.push(ch);
            if ch == '$' {
                let tag = dollar_tag.take().unwrap_or_default();
                let mut candidate = String::new();
                for c in chars.by_ref() {
                    candidate.push(c);
                    if candidate.len() == tag.len() {
                        break;
                    }
                }
                out.push_str(&candidate);
                if candidate != tag {
                    dollar_tag = Some(tag);
                }
            }
            continue;
        }
        if let Some(q) = in_quote {
            out.push(ch);
            if ch == q {
                if chars.peek() == Some(&q) {
                    out.push(chars.next().unwrap());
                } else {
                    in_quote = None;
                }
            }
            continue;
        }
        match ch {
            '\'' | '"' => {
                in_quote = Some(ch);
                out.push(ch);
            }
            '-' if chars.peek() == Some(&'-') => {
                out.push(ch);
                out.push(chars.next().unwrap());
                in_line_comment = true;
            }
            '/' if chars.peek() == Some(&'*') => {
                out.push(ch);
                out.push(chars.next().unwrap());
                in_block_comment = true;
            }
            '$' => {
                let mut delim = String::from("$");
                for c in chars.by_ref() {
                    delim.push(c);
                    if c == '$' {
                        break;
                    }
                    if !c.is_ascii_alphanumeric() && c != '_' {
                        break;
                    }
                }
                out.push_str(&delim);
                if delim.len() >= 2 && delim.ends_with('$') {
                    dollar_tag = Some(delim[1..].to_string());
                }
            }
            '?' => {
                out.push('$');
                out.push_str(&idx.to_string());
                idx += 1;
            }
            _ => out.push(ch),
        }
    }
    out
}
