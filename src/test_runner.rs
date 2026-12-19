use crate::style::Style;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Result;
use mlua::Table;

use crate::permissions::Permissions;
use crate::runtime::OrbRuntime;

const TEST_HARNESS_LUA: &str = r#"
local __orb_tests = {}
local __orb_suite = ""

local function __deep_equal(a, b)
    if a == b then return true end
    if type(a) ~= "table" or type(b) ~= "table" then return false end
    for k, v in pairs(a) do
        if not __deep_equal(v, b[k]) then return false end
    end
    for k, _ in pairs(b) do
        if a[k] == nil then return false end
    end
    return true
end

local function __show(v, depth)
    depth = depth or 0
    if type(v) == "string" then return string.format("%q", v) end
    if type(v) ~= "table" then return tostring(v) end
    if depth >= 3 then return "{...}" end
    local keys = {}
    for k in pairs(v) do table.insert(keys, k) end
    table.sort(keys, function(a, b) return tostring(a) < tostring(b) end)
    local parts = {}
    for _, k in ipairs(keys) do
        local key = type(k) == "string" and k or "[" .. tostring(k) .. "]"
        table.insert(parts, key .. " = " .. __show(v[k], depth + 1))
    end
    return "{ " .. table.concat(parts, ", ") .. " }"
end

function describe(name, fn)
    local prev = __orb_suite
    if prev == "" then
        __orb_suite = name
    else
        __orb_suite = prev .. " > " .. name
    end
    fn()
    __orb_suite = prev
end

function test(name, fn)
    local full_name = name
    if __orb_suite ~= "" then
        full_name = __orb_suite .. " :: " .. name
    end
    table.insert(__orb_tests, { name = full_name, fn = fn })
end

it = test

function expect(actual)
    return {
        to_be = function(expected)
            if actual ~= expected then
                error("expected " .. tostring(expected) .. ", got " .. tostring(actual), 2)
            end
        end,
        to_equal = function(expected)
            if not __deep_equal(actual, expected) then
                error("expected " .. __show(expected) .. ", got " .. __show(actual), 2)
            end
        end,
        to_contain = function(needle)
            if type(actual) == "string" then
                if not string.find(actual, tostring(needle), 1, true) then
                    error("expected '" .. actual .. "' to contain '" .. tostring(needle) .. "'", 2)
                end
            elseif type(actual) == "table" then
                for _, v in ipairs(actual) do
                    if v == needle then return end
                end
                error("expected the table to contain " .. tostring(needle), 2)
            else
                error("to_contain expects a string or a table", 2)
            end
        end,
        to_be_truthy = function()
            if not actual then
                error("expected a truthy value, got " .. tostring(actual), 2)
            end
        end,
        to_be_falsy = function()
            if actual then
                error("expected a falsy value, got " .. tostring(actual), 2)
            end
        end,
        to_throw = function(expected_substr)
            if type(actual) ~= "function" then
                error("to_throw expects a function", 2)
            end
            local ok, err = pcall(actual)
            if ok then
                error("expected the function to raise an error, but it finished without one", 2)
            end
            if expected_substr and not string.find(tostring(err), expected_substr, 1, true) then
                error("error '" .. tostring(err) .. "' does not contain '" .. expected_substr .. "'", 2)
            end
        end,
    }
end

function __orb_run_collected_tests()
    local results = {}
    local filter = __orb_filter and string.lower(__orb_filter) or nil
    for _, t in ipairs(__orb_tests) do
      if not filter or string.find(string.lower(t.name), filter, 1, true) or __orb_file_matches then
        local ok, err = pcall(t.fn)
        table.insert(results, {
            name = t.name,
            ok = ok,
            error = ok and "" or tostring(err),
        })
      end
    end
    return results
end
"#;

#[derive(Default, Clone, Copy)]
pub struct TestOptions<'a> {
    pub reset: bool,
    pub no_migrate: bool,
    pub filter: Option<&'a str>,
    pub coverage: bool,
    pub lcov: Option<&'a Path>,
    /// Print one JSON document instead of the text report.
    pub json: bool,
}

struct EphemeralTestDbGuard {
    path: PathBuf,
    /// The database to point back at when this one goes away (`None`: no override at all).
    restore: Option<String>,
}

