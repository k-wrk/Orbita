use super::*;

// ============================================================================
// Helpers & validation
// ============================================================================

pub(super) fn validate_ident(name: &str) -> LuaResult<()> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(mlua::Error::RuntimeError(format!(
            "ob:db invalid SQL identifier '{name}'"
        )));
    }
    Ok(())
}

/// Aceita `col` ou `table.col`
pub(super) fn validate_col_ref(name: &str) -> LuaResult<()> {
    if let Some((t, c)) = name.split_once('.') {
        validate_ident(t)?;
        validate_ident(c)
    } else {
        validate_ident(name)
    }
}

/// Aceita `col`, `table.col`, `table.*`, ou `table.col as alias`
pub(super) fn validate_select_col(expr: &str) -> LuaResult<()> {
    let trimmed = expr.trim();
    if trimmed == "*" {
        return Ok(());
    }
    if let Some((lhs, alias)) = trimmed
        .split_once(" as ")
        .or_else(|| trimmed.split_once(" AS "))
    {
        validate_col_ref(lhs.trim())?;
        return validate_ident(alias.trim());
    }
    if let Some(prefix) = trimmed.strip_suffix(".*") {
        return validate_ident(prefix);
    }
    validate_col_ref(trimmed)
}

pub(super) fn validate_op(op: &str) -> LuaResult<()> {
    if matches!(
        op,
        "=" | "!=" | "<>" | "<" | "<=" | ">" | ">=" | "LIKE" | "like"
    ) {
        Ok(())
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "ob:db unsupported operator '{op}'"
        )))
    }
}

/// Fuzzing entry point: an accepted identifier can only contain `[A-Za-z0-9_]`.
#[doc(hidden)]
pub fn fuzz_ident(name: &str) {
    if validate_ident(name).is_ok() {
        assert!(
            name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
            "unsafe identifier accepted: {name:?}"
        );
    }
}
