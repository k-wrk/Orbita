//! `ctx:validate(rules, messages?)`: the rule engine.
//!
//! A rule string is `rule|rule:arg|...`. A literal `|` inside an argument (a `pattern` with an
//! alternation) is written `\|`. Every failure carries the name of the rule that failed, returned as
//! the third value (`codes`) next to the messages.

use super::*;
use crate::runtime::validation_messages::message_for;
use crate::runtime::validation_rules as rules_impl;

/// Splits on `|`, keeping `\|` as a literal `|` and every other backslash as it is.
fn split_rules(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'|') {
            cur.push('|');
            chars.next();
        } else if c == '|' {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out.into_iter()
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
        .collect()
}

/// The text a value validates as: trimmed strings, numbers and booleans in their text form.
fn text_of(raw: &Value) -> LuaResult<Option<String>> {
    Ok(match raw {
        Value::String(s) => Some(s.to_str()?.trim().to_string()),
        Value::Integer(n) => Some(n.to_string()),
        Value::Number(f) => Some(f.to_string()),
        Value::Boolean(b) => Some(b.to_string()),
        _ => None,
    })
}

struct Failure {
    code: &'static str,
    params: Vec<(&'static str, String)>,
}

fn fail(code: &'static str, params: Vec<(&'static str, String)>) -> Option<Failure> {
    Some(Failure { code, params })
}

/// Checks one rule against a non-empty value. `Ok(None)` passes.
fn check(rule: &str, value: &str, input: &Table) -> LuaResult<Option<Failure>> {
    let other_text = |name: &str| -> LuaResult<Option<String>> {
        text_of(&input.get::<Value>(name).unwrap_or(Value::Nil))
            .map(|t| t.filter(|s| !s.is_empty()))
    };
    if let Some(min_str) = rule.strip_prefix("min:") {
        if let Ok(min) = min_str.parse::<usize>()
            && value.chars().count() < min
        {
            return Ok(fail("min", vec![("min", min.to_string())]));
        }
    } else if let Some(max_str) = rule.strip_prefix("max:") {
        if let Ok(max) = max_str.parse::<usize>()
            && value.chars().count() > max
        {
            return Ok(fail("max", vec![("max", max.to_string())]));
        }
    } else if let Some(bound) = rule.strip_prefix("min_value:") {
        if let Ok(limit) = bound.trim().parse::<f64>() {
            return Ok(match value.parse::<f64>().ok().filter(|n| n.is_finite()) {
                None => fail("number", vec![]),
                Some(n) if n < limit => fail("min_value", vec![("min", bound.trim().to_string())]),
                Some(_) => None,
            });
        }
    } else if let Some(bound) = rule.strip_prefix("max_value:") {
        if let Ok(limit) = bound.trim().parse::<f64>() {
            return Ok(match value.parse::<f64>().ok().filter(|n| n.is_finite()) {
                None => fail("number", vec![]),
                Some(n) if n > limit => fail("max_value", vec![("max", bound.trim().to_string())]),
                Some(_) => None,
            });
        }
    } else if let Some(allowed) = rule.strip_prefix("in:") {
        let list: Vec<&str> = allowed.split(',').map(str::trim).collect();
        if !list.contains(&value) {
            return Ok(fail("in", vec![("values", list.join(", "))]));
        }
    } else if let Some(pattern) = rule.strip_prefix("pattern:") {
        if !rules_impl::matches_pattern(pattern, value)? {
            return Ok(fail("pattern", vec![]));
        }
    } else if let Some(other) = rule.strip_prefix("same:") {
        let other = other.trim();
        if other_text(other)?.as_deref() != Some(value) {
            return Ok(fail("same", vec![("other", other.to_string())]));
        }
    } else if let Some(other) = rule.strip_prefix("after:") {
        let other = other.trim();
        if let Some(before) = other_text(other)?
            && !rules_impl::is_after(value, &before)
        {
            return Ok(fail("after", vec![("other", other.to_string())]));
        }
    } else if rule == "number" {
        if !value.parse::<f64>().is_ok_and(f64::is_finite) {
            return Ok(fail("number", vec![]));
        }
    } else if rule == "integer" {
        if value.parse::<i64>().is_err() {
            return Ok(fail("integer", vec![]));
        }
    } else if rule == "email" {
        let valid = value
            .split_once('@')
            .map(|(u, d)| !u.is_empty() && d.contains('.') && !d.ends_with('.'))
            .unwrap_or(false);
        if !valid {
            return Ok(fail("email", vec![]));
        }
    } else if let Some((code, false)) = rules_impl::format_rule(rule, value) {
        return Ok(fail(code, vec![]));
    }
    Ok(None)
}

