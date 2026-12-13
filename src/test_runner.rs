use crate::style::Style;
use std::path::{Path, PathBuf};
use std::time::Instant;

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
                error("tables/values are not equal", 2)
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

pub async fn run_tests(
    project_dir: &Path,
    target: Option<&Path>,
    permissions: Permissions,
    reset: bool,
    filter: Option<&str>,
) -> Result<bool> {
    let started = Instant::now();
    let files = discover_test_files(project_dir, target)?;

    if files.is_empty() {
        println!(
            "No test files found (looking for *_test.lua, *_test.tyl, *.test.lua, *.test.tyl)."
        );
        return Ok(true);
    }

    let mut total_passed = 0usize;
    let mut total_failed = 0usize;

    let mut printed_a_file = false;
    for file in &files {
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
            println!("{gap}{}", Style::stdout().cyan(rel.display()));
            printed_a_file = true;
        }

        if reset {
            // The PostgreSQL and MySQL clients are synchronous and start their own runtime, which
            // is not allowed on a thread that drives async tasks: run the reset on a blocking one.
            let dir = project_dir.to_path_buf();
            let (dropped, applied) =
                tokio::task::spawn_blocking(move || crate::migrations::reset_database(&dir))
                    .await??;
            println!("  (reset: dropped {dropped} table(s), applied {applied} migration(s))");
        }

        let rt = OrbRuntime::new(
            project_dir.to_path_buf(),
            permissions.clone(),
            None,
            Vec::new(),
        )?;
        rt.eval_source(TEST_HARNESS_LUA, "@ob:test_harness").await?;
        if let Some(f) = filter {
            let globals = rt.lua().globals();
            globals.set("__orb_filter", f)?;
            globals.set("__orb_file_matches", file_matches)?;
        }
        rt.run_file(file).await?;

        let run_fn: mlua::Function = rt.lua().globals().get("__orb_run_collected_tests")?;
        let results: Table = run_fn.call_async(()).await?;
        let len = results.raw_len();
        if filter.is_some() && len > 0 {
            let gap = if printed_a_file { "\n" } else { "" };
            println!("{gap}{}", Style::stdout().cyan(rel.display()));
            printed_a_file = true;
        }

        let st = Style::stdout();
        for i in 1..=len {
            let entry: Table = results.raw_get(i)?;
            let name: String = entry.get("name")?;
            let ok: bool = entry.get("ok")?;
            if ok {
                total_passed += 1;
                println!("  {} {name}", st.bold_green("[PASS]"));
            } else {
                total_failed += 1;
                let err: String = entry.get("error")?;
                println!("  {} {}", st.bold_red("[FAIL]"), st.bold(&name));
                println!("         {}", st.red(&err));
            }
        }
    }

    let elapsed = started.elapsed().as_millis();
    if let Some(f) = filter
        && total_passed + total_failed == 0
    {
        let gap = if printed_a_file { "\n" } else { "" };
        println!("{gap}No test matches '{f}' (it is compared with test names and file paths).");
    }
    let st = Style::stdout();
    let passed = st.green(format!("{total_passed} passed"));
    let failed = if total_failed == 0 {
        st.dim(format!("{total_failed} failed"))
    } else {
        st.bold_red(format!("{total_failed} failed"))
    };
    println!(
        "\n{} {passed}, {failed} {}",
        st.bold("Summary:"),
        st.dim(format!("({} file(s) in {elapsed}ms)", files.len()))
    );

    // A filter that matches nothing is almost always a typo: do not let it pass a CI job.
    let none_matched = filter.is_some() && total_passed + total_failed == 0;
    Ok(total_failed == 0 && !none_matched)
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
