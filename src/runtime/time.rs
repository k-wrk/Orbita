//! `ob:time`: format and relative dates for the UTC text a database returns.
//!
//! A value is a unix time in seconds or text: `YYYY-MM-DD HH:MM:SS` (read as UTC, the form the
//! database gives), `YYYY-MM-DD`, or ISO 8601 with `T` and a `Z` or `±HH:MM` offset. Month and day
//! names and the words of `relative` come from the `[time]` table of the locale catalogue
//! (`locales/<locale>.toml`); English is built in.

use std::sync::{Arc, OnceLock, RwLock};

use mlua::{Lua, Result as LuaResult, Table, Value};

use crate::runtime::stdlib::RuntimeContext;

const BUILTIN_EN: &str = include_str!("../../templates/locales/en.toml");

fn builtin() -> &'static serde_json::Value {
    static EN: OnceLock<serde_json::Value> = OnceLock::new();
    EN.get_or_init(|| {
        toml::from_str::<toml::Value>(BUILTIN_EN)
            .ok()
            .and_then(|v| serde_json::to_value(v).ok())
            .unwrap_or(serde_json::Value::Null)
    })
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
pub(crate) fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

fn valid_date(y: i64, m: u32, d: u32) -> bool {
    (1..=12).contains(&m) && d >= 1 && {
        let next = if m == 12 {
            days_from_civil(y + 1, 1, 1)
        } else {
            days_from_civil(y, m + 1, 1)
        };
        (d as i64) <= next - days_from_civil(y, m, 1)
    }
}

/// Unix seconds for a text value, or `None` when it is not a date.
pub fn parse(text: &str) -> Option<i64> {
    let t = text.trim();
    let (date, rest) = match t.split_once(['T', ' ']) {
        Some((d, r)) => (d, Some(r)),
        None => (t, None),
    };
    let mut dp = date.split('-');
    let y: i64 = dp.next()?.parse().ok()?;
    let m: u32 = dp.next()?.parse().ok()?;
    let d: u32 = dp.next()?.parse().ok()?;
    if dp.next().is_some() || date.len() != 10 || !valid_date(y, m, d) {
        return None;
    }
    let mut secs = days_from_civil(y, m, d) * 86400;
    if let Some(rest) = rest {
        let (clock, offset) = match rest.find(['Z', 'z', '+', '-']) {
            Some(i) => (&rest[..i], Some(&rest[i..])),
            None => (rest, None),
        };
        let clock = clock.split('.').next()?;
        let mut cp = clock.split(':');
        let h: i64 = cp.next()?.parse().ok()?;
        let mi: i64 = cp.next()?.parse().ok()?;
        let s: i64 = cp.next().map_or(Some(0), |v| v.parse().ok())?;
        if !(0..24).contains(&h) || !(0..60).contains(&mi) || !(0..61).contains(&s) {
            return None;
        }
        secs += h * 3600 + mi * 60 + s;
        if let Some(o) = offset {
            secs -= parse_offset(o)? as i64;
        }
    }
    Some(secs)
}

/// `Z`, `UTC`, `+02:00`, `-0300` or `-03` as seconds east of UTC.
pub fn parse_offset(text: &str) -> Option<i32> {
    let t = text.trim();
    if t.eq_ignore_ascii_case("z") || t.eq_ignore_ascii_case("utc") || t.is_empty() {
        return Some(0);
    }
    let sign = match t.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let digits: String = t[1..].chars().filter(|c| *c != ':').collect();
    if !digits.chars().all(|c| c.is_ascii_digit()) || !(digits.len() == 2 || digits.len() == 4) {
        return None;
    }
    let h: i32 = digits[..2].parse().ok()?;
    let m: i32 = if digits.len() == 4 {
        digits[2..].parse().ok()?
    } else {
        0
    };
    (h <= 23 && m <= 59).then_some(sign * (h * 3600 + m * 60))
}

/// The words a locale provides, with English behind it.
pub struct Words {
    locale: Option<serde_json::Value>,
}

