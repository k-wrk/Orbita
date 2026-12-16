//! The validation options of a field (`min_value`, `pattern`, `same`, `after`, `required_if`,
//! `messages`, `example`): what each needs, checked when the resource file is read so a mistake is
//! reported before any file is written.

use super::resource::*;
use crate::runtime::validation_messages::RULES;
use crate::runtime::validation_rules::{format_rule, matches_pattern};

impl Resource {
    fn field_named(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|g| g.name == name)
    }

    /// An `Err` carries the message without the `resources/<name>.toml:` prefix.
    pub(super) fn validate_rules(&self, f: &Field) -> Result<(), String> {
        let n = &f.name;
        let numeric = matches!(f.kind, Kind::Integer | Kind::Real);
        if (f.min_value.is_some() || f.max_value.is_some()) && !numeric {
            return Err(format!(
                "field '{n}': min_value and max_value apply to integer and number fields"
            ));
        }
        if let (Some(lo), Some(hi)) = (f.min_value, f.max_value)
            && lo > hi
        {
            return Err(format!(
                "field '{n}': min_value {lo} is above max_value {hi}"
            ));
        }
        if let Some(p) = &f.pattern {
            matches_pattern(p, "").map_err(|e| format!("field '{n}': {e}"))?;
        }
        if f.pattern.is_some() && f.example.is_none() && f.required {
            return Err(format!(
                "field '{n}': a required field with a pattern needs an example: a value that matches, which the generated tests send"
            ));
        }
        if let Some(ex) = &f.example {
            self.check_example(f, ex)?;
        }
        for (key, target, same_kind) in [("same", &f.same, true), ("after", &f.after, false)] {
            let Some(other) = target else { continue };
            if other == n {
                return Err(format!(
                    "field '{n}': {key} cannot point at the field itself"
                ));
            }
            let Some(o) = self.field_named(other) else {
                return Err(format!(
                    "field '{n}': {key} = '{other}' is not a field of this resource"
                ));
            };
            if same_kind && o.kind != f.kind {
                return Err(format!(
                    "field '{n}': same = '{other}' must be a field of the same type"
                ));
            }
            if !same_kind {
                let dated = |g: &Field| {
                    g.kind == Kind::Datetime
                        || g.format
                            .is_some_and(|x| matches!(x, Format::Date | Format::Datetime))
                };
                if !dated(f) || !dated(o) {
                    return Err(format!(
                        "field '{n}': after needs both fields to be datetime fields or text fields with format = \"date\" or \"datetime\""
                    ));
                }
            }
        }
        if let Some(r) = &f.required_if {
            if r.field == *n {
                return Err(format!(
                    "field '{n}': required_if cannot point at the field itself"
                ));
            }
            if self.field_named(&r.field).is_none() {
                return Err(format!(
                    "field '{n}': required_if.field '{}' is not a field of this resource",
                    r.field
                ));
            }
        }
        if let Some(bad) = f.messages.keys().find(|k| !RULES.contains(&k.as_str())) {
            return Err(format!(
                "field '{n}': messages.{bad} is not a rule; use one of {}",
                RULES.join(", ")
            ));
        }
        Ok(())
    }

    /// The example must pass the rules the generated tests will run it against.
    fn check_example(&self, f: &Field, ex: &str) -> Result<(), String> {
        let n = &f.name;
        let no = |why: &str| Err(format!("field '{n}': the example '{ex}' {why}"));
        if f.kind != Kind::String {
            return Err(format!("field '{n}': example applies to string fields"));
        }
        let len = ex.chars().count() as u32;
        if f.min_length.is_some_and(|m| len < m) || f.max_length.is_some_and(|m| len > m) {
            return no("is outside min_length and max_length");
        }
        if !f.one_of.is_empty() && !f.one_of.iter().any(|v| v == ex) {
            return no("is not one of one_of");
        }
        if let Some(fmt) = f.format
            && fmt != Format::Email
            && format_rule(fmt.rule(), ex).is_some_and(|(_, ok)| !ok)
        {
            return no(&format!("does not match format = \"{}\"", fmt.rule()));
        }
        if let Some(p) = &f.pattern
            && !matches_pattern(p, ex).map_err(|e| e.to_string())?
        {
            return no("does not match the pattern");
        }
        Ok(())
    }
}