impl Drop for EphemeralTestDbGuard {
    fn drop(&mut self) {
        crate::config::set_database_override(self.restore.take());
        let _ = std::fs::remove_file(&self.path);
        let mut wal = self.path.as_os_str().to_os_string();
        wal.push("-wal");
        let _ = std::fs::remove_file(wal);
        let mut shm = self.path.as_os_str().to_os_string();
        shm.push("-shm");
        let _ = std::fs::remove_file(shm);
    }
}

/// The JSON document of `ob test --json`: the counts, one entry per test, and what a green run
/// does not prove.
fn test_report(
    ok: bool,
    passed: usize,
    failed: usize,
    tests: Vec<serde_json::Value>,
    files: usize,
    coverage: bool,
    migrated_copy: bool,
) -> serde_json::Value {
    let mut not_verified = vec![
        "behaviour in a browser: no test drove a page".to_string(),
        "the production database: tests ran on the test database".to_string(),
    ];
    if !coverage {
        not_verified.push("coverage was not measured (use --coverage)".to_string());
    }
    if !migrated_copy {
        not_verified.push("migrations were not applied to a copy for each file".to_string());
    }
    serde_json::json!({
        "ok": ok,
        "passed": passed,
        "failed": failed,
        "skipped": 0,
        "files": files,
        "items": tests,
        "summary": {
            "verified": [format!("{} test(s) in {files} file(s) ran", passed + failed)],
            "not_verified": not_verified,
        },
    })
}

/// One test file's own copy of the migrated database, so what one file creates or inserts never
/// shows in another. Deleted with the guard.
fn copy_database_for_file(base: &Path, index: usize) -> Result<EphemeralTestDbGuard> {
    let mut name = base.as_os_str().to_os_string();
    name.push(format!("-file{index}"));
    let dest = PathBuf::from(name);
    let _ = std::fs::remove_file(&dest);
    let conn = rusqlite::Connection::open(base)?;
    conn.execute("VACUUM INTO ?1", [dest.to_string_lossy().as_ref()])?;
    Ok(EphemeralTestDbGuard {
        path: dest,
        restore: Some(base.to_string_lossy().to_string()),
    })
}

fn has_sql_migrations(project_dir: &Path) -> bool {
    let dir = crate::migrations::migrations_dir(project_dir);
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|e| {
        e.path().is_file()
            && e.path()
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("sql"))
    })
}

fn allow_temp_db_path(perms: &mut Permissions, db_path: &Path) {
    let s = db_path.to_string_lossy().to_string();
    for state in [&mut perms.allow_read, &mut perms.allow_write] {
        match state {
            crate::permissions::PermissionState::AllowAll => {}
            crate::permissions::PermissionState::Denied => {
                *state = crate::permissions::PermissionState::AllowList(vec![s.clone()]);
            }
            crate::permissions::PermissionState::AllowList(list) => {
                if !list.iter().any(|p| p == &s) {
                    list.push(s.clone());
                }
            }
        }
    }
}

