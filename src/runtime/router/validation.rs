use super::*;
use crate::runtime::validation_messages::message;

pub(super) fn validate_input(lua: &Lua, input: &Table, rules: &Table) -> LuaResult<MultiValue> {
    let validated = lua.create_table()?;
    let errors = lua.create_table()?;
    let mut has_errors = false;

    for pair in rules.pairs::<String, String>() {
        let (field, rule_str) = pair?;
        let raw_val = input.get::<Value>(field.as_str()).unwrap_or(Value::Nil);
        let str_val = match &raw_val {
            Value::Nil => None,
            Value::String(s) => Some(s.to_str()?.trim().to_string()),
            Value::Integer(n) => Some(n.to_string()),
            Value::Number(f) => Some(f.to_string()),
            Value::Boolean(b) => Some(b.to_string()),
            _ => None,
        };

        let mut field_err: Option<String> = None;
        let is_empty = str_val.as_deref().map(|s| s.is_empty()).unwrap_or(true);

        for rule in rule_str.split('|').map(str::trim).filter(|r| !r.is_empty()) {
            if rule == "required" {
                if is_empty {
                    field_err = Some(message(lua, "required", &[("field", &field)]));
                    break;
                }
            } else if is_empty {
                // Optional field with no value: skip remaining rules
                continue;
            } else if let Some(min_str) = rule.strip_prefix("min:") {
                if let Ok(min) = min_str.parse::<usize>() {
                    let s = str_val.as_deref().unwrap_or("");
                    if s.chars().count() < min {
                        field_err = Some(message(
                            lua,
                            "min",
                            &[("field", &field), ("min", &min.to_string())],
                        ));
                        break;
                    }
                }
            } else if let Some(max_str) = rule.strip_prefix("max:") {
                if let Ok(max) = max_str.parse::<usize>() {
                    let s = str_val.as_deref().unwrap_or("");
                    if s.chars().count() > max {
                        field_err = Some(message(
                            lua,
                            "max",
                            &[("field", &field), ("max", &max.to_string())],
                        ));
                        break;
                    }
                }
            } else if let Some(allowed) = rule.strip_prefix("in:") {
                let s = str_val.as_deref().unwrap_or("");
                let list: Vec<&str> = allowed.split(',').map(str::trim).collect();
                if !list.contains(&s) {
                    field_err = Some(message(
                        lua,
                        "in",
                        &[("field", &field), ("values", &list.join(", "))],
                    ));
                    break;
                }
            } else if rule == "number" {
                let s = str_val.as_deref().unwrap_or("");
                if s.parse::<f64>().is_err() {
                    field_err = Some(message(lua, "number", &[("field", &field)]));
                    break;
                }
            } else if rule == "integer" {
                let s = str_val.as_deref().unwrap_or("");
                if s.parse::<i64>().is_err() {
                    field_err = Some(message(lua, "integer", &[("field", &field)]));
                    break;
                }
            } else if rule == "email" {
                let s = str_val.as_deref().unwrap_or("");
                let valid = s
                    .split_once('@')
                    .map(|(u, d)| !u.is_empty() && d.contains('.') && !d.ends_with('.'))
                    .unwrap_or(false);
                if !valid {
                    field_err = Some(message(lua, "email", &[("field", &field)]));
                    break;
                }
            }
        }

        if let Some(err) = field_err {
            has_errors = true;
            errors.set(field, err)?;
        } else if let Some(sv) = str_val {
            validated.set(field, sv)?;
        }
    }

    if has_errors {
        Ok(MultiValue::from_vec(vec![Value::Nil, Value::Table(errors)]))
    } else {
        Ok(MultiValue::from_vec(vec![
            Value::Table(validated),
            Value::Nil,
        ]))
    }
}