/// Luau numbers are doubles; a whole number that fits in 32 bits is an integer value.
fn lua_int(n: i64) -> Value {
    i32::try_from(n).map_or(Value::Number(n as f64), Value::Integer)
}

/// A value the rules say has a type comes back as that type; anything else stays text.
fn typed(lua: &Lua, rules: &[String], text: &str) -> LuaResult<Value> {
    let has = |name: &str| rules.iter().any(|r| r == name);
    if has("integer")
        && let Ok(n) = text.parse::<i64>()
    {
        return Ok(lua_int(n));
    }
    if has("number") {
        if let Ok(n) = text.parse::<i64>() {
            return Ok(lua_int(n));
        }
        if let Ok(f) = text.parse::<f64>() {
            return Ok(Value::Number(f));
        }
    }
    if has("boolean")
        && let Some(b) = rules_impl::parse_bool(text)
    {
        return Ok(Value::Boolean(b));
    }
    Ok(Value::String(lua.create_string(text)?))
}

pub(super) fn validate_input(
    lua: &Lua,
    input: &Table,
    rules: &Table,
    custom: Option<&Table>,
    locale: Option<&str>,
) -> LuaResult<MultiValue> {
    let validated = lua.create_table()?;
    let errors = lua.create_table()?;
    let codes = lua.create_table()?;
    let mut has_errors = false;

    for pair in rules.pairs::<String, String>() {
        let (field, rule_str) = pair?;
        let raw_val = input.get::<Value>(field.as_str()).unwrap_or(Value::Nil);
        let str_val = text_of(&raw_val)?;
        let is_empty = str_val.as_deref().map(|s| s.is_empty()).unwrap_or(true);
        let list = split_rules(&rule_str);

        let mut failed: Option<Failure> = None;
        for rule in &list {
            if rule == "required" {
                if is_empty {
                    failed = fail("required", vec![]);
                }
            } else if let Some(args) = rule.strip_prefix("required_if:") {
                if let Some((other, expected)) = args.split_once(',') {
                    let other = other.trim();
                    let got = text_of(&input.get::<Value>(other).unwrap_or(Value::Nil))?;
                    if is_empty && got.as_deref() == Some(expected.trim()) {
                        failed = fail(
                            "required_if",
                            vec![
                                ("other", other.to_string()),
                                ("value", expected.trim().to_string()),
                            ],
                        );
                    }
                }
            } else if !is_empty {
                failed = check(rule, str_val.as_deref().unwrap_or(""), input)?;
            }
            if failed.is_some() {
                break;
            }
        }

        if let Some(f) = failed {
            has_errors = true;
            let mut params: Vec<(&str, &str)> = vec![("field", field.as_str())];
            params.extend(f.params.iter().map(|(k, v)| (*k, v.as_str())));
            errors.set(
                field.as_str(),
                message_for(lua, &field, f.code, &params, custom, locale),
            )?;
            codes.set(field, f.code)?;
        } else if let Some(sv) = str_val {
            validated.set(field, typed(lua, &list, &sv)?)?;
        }
    }

    if has_errors {
        Ok(MultiValue::from_vec(vec![
            Value::Nil,
            Value::Table(errors),
            Value::Table(codes),
        ]))
    } else {
        Ok(MultiValue::from_vec(vec![
            Value::Table(validated),
            Value::Nil,
        ]))
    }
}