pub async fn run_tests(
    project_dir: &Path,
    target: Option<&Path>,
    mut permissions: Permissions,
    opts: TestOptions<'_>,
) -> Result<bool> {
    let json = opts.json;
    macro_rules! say {
        ($($arg:tt)*) => {
            if !json {
                println!($($arg)*);
            }
        };
    }
    let mut json_tests: Vec<serde_json::Value> = Vec::new();
    let started = Instant::now();
    let files = discover_test_files(project_dir, target)?;

    if files.is_empty() {
        let hint = target
            .map(|t| crate::style::missing_file_hint(&project_dir.join(t)))
            .unwrap_or_default();
        say!(
            "No test files found (looking for *_test.lua, *_test.tyl, *.test.lua, *.test.tyl).{hint}"
        );
        if json {
            println!(
                "{}",
                test_report(true, 0, 0, Vec::new(), 0, opts.coverage, false)
            );
        }
        return Ok(true);
    }

    // Apply project migrations once per `ob test` run (unless `--no-migrate` or `--reset`, which
    // resets and migrates before each file). When the test database is `:memory:`, back the run
    // with an ephemeral temporary SQLite file so the migrated schema is shared across every test
    // file in the run and deleted on exit.
    let _ephemeral_db_guard = if !opts.no_migrate && !opts.reset && has_sql_migrations(project_dir)
    {
        let db_target = crate::config::AppConfig::load(project_dir).database.path;
        let guard = if db_target == ":memory:" || db_target.trim().is_empty() {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let tmp =
                std::env::temp_dir().join(format!("orbita-test-{}-{nanos}.db", std::process::id()));
            crate::config::set_database_override(Some(tmp.to_string_lossy().to_string()));
            allow_temp_db_path(&mut permissions, &tmp);
            Some(EphemeralTestDbGuard {
                path: tmp,
                restore: None,
            })
        } else {
            None
        };
        let dir = project_dir.to_path_buf();
        let applied =
            tokio::task::spawn_blocking(move || crate::migrations::run_migrations(&dir)).await??;
        if !applied.is_empty() {
            say!("(migrated: applied {} migration(s))", applied.len());
        }
        guard
    } else {
        None
    };

    let reset = opts.reset;
    let filter = opts.filter;

    let mut total_passed = 0usize;
    let mut total_failed = 0usize;
    // File path -> (1-based line number -> execution count)
    let mut coverage_map: BTreeMap<String, BTreeMap<usize, u64>> = BTreeMap::new();

    let mut printed_a_file = false;
    let base_db = _ephemeral_db_guard.as_ref().map(|g| g.path.clone());
    // A status line while files run (more than one, on a terminal); wiped before each print.
    let progress = if files.len() > 1 && !json {
        crate::style::Progress::new()
    } else {
        crate::style::Progress::default_off()
    };
    for (file_index, file) in files.iter().enumerate() {
        let rel = file.strip_prefix(project_dir).unwrap_or(file);
        let file_matches = filter.is_some_and(|f| {
            rel.to_string_lossy()
                .to_lowercase()
                .contains(&f.to_lowercase())
        });
        if filter.is_none() {
            // A blank line between files; the first one follows the blank line `ob` prints before
            // every command.
            let gap = if printed_a_file { "\n" } else { "" };
            say!("{gap}{}", Style::stdout().cyan(rel.display()));
            printed_a_file = true;
        }

        if reset {
            // The PostgreSQL and MySQL clients are synchronous and start their own runtime, which
            // is not allowed on a thread that drives async tasks: run the reset on a blocking one.
            let dir = project_dir.to_path_buf();
            let (dropped, applied) =
                tokio::task::spawn_blocking(move || crate::migrations::reset_database(&dir))
                    .await??;
            say!("  (reset: dropped {dropped} table(s), applied {applied} migration(s))");
        }

        // With a migrated test database, each file gets its own copy of it.
        let mut file_permissions = permissions.clone();
        let _file_db = match &base_db {
            Some(base) if !reset => {
                let copy = copy_database_for_file(base, file_index)?;
                crate::config::set_database_override(Some(copy.path.to_string_lossy().to_string()));
                allow_temp_db_path(&mut file_permissions, &copy.path);
                Some(copy)
            }
            _ => None,
        };
        progress.show(file_index, files.len(), rel.display());
        let rt = OrbRuntime::new(
            project_dir.to_path_buf(),
            file_permissions,
            None,
            Vec::new(),
        )?;
        let cov_tracker = if opts.coverage {
            Some(rt.enable_coverage())
        } else {
            None
        };
        rt.eval_source(TEST_HARNESS_LUA, "@ob:test_harness").await?;
        if let Some(f) = filter {
            let globals = rt.lua().globals();
            globals.set("__orb_filter", f)?;
            globals.set("__orb_file_matches", file_matches)?;
        }
        rt.run_file(file).await?;

        let run_fn: mlua::Function = rt.lua().globals().get("__orb_run_collected_tests")?;
        let results: Table = run_fn.call_async(()).await?;
        if let Some(tracker) = cov_tracker {
            collect_coverage(rt.lua(), &tracker, &mut coverage_map);
        }
        progress.clear();
        let len = results.raw_len();
        if filter.is_some() && len > 0 {
            let gap = if printed_a_file { "\n" } else { "" };
            say!("{gap}{}", Style::stdout().cyan(rel.display()));
            printed_a_file = true;
        }

        let st = Style::stdout();
        for i in 1..=len {
            let entry: Table = results.raw_get(i)?;
            let name: String = entry.get("name")?;
            let ok: bool = entry.get("ok")?;
            json_tests.push(serde_json::json!({
                "file": rel.display().to_string(),
                "name": name,
                "status": if ok { "passed" } else { "failed" },
                "message": if ok { String::new() } else { entry.get::<String>("error")? },
            }));
            if ok {
                total_passed += 1;
                say!("  {} {name}", st.bold_green("[PASS]"));
            } else {
                total_failed += 1;
                let err: String = entry.get("error")?;
                say!("  {} {}", st.bold_red("[FAIL]"), st.bold(&name));
                for line in failure_lines(&st, &err) {
                    say!("         {line}");
                }
            }
        }
    }

    let elapsed = started.elapsed().as_millis();
    if let Some(f) = filter
        && total_passed + total_failed == 0
    {
        let gap = if printed_a_file { "\n" } else { "" };
        say!("{gap}No test matches '{f}' (it is compared with test names and file paths).");
    }
    let st = Style::stdout();
    let passed = st.green(format!("{total_passed} passed"));
    let failed = if total_failed == 0 {
        st.dim(format!("{total_failed} failed"))
    } else {
        st.bold_red(format!("{total_failed} failed"))
    };
    say!(
        "\n{} {passed}, {failed} {}",
        st.bold("Summary:"),
        st.dim(format!("({} file(s) in {elapsed}ms)", files.len()))
    );

    // A filter that matches nothing is almost always a typo: do not let it pass a CI job.
    let none_matched = filter.is_some() && total_passed + total_failed == 0;
    if !json {
        println!(
            "{} {}",
            st.bold("Not verified:"),
            st.dim("behaviour in a browser, the production database, and coverage unless --coverage is given.")
        );
    }
    if json {
        if opts.coverage
            && let Some(lcov_path) = opts.lcov
        {
            write_lcov(&coverage_map, lcov_path)?;
        }
        println!(
            "{}",
            test_report(
                total_failed == 0 && !none_matched,
                total_passed,
                total_failed,
                json_tests,
                files.len(),
                opts.coverage,
                base_db.is_some()
            )
        );
        return Ok(total_failed == 0 && !none_matched);
    }

    if opts.coverage {
        print_coverage_report(&coverage_map);
        if let Some(lcov_path) = opts.lcov {
            write_lcov(&coverage_map, lcov_path)?;
            say!("Coverage report written to {}", lcov_path.display());
        }
    }

    Ok(total_failed == 0 && !none_matched)
}

