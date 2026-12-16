//! The format rules of `ctx:validate` (`url`, `uuid`, `date`, `datetime`, `slug`, `phone`,
//! `boolean`), `pattern`, and the date comparison `after`. Each is a pure function of the text.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use mlua::prelude::*;
use regex::{Regex, RegexBuilder};

/// `Some((code, passed))` for a format rule, `None` when `rule` is not one.
pub(crate) fn format_rule(rule: &str, value: &str) -> Option<(&'static str, bool)> {
    Some(match rule {
        "url" => ("url", is_url(value)),
        "uuid" => ("uuid", is_uuid(value)),
        "date" => ("date", parse_date(value).is_some()),
        "datetime" => ("datetime", is_datetime(value)),
        "slug" => ("slug", is_slug(value)),
        "phone" => ("phone", is_phone(value)),
        "boolean" => ("boolean", parse_bool(value).is_some()),
        _ => return None,
    })
}

pub(crate) fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

fn is_url(s: &str) -> bool {
    let Some(rest) = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
    else {
        return false;
    };
    if s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    let host = host
        .rsplit_once(':')
        .filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty())
        .map_or(host, |(h, _)| h);
    !host.is_empty()
        && !host.starts_with(['.', '-'])
        && !host.ends_with(['.', '-'])
        && host
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '[' | ']' | ':'))
}

fn is_uuid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(n, p)| p.len() == *n && p.chars().all(|c| c.is_ascii_hexdigit()))
}

/// `YYYY-MM-DD` that exists in the calendar, as `(year, month, day)`.
fn parse_date(s: &str) -> Option<(i32, u32, u32)> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let digits = |r: std::ops::Range<usize>| -> Option<u32> {
        let t = &s[r];
        t.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| t.parse().ok())
            .flatten()
    };
    let (y, m, d) = (digits(0..4)? as i32, digits(5..7)?, digits(8..10)?);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28 + u32::from(leap),
        _ => return None,
    };
    (1..=days).contains(&d).then_some((y, m, d))
}

/// `date` + `T` or a space + `HH:MM`, optional `:SS` and `.fraction`, optional `Z` or `±HH:MM`.
fn is_datetime(s: &str) -> bool {
    let Some((date, time)) = s.split_once(['T', ' ']) else {
        return false;
    };
    if parse_date(date).is_none() {
        return false;
    }
    let (clock, zone) = match time.find(['Z', 'z', '+', '-']) {
        Some(i) => time.split_at(i),
        None => (time, ""),
    };
    let zone_ok = zone.is_empty()
        || zone.eq_ignore_ascii_case("z")
        || (zone.len() == 6
            && zone.as_bytes()[3] == b':'
            && zone[1..3].bytes().all(|c| c.is_ascii_digit())
            && zone[4..].bytes().all(|c| c.is_ascii_digit())
            && zone[1..3].parse::<u32>().is_ok_and(|h| h < 24)
            && zone[4..].parse::<u32>().is_ok_and(|m| m < 60));
    let (hm_s, frac) = match clock.split_once('.') {
        Some((a, f)) => (a, Some(f)),
        None => (clock, None),
    };
    if frac.is_some_and(|f| f.is_empty() || !f.bytes().all(|c| c.is_ascii_digit())) {
        return false;
    }
    let fields: Vec<&str> = hm_s.split(':').collect();
    if !(2..=3).contains(&fields.len())
        || fields
            .iter()
            .any(|f| f.len() != 2 || !f.bytes().all(|c| c.is_ascii_digit()))
    {
        return false;
    }
    let n = |i: usize| {
        fields
            .get(i)
            .and_then(|f| f.parse::<u32>().ok())
            .unwrap_or(0)
    };
    zone_ok && n(0) < 24 && n(1) < 60 && n(2) < 61
}

