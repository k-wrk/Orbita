//! Column types that reach Lua as text.
//!
//! `ob:db` has no date, decimal or JSON values: they are strings in Lua, on every database. SQLite
//! stores them as text already. The PostgreSQL and MySQL drivers return them in binary form, which
//! this module turns into the text a person would type (`2026-12-12 15:16:27`, `19.90`), and PostgreSQL
//! accepts text for them on the way in (see [`TextParam`]).

#[cfg(feature = "postgres")]
use postgres::types::{FromSql, IsNull, ToSql, Type, to_sql_checked};
#[cfg(feature = "postgres")]
use std::error::Error;

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm), and back.
#[cfg(feature = "postgres")]
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub(super) fn format_date(y: i64, m: u32, d: u32) -> String {
    format!("{y:04}-{m:02}-{d:02}")
}

fn fraction(micros: u32) -> String {
    if micros == 0 {
        return String::new();
    }
    let s = format!(".{micros:06}");
    s.trim_end_matches('0').to_string()
}

pub(super) fn format_time(h: u32, mi: u32, s: u32, micros: u32) -> String {
    format!("{h:02}:{mi:02}:{s:02}{}", fraction(micros))
}

pub(super) fn format_datetime(y: i64, m: u32, d: u32, h: u32, mi: u32, s: u32, us: u32) -> String {
    format!("{} {}", format_date(y, m, d), format_time(h, mi, s, us))
}

/// 2000-01-01, the epoch of PostgreSQL's binary dates, is this many days after 1970-01-01.
#[cfg(feature = "postgres")]
const PG_EPOCH_DAYS: i64 = 10_957;

#[cfg(feature = "postgres")]
fn pg_date(days: i64) -> String {
    let (y, m, d) = civil_from_days(days + PG_EPOCH_DAYS);
    format_date(y, m, d)
}

#[cfg(feature = "postgres")]
fn pg_timestamp(micros: i64) -> String {
    let days = micros.div_euclid(86_400_000_000);
    let rest = micros.rem_euclid(86_400_000_000);
    let (y, m, d) = civil_from_days(days + PG_EPOCH_DAYS);
    let secs = rest / 1_000_000;
    format_datetime(
        y,
        m,
        d,
        (secs / 3600) as u32,
        (secs % 3600 / 60) as u32,
        (secs % 60) as u32,
        (rest % 1_000_000) as u32,
    )
}

#[cfg(feature = "postgres")]
fn pg_time(micros: i64) -> String {
    let secs = micros / 1_000_000;
    format_time(
        (secs / 3600) as u32,
        (secs % 3600 / 60) as u32,
        (secs % 60) as u32,
        (micros % 1_000_000) as u32,
    )
}

#[cfg(feature = "postgres")]
fn be_i16(b: &[u8], at: usize) -> Result<i16, Box<dyn Error + Sync + Send>> {
    b.get(at..at + 2)
        .map(|x| i16::from_be_bytes([x[0], x[1]]))
        .ok_or_else(|| "short numeric value".into())
}

#[cfg(feature = "postgres")]
fn pg_numeric(b: &[u8]) -> Result<String, Box<dyn Error + Sync + Send>> {
    let ndigits_raw = be_i16(b, 0)?;
    if ndigits_raw < 0 {
        return Err("negative numeric ndigits".into());
    }
    let ndigits = ndigits_raw as usize;
    let weight = be_i16(b, 2)? as i32;
    let sign = be_i16(b, 4)? as u16;
    let dscale = be_i16(b, 6)?.max(0) as usize;
    match sign {
        0xC000 => return Ok("NaN".into()),
        0xD000 => return Ok("Infinity".into()),
        0xF000 => return Ok("-Infinity".into()),
        _ => {}
    }
    if 8 + ndigits.saturating_mul(2) > b.len() {
        return Err("truncated numeric payload".into());
    }
    let mut groups = Vec::with_capacity(ndigits);
    for i in 0..ndigits {
        groups.push(be_i16(b, 8 + i * 2)?.clamp(0, 9999) as u32);
    }
    let group = |i: i32| -> u32 {
        if i < 0 {
            0
        } else {
            groups.get(i as usize).copied().unwrap_or(0)
        }
    };
    let mut int_part = String::new();
    for i in 0..=weight.max(0) {
        let g = group(i);
        if int_part.is_empty() {
            int_part.push_str(&g.to_string());
        } else {
            int_part.push_str(&format!("{g:04}"));
        }
    }
    if weight < 0 {
        int_part = "0".into();
    }
    let mut frac = String::new();
    let mut i = weight + 1;
    while frac.len() < dscale {
        frac.push_str(&format!("{:04}", group(i)));
        i += 1;
    }
    frac.truncate(dscale);
    let mut out = String::new();
    if sign == 0x4000 {
        out.push('-');
    }
    out.push_str(&int_part);
    if dscale > 0 {
        out.push('.');
        out.push_str(&frac);
    }
    Ok(out)
}

/// A PostgreSQL value of a type with no Lua counterpart, read as text.
#[cfg(feature = "postgres")]
pub(super) struct TextColumn(pub String);

#[cfg(feature = "postgres")]
impl TextColumn {
    pub(super) fn handles(ty: &Type) -> bool {
        matches!(
            *ty,
            Type::TIMESTAMP
                | Type::TIMESTAMPTZ
                | Type::DATE
                | Type::TIME
                | Type::UUID
                | Type::JSON
                | Type::JSONB
                | Type::NUMERIC
        )
    }
}