/// How a failure reads: `expected X, got Y` becomes two aligned lines, the wanted value in green and
/// the received one in red; any other message stays one red line.
fn failure_lines(st: &Style, err: &str) -> Vec<String> {
    let first = err.lines().next().unwrap_or(err);
    if let Some(rest) = first
        .split_once(": ")
        .map(|(_, r)| r)
        .filter(|r| r.starts_with("expected "))
    {
        return split_expected(st, rest).unwrap_or_else(|| vec![st.red(err)]);
    }
    match split_expected(st, first) {
        Some(lines) => lines,
        None => vec![st.red(err)],
    }
}

fn split_expected(st: &Style, text: &str) -> Option<Vec<String>> {
    let body = text.strip_prefix("expected ")?;
    let (want, got) = body.rsplit_once(", got ")?;
    Some(vec![
        format!("{} {}", st.dim("expected:"), st.green(want)),
        format!("{} {}", st.dim("received:"), st.red(got)),
    ])
}

/// Runs tests in `--watch` mode, re-running automatically when source or test files change.
/// Exits cleanly on Ctrl+C.
pub async fn watch_tests(
    project_dir: &Path,
    target: Option<&Path>,
    permissions: Permissions,
    opts: TestOptions<'_>,
) -> Result<()> {
    println!(
        "[watch] Watching tests in '{}' (Ctrl+C to stop)...",
        project_dir.display()
    );
    let mut snapshot = crate::watch::take_snapshot(project_dir);
    let mut interrupt = crate::watch::Interrupt::new();

    loop {
        if let Err(err) = run_tests(project_dir, target, permissions.clone(), opts).await {
            eprintln!("[watch] test run error: {err:#}");
        }
        loop {
            tokio::select! {
                _ = interrupt.next() => {
                    println!("\n[watch] Stopped.");
                    return Ok(());
                }
                _ = tokio::time::sleep(Duration::from_millis(250)) => {
                    let current = crate::watch::take_snapshot(project_dir);
                    if current != snapshot {
                        snapshot = current;
                        println!("\n[watch] Change detected — re-running tests...\n");
                        break;
                    }
                }
            }
        }
    }
}

/// `*_test.lua`, `*_test.tyl`, `*.test.lua` and `*.test.tyl`, with or without their extension in the chunk name.
fn is_test_file(name: &str) -> bool {
    let stem = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .trim_end_matches(".tyl")
        .trim_end_matches(".lua");
    stem.ends_with("_test") || stem.ends_with(".test")
}