fn is_slug(s: &str) -> bool {
    !s.is_empty()
        && s.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

/// An optional `+`, then 7 to 15 digits with spaces, dots, dashes and parentheses between them.
fn is_phone(s: &str) -> bool {
    let body = s.strip_prefix('+').unwrap_or(s);
    let digits = body.chars().filter(char::is_ascii_digit).count();
    (7..=15).contains(&digits)
        && body
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, ' ' | '-' | '.' | '(' | ')'))
}

/// `value` is later than `before` when both are dates or datetimes written the same way.
/// ISO 8601 text sorts in time order, so the text is compared; a date and a datetime compare by
/// their date part. A value that is not a date never passes.
pub(crate) fn is_after(value: &str, before: &str) -> bool {
    let valid = |s: &str| parse_date(s).is_some() || is_datetime(s);
    if !valid(value) || !valid(before) {
        return false;
    }
    if value.len() == 10 || before.len() == 10 {
        return value[..10] > before[..10];
    }
    value.replace(' ', "T") > before.replace(' ', "T")
}

const PATTERN_CACHE_MAX: usize = 256;

fn compile(pattern: &str) -> Result<Regex, regex::Error> {
    static CACHE: OnceLock<Mutex<HashMap<String, Regex>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(re) = cache.lock().unwrap().get(pattern) {
        return Ok(re.clone());
    }
    // The size limit bounds the work a hostile pattern can ask for; the engine has no backtracking.
    let re = RegexBuilder::new(pattern).size_limit(1 << 20).build()?;
    let mut guard = cache.lock().unwrap();
    if guard.len() >= PATTERN_CACHE_MAX {
        guard.clear();
    }
    guard.insert(pattern.to_string(), re.clone());
    Ok(re)
}

/// Whether the whole value matches `pattern`. An invalid pattern is a programming error.
pub(crate) fn matches_pattern(pattern: &str, value: &str) -> LuaResult<bool> {
    let anchored = format!("^(?:{pattern})$");
    compile(&anchored)
        .map(|re| re.is_match(value))
        .map_err(|e| {
            LuaError::RuntimeError(format!(
                "ctx:validate: pattern '{pattern}' is not valid: {e}"
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_accept_and_refuse() {
        for (rule, good, bad) in [
            ("url", "https://example.com/a?b=1", "example.com"),
            ("url", "http://localhost:3000", "ftp://x.com"),
            (
                "uuid",
                "123e4567-e89b-12d3-a456-426614174000",
                "123e4567e89b12d3a456426614174000",
            ),
            ("date", "2024-02-29", "2023-02-29"),
            ("date", "1999-12-31", "2024-13-01"),
            ("datetime", "2024-05-01T10:30:00Z", "2024-05-01"),
            (
                "datetime",
                "2024-05-01 10:30:15.250+02:00",
                "2024-05-01T25:00",
            ),
            ("slug", "my-first-post", "My_Post"),
            ("slug", "a1", "-a"),
            ("phone", "+55 (11) 91234-5678", "12345"),
            ("phone", "11912345678", "abc1234567"),
            ("boolean", "true", "yes"),
        ] {
            assert_eq!(format_rule(rule, good), Some((rule, true)), "{rule} {good}");
            assert_eq!(format_rule(rule, bad), Some((rule, false)), "{rule} {bad}");
        }
    }

    #[test]
    fn after_compares_dates_in_time_order() {
        assert!(is_after("2024-05-02", "2024-05-01"));
        assert!(!is_after("2024-05-01", "2024-05-01"));
        assert!(is_after("2024-05-01T10:00:00", "2024-05-01 09:59:59"));
        assert!(!is_after("soon", "2024-05-01"));
    }

    #[test]
    fn pattern_matches_the_whole_value_and_allows_alternation() {
        assert!(matches_pattern("[A-Z]{3}-\\d+", "ABC-12").unwrap());
        assert!(!matches_pattern("[A-Z]{3}", "ABCD").unwrap());
        assert!(matches_pattern("a|b", "b").unwrap());
        assert!(matches_pattern("(", "x").is_err());
    }
}