impl Words {
    pub fn new(locale: Option<serde_json::Value>) -> Self {
        Words { locale }
    }

    fn lookup(&self, key: &str) -> Option<&serde_json::Value> {
        self.locale
            .as_ref()
            .and_then(|l| l.get("time")?.get(key))
            .or_else(|| builtin().get("time")?.get(key))
    }

    fn text(&self, key: &str) -> String {
        self.lookup(key)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    }

    fn item(&self, key: &str, i: usize) -> String {
        self.lookup(key)
            .and_then(|v| v.get(i))
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    }
}

/// Formats `unix` seconds shifted by `offset` seconds. Tokens: `%Y %m %d %e %H %I %M %S %p %B %b
/// %A %a %z %%`; the names of `%B %b %A %a %p` come from `words`.
pub fn format(unix: i64, offset: i32, fmt: &str, words: &Words) -> String {
    let local = unix + offset as i64;
    let days = local.div_euclid(86400);
    let secs = local.rem_euclid(86400);
    let (y, mo, d) = civil_from_days(days);
    let (h, mi, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    let weekday = (days + 4).rem_euclid(7) as usize; // 1970-01-01 was a Thursday
    let mut out = String::new();
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('Y') => out.push_str(&format!("{y:04}")),
            Some('m') => out.push_str(&format!("{mo:02}")),
            Some('d') => out.push_str(&format!("{d:02}")),
            Some('e') => out.push_str(&d.to_string()),
            Some('H') => out.push_str(&format!("{h:02}")),
            Some('I') => out.push_str(&format!("{:02}", if h % 12 == 0 { 12 } else { h % 12 })),
            Some('M') => out.push_str(&format!("{mi:02}")),
            Some('S') => out.push_str(&format!("{s:02}")),
            Some('p') => out.push_str(&words.text(if h < 12 { "am" } else { "pm" })),
            Some('B') => out.push_str(&words.item("months", mo as usize - 1)),
            Some('b') => out.push_str(&words.item("months_short", mo as usize - 1)),
            Some('A') => out.push_str(&words.item("days", weekday)),
            Some('a') => out.push_str(&words.item("days_short", weekday)),
            Some('z') => {
                let o = offset.abs();
                out.push_str(&format!(
                    "{}{:02}:{:02}",
                    if offset < 0 { '-' } else { '+' },
                    o / 3600,
                    (o % 3600) / 60
                ));
            }
            Some('%') => out.push('%'),
            Some(other) => {
                out.push('%');
                out.push(other);
            }
            None => out.push('%'),
        }
    }
    out
}

/// "5 min ago", "in 2 h", or the date once it is a week away. `now` and `unix` are unix seconds.
pub fn relative(unix: i64, now: i64, offset: i32, words: &Words) -> String {
    let diff = now - unix;
    let (past, abs) = (diff >= 0, diff.abs());
    let fill = |key: &str, n: i64| words.text(key).replace(":n", &n.to_string());
    if abs < 60 {
        words.text("now")
    } else if abs < 3600 {
        fill(if past { "ago_minutes" } else { "in_minutes" }, abs / 60)
    } else if abs < 86400 {
        fill(if past { "ago_hours" } else { "in_hours" }, abs / 3600)
    } else if abs < 7 * 86400 {
        fill(if past { "ago_days" } else { "in_days" }, abs / 86400)
    } else {
        format(unix, offset, &words.text("date"), words)
    }
}

struct TimeState {
    locale: String,
    tz: String,
}

fn lua_value_to_unix(v: &Value) -> Option<i64> {
    match v {
        Value::Integer(n) => Some(*n as i64),
        Value::Number(n) => Some(*n as i64),
        Value::String(s) => parse(&s.to_str().ok()?),
        _ => None,
    }
}