fn collect_coverage(
    lua: &mlua::Lua,
    tracker: &crate::runtime::CoverageTracker,
    out: &mut BTreeMap<String, BTreeMap<usize, u64>>,
) {
    let entries = tracker.0.lock().unwrap();
    for (file, key) in entries.iter() {
        // The test files are not the code under test: counting them raised the percentage.
        if is_test_file(file) {
            continue;
        }
        let Ok(func) = lua.registry_value::<mlua::Function>(key) else {
            continue;
        };
        let lines = out.entry(file.clone()).or_default();
        func.coverage(|cov| {
            for (idx, &hits) in cov.hits.iter().enumerate() {
                if hits >= 0 {
                    let line_no = idx;
                    if line_no > 0 {
                        *lines.entry(line_no).or_insert(0) += hits as u64;
                    }
                }
            }
        });
    }
}

fn print_coverage_report(map: &BTreeMap<String, BTreeMap<usize, u64>>) {
    if map.is_empty() {
        return;
    }
    let st = Style::stdout();
    println!("\n{}", st.bold("Coverage:"));
    let mut total_lines = 0usize;
    let mut total_hit = 0usize;
    for (file, lines) in map {
        let found = lines.len();
        let hit = lines.values().filter(|&&c| c > 0).count();
        if found == 0 {
            continue;
        }
        total_lines += found;
        total_hit += hit;
        let pct = (hit as f64 / found as f64) * 100.0;
        println!("  {file:<44} {hit:>4}/{found:<4} ({pct:>5.1}%)");
    }
    if total_lines > 0 {
        let pct = (total_hit as f64 / total_lines as f64) * 100.0;
        println!(
            "  {:<44} {total_hit:>4}/{total_lines:<4} ({pct:>5.1}%)",
            st.bold("Total")
        );
    }
}

fn write_lcov(map: &BTreeMap<String, BTreeMap<usize, u64>>, path: &Path) -> Result<()> {
    let mut buf = String::new();
    for (file, lines) in map {
        if lines.is_empty() {
            continue;
        }
        buf.push_str(&format!("SF:{file}\n"));
        let mut hit = 0usize;
        for (line, count) in lines {
            if *count > 0 {
                hit += 1;
            }
            buf.push_str(&format!("DA:{line},{count}\n"));
        }
        buf.push_str(&format!("LF:{}\nLH:{hit}\nend_of_record\n", lines.len()));
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, buf)?;
    Ok(())
}

fn discover_test_files(project_dir: &Path, target: Option<&Path>) -> Result<Vec<PathBuf>> {
    if let Some(t) = target {
        let full = if t.is_absolute() {
            t.to_path_buf()
        } else {
            project_dir.join(t)
        };
        if full.is_file() {
            return Ok(vec![full]);
        }
        let mut out = Vec::new();
        collect_test_files_recursive(&full, &mut out)?;
        out.sort();
        return Ok(out);
    }

    let mut out = Vec::new();
    collect_test_files_recursive(project_dir, &mut out)?;
    out.sort();
    Ok(out)
}

fn collect_test_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();

        if path.is_dir() {
            if matches!(name.as_str(), ".git" | ".ob" | "target" | "node_modules") {
                continue;
            }
            collect_test_files_recursive(&path, out)?;
        } else if is_test_filename(&name) {
            out.push(path);
        }
    }
    Ok(())
}

fn is_test_filename(name: &str) -> bool {
    name.ends_with("_test.lua")
        || name.ends_with("_test.tyl")
        || name.ends_with("_test.luax")
        || name.ends_with(".test.lua")
        || name.ends_with(".test.tyl")
        || name.ends_with(".test.luax")
}

#[cfg(test)]
mod coverage_tests {
    use super::is_test_file;

    #[test]
    fn test_files_are_recognised_by_name() {
        for yes in [
            "src/apps/x/x_test.tyl",
            "a/b.test.lua",
            "x_test",
            "c\\d_test.tyl",
        ] {
            assert!(is_test_file(yes), "{yes}");
        }
        for no in [
            "src/apps/x/routes/index.tyl",
            "src/lib/latest.tyl",
            "contest.tyl",
        ] {
            assert!(!is_test_file(no), "{no}");
        }
    }
}
