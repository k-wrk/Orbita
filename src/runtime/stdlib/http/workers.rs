/// A worker count: a number, or `auto` for one worker per CPU the process may use (a container's CPU
/// limit counts). Anything else is not a count.
pub(super) fn parse_workers(v: &str) -> Option<usize> {
    let v = v.trim();
    if v.eq_ignore_ascii_case("auto") {
        return std::thread::available_parallelism().ok().map(|n| n.get());
    }
    v.parse::<usize>().ok()
}

/// The `workers` option of `http.serve`: a number, `"auto"`, or absent (the default).
pub(super) fn from_option(v: Option<mlua::Value>, default: usize) -> usize {
    match v {
        Some(mlua::Value::Integer(n)) if n >= 1 => n as usize,
        Some(mlua::Value::Number(n)) if n >= 1.0 => n as usize,
        Some(mlua::Value::String(v)) => v
            .to_str()
            .ok()
            .and_then(|v| parse_workers(&v))
            .unwrap_or(default),
        _ => default,
    }
    .max(1)
}

#[cfg(test)]
mod workers_tests {
    use super::parse_workers;

    #[test]
    fn a_worker_count_is_a_number_or_auto() {
        assert_eq!(parse_workers("4"), Some(4));
        assert_eq!(parse_workers(" 2 "), Some(2));
        assert!(parse_workers("auto").unwrap() >= 1);
        assert!(parse_workers("AUTO").unwrap() >= 1);
        assert_eq!(parse_workers("many"), None);
    }
}
