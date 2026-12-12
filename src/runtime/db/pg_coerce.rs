//! Parameter types for PostgreSQL.
//!
//! SQLite is lenient: the text `"49.9"` goes into a `REAL` column and is stored as a number. The
//! PostgreSQL wire protocol is typed, and the driver refuses to send text where the server expects
//! `double precision`, an `i64` where it expects `integer`, or a `NULL` of the wrong Rust type. Form
//! and `ctx:validate` values arrive as text, so without a conversion the same app works on SQLite
//! and answers 500 on PostgreSQL.
//!
//! The statement is prepared first, which tells us the type of every parameter, and each value is
//! converted to it. A value that cannot be converted (`"abc"` for a number) is an error that names
//! the parameter, not the driver's "error serializing parameter".

use postgres::types::{ToSql, Type};

use super::SqlValue;
use super::sql_text::TextParam;

pub(super) type Param = Box<dyn ToSql + Sync>;

fn as_i64(v: &SqlValue) -> Option<i64> {
    match v {
        SqlValue::Integer(n) => Some(*n),
        SqlValue::Real(f) if f.is_finite() && f.fract() == 0.0 && f.abs() < 9.0e15 => {
            Some(*f as i64)
        }
        SqlValue::Text(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn as_f64(v: &SqlValue) -> Option<f64> {
    match v {
        SqlValue::Integer(n) => Some(*n as f64),
        SqlValue::Real(f) => Some(*f),
        SqlValue::Text(s) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()),
        _ => None,
    }
}

fn as_bool(v: &SqlValue) -> Option<bool> {
    match v {
        SqlValue::Integer(0) => Some(false),
        SqlValue::Integer(1) => Some(true),
        SqlValue::Text(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "t" | "1" | "yes" | "on" => Some(true),
            "false" | "f" | "0" | "no" | "off" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn as_text(v: &SqlValue) -> Option<String> {
    match v {
        SqlValue::Text(s) => Some(s.clone()),
        SqlValue::Integer(n) => Some(n.to_string()),
        SqlValue::Real(f) => Some(f.to_string()),
        _ => None,
    }
}

/// Is `ty` one this module knows how to convert to?
fn is_handled(ty: &Type) -> bool {
    matches!(
        *ty,
        Type::INT2
            | Type::INT4
            | Type::INT8
            | Type::FLOAT4
            | Type::FLOAT8
            | Type::BOOL
            | Type::TEXT
            | Type::VARCHAR
            | Type::BPCHAR
            | Type::NAME
            | Type::BYTEA
    )
}

/// `value` as the Rust type PostgreSQL expects for `ty`. `None` means "no conversion exists".
/// `NULL` becomes a `None` of the matching type, because a typed `NULL` is checked like any value.
fn convert(value: &SqlValue, ty: &Type) -> Option<Param> {
    let null = matches!(value, SqlValue::Null);
    Some(match *ty {
        Type::INT2 if null => Box::new(Option::<i16>::None),
        Type::INT2 => Box::new(i16::try_from(as_i64(value)?).ok()?),
        Type::INT4 if null => Box::new(Option::<i32>::None),
        Type::INT4 => Box::new(i32::try_from(as_i64(value)?).ok()?),
        Type::INT8 if null => Box::new(Option::<i64>::None),
        Type::INT8 => Box::new(as_i64(value)?),
        Type::FLOAT4 if null => Box::new(Option::<f32>::None),
        Type::FLOAT4 => Box::new(as_f64(value)? as f32),
        Type::FLOAT8 if null => Box::new(Option::<f64>::None),
        Type::FLOAT8 => Box::new(as_f64(value)?),
        Type::BOOL if null => Box::new(Option::<bool>::None),
        Type::BOOL => Box::new(as_bool(value)?),
        Type::BYTEA if null => Box::new(Option::<Vec<u8>>::None),
        Type::BYTEA => Box::new(match value {
            SqlValue::Blob(b) => b.clone(),
            SqlValue::Text(s) => s.clone().into_bytes(),
            _ => return None,
        }),
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME if null => {
            Box::new(Option::<String>::None)
        }
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME => Box::new(as_text(value)?),
        _ => return None,
    })
}

fn describe(value: &SqlValue) -> String {
    match value {
        SqlValue::Null => "NULL".into(),
        SqlValue::Integer(n) => format!("the integer {n}"),
        SqlValue::Real(f) => format!("the number {f}"),
        SqlValue::Text(s) => {
            let shown: String = s.chars().take(24).collect();
            format!("the text '{shown}'")
        }
        SqlValue::Blob(b) => format!("{} bytes of binary data", b.len()),
    }
}

/// The parameters for a prepared statement, each converted to the type the server expects. A type
/// this module does not handle keeps the plain mapping of the value, so nothing that worked before
/// changes.
pub(super) fn bind(
    types: &[Type],
    params: &[SqlValue],
    plain: impl Fn(&SqlValue) -> Param,
) -> Result<Vec<Param>, String> {
    params
        .iter()
        .enumerate()
        .map(|(i, value)| match types.get(i) {
            Some(ty) if is_handled(ty) => convert(value, ty).ok_or_else(|| {
                format!(
                    "parameter ${} is a {} column, and {} cannot be used as one",
                    i + 1,
                    ty.name(),
                    describe(value)
                )
            }),
            // Dates, timestamps, numerics, JSON, UUIDs and the like: the server parses the text.
            Some(_) if !matches!(value, SqlValue::Blob(_)) => Ok(match as_text(value) {
                Some(s) => Box::new(Some(TextParam(s))) as Param,
                None => Box::new(Option::<TextParam>::None) as Param,
            }),
            _ => Ok(plain(value)),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(_: &SqlValue) -> Param {
        Box::new(0i32)
    }

    #[test]
    fn text_becomes_the_number_the_column_expects() {
        let ok = bind(
            &[Type::FLOAT8, Type::INT4, Type::BOOL, Type::INT8],
            &[
                SqlValue::Text("49.9".into()),
                SqlValue::Text(" 7 ".into()),
                SqlValue::Text("true".into()),
                SqlValue::Integer(3),
            ],
            plain,
        );
        assert_eq!(ok.unwrap().len(), 4);
    }

    #[test]
    fn impossible_conversions_name_the_parameter() {
        let err = bind(
            &[Type::TEXT, Type::FLOAT8],
            &[SqlValue::Text("a".into()), SqlValue::Text("abc".into())],
            plain,
        )
        .err()
        .unwrap();
        assert!(
            err.contains("parameter $2") && err.contains("float8"),
            "{err}"
        );
        assert!(err.contains("'abc'"), "{err}");

        // Out of range for the column, and a fraction where an integer is needed.
        assert!(bind(&[Type::INT2], &[SqlValue::Integer(70_000)], plain).is_err());
        assert!(bind(&[Type::INT4], &[SqlValue::Real(1.5)], plain).is_err());
        assert!(bind(&[Type::BOOL], &[SqlValue::Text("maybe".into())], plain).is_err());
    }

    #[test]
    fn null_and_unknown_types_pass_through() {
        assert!(bind(&[Type::FLOAT8], &[SqlValue::Null], plain).is_ok());
        assert!(bind(&[Type::INT4], &[SqlValue::Null], plain).is_ok());
        // A type we do not handle (here a timestamp) keeps the plain mapping, even for text.
        assert!(
            bind(
                &[Type::TIMESTAMP],
                &[SqlValue::Text("2026-01-01".into())],
                plain
            )
            .is_ok()
        );
        // Types without a Rust counterpart take the text; a binary value keeps the plain mapping.
        assert!(
            bind(
                &[Type::DATE, Type::JSONB],
                &[SqlValue::Null, SqlValue::Integer(1)],
                plain
            )
            .is_ok()
        );
        assert!(bind(&[Type::BYTEA], &[SqlValue::Blob(vec![1])], plain).is_ok());
        // More values than types (cannot happen after prepare, but must not panic).
        assert!(bind(&[], &[SqlValue::Integer(1)], plain).is_ok());
    }
}