fn unknown_zone(tz: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!(
        "ob:time: unknown time zone '{tz}' (use an offset such as \"-03:00\"; daylight-saving time is the app's job)"
    ))
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn build_time_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let configured = crate::config::AppConfig::load(&ctx.project_dir).app.locale;
    let state = Arc::new(RwLock::new(TimeState {
        locale: configured,
        tz: "UTC".into(),
    }));
    let t = lua.create_table()?;

    let words_for = {
        let ctx = ctx.clone();
        move |locale: &str| {
            Words::new(crate::runtime::i18n::load_locale_from_disk_or_embed(
                &ctx, locale,
            ))
        }
    };
    let resolve = {
        let state = state.clone();
        move |opts: &Option<Table>| -> LuaResult<(String, i32)> {
            let st = state.read().unwrap();
            let locale = opts
                .as_ref()
                .and_then(|o| o.get::<String>("locale").ok())
                .unwrap_or_else(|| st.locale.clone());
            let tz = opts
                .as_ref()
                .and_then(|o| o.get::<String>("tz").ok())
                .unwrap_or_else(|| st.tz.clone());
            let offset = parse_offset(&tz).ok_or_else(|| unknown_zone(&tz))?;
            Ok((locale, offset))
        }
    };

    t.set("now", lua.create_function(|_, ()| Ok(now_unix()))?)?;
    t.set(
        "parse",
        lua.create_function(|_, v: Value| Ok(lua_value_to_unix(&v)))?,
    )?;

    {
        let state = state.clone();
        t.set(
            "set_locale",
            lua.create_function(move |_, l: String| {
                state.write().unwrap().locale = l;
                Ok(true)
            })?,
        )?;
    }
    {
        let state = state.clone();
        t.set(
            "set_timezone",
            lua.create_function(move |_, tz: String| {
                if parse_offset(&tz).is_none() {
                    return Err(unknown_zone(&tz));
                }
                state.write().unwrap().tz = tz;
                Ok(true)
            })?,
        )?;
    }

    {
        let (words_for, resolve) = (words_for.clone(), resolve.clone());
        t.set(
            "format",
            lua.create_function(
                move |_, (v, fmt, opts): (Value, Option<String>, Option<Table>)| {
                    let Some(unix) = lua_value_to_unix(&v) else {
                        return Ok(None);
                    };
                    let (locale, offset) = resolve(&opts)?;
                    let words = words_for(&locale);
                    let pattern = match fmt.as_deref() {
                        None | Some("date") => words.text("date"),
                        Some("datetime") => words.text("datetime"),
                        Some(p) => p.to_string(),
                    };
                    Ok(Some(format(unix, offset, &pattern, &words)))
                },
            )?,
        )?;
    }
    t.set(
        "relative",
        lua.create_function(move |_, (v, opts): (Value, Option<Table>)| {
            let Some(unix) = lua_value_to_unix(&v) else {
                return Ok(None);
            };
            let (locale, offset) = resolve(&opts)?;
            // `now` is an option so a test, or a page rendered from a cache, can fix the clock.
            let now = opts
                .as_ref()
                .and_then(|o| o.get::<Value>("now").ok())
                .and_then(|n| lua_value_to_unix(&n))
                .unwrap_or_else(now_unix);
            Ok(Some(relative(unix, now, offset, &words_for(&locale))))
        })?,
    )?;
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt() -> Words {
        let toml_text = include_str!("../../templates/locales/pt-BR.toml");
        let v: toml::Value = toml::from_str(toml_text).unwrap();
        Words::new(serde_json::to_value(v).ok())
    }
    fn en() -> Words {
        Words::new(None)
    }

    #[test]
    fn database_text_iso_and_dates_parse() {
        let base = parse("2026-12-16 10:30:00").unwrap();
        assert_eq!(parse("2026-12-16T10:30:00Z"), Some(base));
        assert_eq!(parse("2026-12-16T07:30:00-03:00"), Some(base));
        assert_eq!(parse("2026-12-16T10:30:00.250Z"), Some(base));
        assert_eq!(parse("2026-12-16"), Some(base - 10 * 3600 - 30 * 60));
        assert_eq!(parse("1970-01-01 00:00:00"), Some(0));
        assert_eq!(parse("2026-02-30"), None);
        assert_eq!(parse("2026-13-01"), None);
        assert_eq!(parse("yesterday"), None);
        assert_eq!(parse("2026-12-16 25:00:00"), None);
    }

    #[test]
    fn formats_in_english_and_portuguese() {
        let t = parse("2026-12-16 15:05:09").unwrap(); // a Wednesday
        assert_eq!(
            format(t, 0, "%A, %B %e %Y %I:%M %p", &en()),
            "Wednesday, December 16 2026 03:05 PM"
        );
        assert_eq!(
            format(t, 0, "%a %b %d/%m/%Y %H:%M:%S %z", &en()),
            "Wed Dec 16/12/2026 15:05:09 +00:00"
        );
        assert_eq!(
            format(t, 0, "%A, %e de %B", &pt()),
            "quarta-feira, 16 de dezembro"
        );
        assert_eq!(format(t, 0, &pt().text("date"), &pt()), "16/12/2026");
        assert_eq!(format(t, 0, "100%% %q", &en()), "100% %q");
    }

    #[test]
    fn a_zone_moves_the_date_across_midnight() {
        let t = parse("2026-12-16 01:30:00").unwrap();
        assert_eq!(format(t, 0, "%Y-%m-%d %H:%M", &en()), "2026-12-16 01:30");
        let west = parse_offset("-03:00").unwrap();
        assert_eq!(
            format(t, west, "%Y-%m-%d %H:%M %z", &en()),
            "2026-12-15 22:30 -03:00"
        );
        let east = parse_offset("+14:00").unwrap();
        assert_eq!(format(t, east, "%Y-%m-%d %H:%M", &en()), "2026-12-16 15:30");
        assert_eq!(parse_offset("nowhere"), None);
        assert_eq!(parse_offset("+25:00"), None);
    }

    #[test]
    fn relative_changes_wording_at_each_boundary() {
        let now = parse("2026-12-16 12:00:00").unwrap();
        let r = |secs: i64, w: &Words| relative(now - secs, now, 0, w);
        assert_eq!(r(0, &en()), "just now");
        assert_eq!(r(59, &en()), "just now");
        assert_eq!(r(60, &en()), "1 min ago");
        assert_eq!(r(3599, &en()), "59 min ago");
        assert_eq!(r(3600, &en()), "1 h ago");
        assert_eq!(r(86399, &en()), "23 h ago");
        assert_eq!(r(86400, &en()), "1 d ago");
        assert_eq!(r(6 * 86400 + 86399, &en()), "6 d ago");
        assert_eq!(r(7 * 86400, &en()), "Dec 9, 2026");
        assert_eq!(r(-300, &en()), "in 5 min");
        assert_eq!(r(-7200, &en()), "in 2 h");
        assert_eq!(r(300, &pt()), "há 5 min");
        assert_eq!(r(-300, &pt()), "em 5 min");
        assert_eq!(r(7 * 86400, &pt()), "09/12/2026");
    }

    #[tokio::test]
    async fn the_module_formats_the_text_a_database_returns() {
        use crate::permissions::Permissions;
        use crate::runtime::OrbRuntime;
        let rt = OrbRuntime::new(
            std::path::PathBuf::from("."),
            Permissions::default(),
            None,
            Vec::new(),
        )
        .unwrap();
        rt.eval_source(
            r#"
            local time = require("ob:time")
            local created = "2026-12-16 01:30:00"
            assert(time.format(created, "%d/%m %H:%M") == "16/12 01:30")
            assert(time.format(created, "%d/%m %H:%M", { tz = "-03:00" }) == "15/12 22:30")
            time.set_timezone("-03:00")
            assert(time.format(created, "%H:%M") == "22:30")
            assert(time.relative(created, { now = "2026-12-16 01:35:00" }) == "5 min ago")
            assert(time.format("garbage") == nil)
            assert(not pcall(time.set_timezone, "Mars/Olympus"))
            assert(time.now() > 1700000000)
        "#,
            "@time",
        )
        .await
        .unwrap();
    }
}