#[cfg(feature = "postgres")]
impl<'a> FromSql<'a> for TextColumn {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn Error + Sync + Send>> {
        let i64_at = |raw: &[u8]| -> Result<i64, Box<dyn Error + Sync + Send>> {
            let a: [u8; 8] = raw.try_into().map_err(|_| "short value")?;
            Ok(i64::from_be_bytes(a))
        };
        let text = match *ty {
            Type::TIMESTAMP | Type::TIMESTAMPTZ => pg_timestamp(i64_at(raw)?),
            Type::DATE => {
                let a: [u8; 4] = raw.try_into().map_err(|_| "short value")?;
                pg_date(i32::from_be_bytes(a) as i64)
            }
            Type::TIME => pg_time(i64_at(raw)?),
            Type::UUID => {
                let h: String = raw.iter().map(|b| format!("{b:02x}")).collect();
                if h.len() != 32 {
                    return Err("short uuid".into());
                }
                format!(
                    "{}-{}-{}-{}-{}",
                    &h[0..8],
                    &h[8..12],
                    &h[12..16],
                    &h[16..20],
                    &h[20..]
                )
            }
            Type::JSON => String::from_utf8(raw.to_vec())?,
            // JSONB is a version byte (1) followed by the text.
            Type::JSONB => String::from_utf8(raw.get(1..).unwrap_or_default().to_vec())?,
            Type::NUMERIC => pg_numeric(raw)?,
            _ => return Err("unsupported type".into()),
        };
        Ok(TextColumn(text))
    }

    fn accepts(ty: &Type) -> bool {
        Self::handles(ty)
    }
}

/// A text value sent to a PostgreSQL parameter of any type. The text wire format lets the server
/// parse `'2026-12-12'` as a `date`, `'19.90'` as a `numeric` and `'{"a":1}'` as `jsonb`, so one
/// parameter type covers every column whose value is written the way people write it.
#[cfg(feature = "postgres")]
#[derive(Debug)]
pub(super) struct TextParam(pub String);

#[cfg(feature = "postgres")]
impl ToSql for TextParam {
    fn to_sql(
        &self,
        _: &Type,
        out: &mut bytes::BytesMut,
    ) -> Result<IsNull, Box<dyn Error + Sync + Send>> {
        out.extend_from_slice(self.0.as_bytes());
        Ok(IsNull::No)
    }

    fn accepts(_: &Type) -> bool {
        true
    }

    fn encode_format(&self, _: &Type) -> postgres::types::Format {
        postgres::types::Format::Text
    }

    to_sql_checked!();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "postgres")]
    #[test]
    fn dates_and_timestamps_match_what_the_server_prints() {
        // 2000-01-01 is day 0 of the PostgreSQL epoch; 2026-12-12 is 9842 days later.
        assert_eq!(pg_date(0), "2000-01-01");
        assert_eq!(pg_date(9_842), "2026-12-12");
        assert_eq!(pg_date(-1), "1999-12-31");
        assert_eq!(pg_timestamp(0), "2000-01-01 00:00:00");
        let t = 9_842 * 86_400_000_000i64 + (15 * 3600 + 16 * 60 + 27) * 1_000_000 + 753_786;
        assert_eq!(pg_timestamp(t), "2026-12-12 15:16:27.753786");
        assert_eq!(pg_timestamp(-1), "1999-12-31 23:59:59.999999");
        assert_eq!(pg_time(3_600_500_000), "01:00:00.5");
    }

    #[cfg(feature = "postgres")]
    #[test]
    fn numeric_keeps_its_scale_and_sign() {
        // 19.90 = digits [19, 9000], weight 0, scale 2.
        let enc = |digits: &[i16], weight: i16, sign: u16, scale: i16| {
            let mut v = Vec::new();
            v.extend((digits.len() as i16).to_be_bytes());
            v.extend(weight.to_be_bytes());
            v.extend(sign.to_be_bytes());
            v.extend(scale.to_be_bytes());
            for d in digits {
                v.extend(d.to_be_bytes());
            }
            v
        };
        assert_eq!(pg_numeric(&enc(&[19, 9000], 0, 0, 2)).unwrap(), "19.90");
        assert_eq!(
            pg_numeric(&enc(&[12, 3456, 7800], 1, 0x4000, 2)).unwrap(),
            "-123456.78"
        );
        assert_eq!(pg_numeric(&enc(&[], 0, 0, 0)).unwrap(), "0");
        assert_eq!(pg_numeric(&enc(&[5000], -1, 0, 4)).unwrap(), "0.5000");
        assert_eq!(pg_numeric(&enc(&[1, 0], 1, 0, 0)).unwrap(), "10000");
        assert_eq!(pg_numeric(&enc(&[], 0, 0xC000, 0)).unwrap(), "NaN");
    }

    #[test]
    fn mysql_style_formatting_drops_empty_fractions() {
        assert_eq!(
            format_datetime(2026, 1, 2, 3, 4, 5, 0),
            "2026-01-02 03:04:05"
        );
        assert_eq!(
            format_datetime(2026, 1, 2, 3, 4, 5, 120_000),
            "2026-01-02 03:04:05.12"
        );
    }
}
