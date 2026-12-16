//! `ctx:validate`: the old seven rules behave as in 0.9.16, the new rules, codes and typed values.

use crate::runtime::OrbRuntime;
use crate::runtime::Permissions;
use std::path::PathBuf;

async fn run(lua: &str) {
    let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();
    let src = format!(
        r#"
        local json = require("ob:json")
        local router = require("ob:router")
        local RULES, MESSAGES
        local app = router.new():post("/v", function(ctx)
            local data, errs, codes = ctx:validate(RULES, MESSAGES)
            return ctx:json({{ data = data, errs = errs, codes = codes }})
        end)
        local function post(body, rules, messages)
            RULES, MESSAGES = rules, messages
            local r = app:handle({{ method = "POST", path = "/v", query = {{}}, body = json.encode(body),
                headers = {{ ["content-type"] = "application/json" }} }})
            return json.decode(r.body)
        end
        {lua}
    "#
    );
    rt.eval_source(&src, "@validation").await.unwrap();
}

/// The seven rules of 0.9.16, and the text they produced, are unchanged.
#[tokio::test]
async fn the_seven_old_rules_behave_as_before() {
    run(r#"
        local rules = { name = "required|min:3|max:5", n = "number", i = "integer", c = "in:a,b", e = "email" }
        local ok = post({ name = " abc ", n = "1.5", i = "7", c = "a", e = "a@b.co" }, rules)
        assert(ok.errs == nil)
        local bad = post({ name = "ab", n = "x", i = "1.5", c = "z", e = "nope" }, rules)
        assert(bad.errs.name == "The name field must be at least 3 characters.", bad.errs.name)
        assert(bad.errs.n == "The n field must be a number.")
        assert(bad.errs.i == "The i field must be an integer.")
        assert(bad.errs.c == "The c field must be one of: a, b.")
        assert(bad.errs.e == "The e field must be a valid email address.")
        local miss = post({}, { name = "required" })
        assert(miss.errs.name == "The name field is required.")
        local long = post({ name = "abcdef" }, { name = "max:5" })
        assert(long.errs.name == "The name field must be at most 5 characters.")
        -- An optional empty field skips the other rules and is not returned.
        local empty = post({ name = "" }, { name = "min:3" })
        assert(empty.errs == nil and empty.data.name == "")
        -- Unknown rule names are ignored, as before.
        assert(post({ name = "x" }, { name = "string|required" }).errs == nil)
    "#)
    .await;
}

#[tokio::test]
async fn every_failure_reports_the_rule_that_failed() {
    run(r#"
        local r = post({ a = "", b = "x", c = "9", d = "q" },
            { a = "required", b = "integer", c = "max_value:5", d = "in:y,z" })
        assert(r.codes.a == "required" and r.codes.b == "integer")
        assert(r.codes.c == "max_value" and r.codes.d == "in")
        assert(r.errs.c == "The c field must be at most 5.", r.errs.c)
    "#)
    .await;
}

#[tokio::test]
async fn numeric_ranges_compare_the_number() {
    run(r#"
        local rules = { qty = "required|integer|min_value:1|max_value:10", p = "number|min_value:0.5" }
        assert(post({ qty = "5", p = "0.5" }, rules).errs == nil)
        assert(post({ qty = "0" }, rules).codes.qty == "min_value")
        assert(post({ qty = "11" }, rules).codes.qty == "max_value")
        assert(post({ qty = "100" }, { qty = "min_value:20" }).errs == nil, "100 is above 20 as a number")
        assert(post({ p = "0.1" }, rules).errs.p == "The p field must be at least 0.5.")
    "#)
    .await;
}

#[tokio::test]
async fn formats_and_pattern() {
    run(r#"
        local rules = { site = "url", id = "uuid", day = "date", at = "datetime", slug = "slug",
            tel = "phone", ok = "boolean", code = "pattern:[A-Z]{3}-\\d+" }
        local good = post({ site = "https://a.io", id = "123e4567-e89b-12d3-a456-426614174000",
            day = "2024-02-29", at = "2024-05-01T10:00:00Z", slug = "a-b", tel = "+5511912345678",
            ok = "true", code = "ABC-12" }, rules)
        assert(good.errs == nil, json.encode(good.errs))
        local bad = post({ site = "x", id = "1", day = "2023-02-29", at = "2024-05-01", slug = "A",
            tel = "1", ok = "maybe", code = "abc" }, rules)
        for _, f in ipairs({ "site", "id", "day", "at", "slug", "tel", "ok", "code" }) do
            assert(bad.errs[f] ~= nil, f .. " was accepted")
        end
        assert(bad.codes.site == "url" and bad.codes.id == "uuid" and bad.codes.code == "pattern")
        -- An escaped bar is a regex alternation, not a rule separator.
        local alt = { v = "pattern:red\\|green" }
        assert(post({ v = "green" }, alt).errs == nil and post({ v = "blue" }, alt).codes.v == "pattern")
    "#)
    .await;
}

#[tokio::test]
async fn rules_that_look_at_another_field() {
    run(r#"
        local rules = { pw = "required", pw2 = "same:pw", start = "date", stop = "after:start",
            kind = "in:a,b", other = "required_if:kind,b" }
        assert(post({ pw = "x", pw2 = "x", start = "2024-01-01", stop = "2024-01-02", kind = "a" }, rules).errs == nil)
        local r = post({ pw = "x", pw2 = "y", start = "2024-01-02", stop = "2024-01-02", kind = "b" }, rules)
        assert(r.codes.pw2 == "same" and r.codes.stop == "after" and r.codes.other == "required_if")
        assert(r.errs.other == "The other field is required when kind is b.", r.errs.other)
        assert(post({ kind = "a" }, { other = "required_if:kind,b" }).errs == nil)
        assert(post({ kind = "b", other = "v" }, { other = "required_if:kind,b" }).errs == nil)
    "#)
    .await;
}

#[tokio::test]
async fn messages_can_be_set_per_field() {
    run(r#"
        local r = post({ title = "a" }, { title = "min:3" }, { title = { min = "Title is too short (:min)" } })
        assert(r.errs.title == "Title is too short (3)", r.errs.title)
    "#)
    .await;
}

#[tokio::test]
async fn validated_values_follow_the_rules_that_imply_a_type() {
    run(r#"
        local r = post({ n = "42", f = "2.5", b = "true", s = "7", t = 9 },
            { n = "integer", f = "number", b = "boolean", s = "min:1", t = "" })
        assert(type(r.data.n) == "number" and r.data.n == 42)
        assert(type(r.data.f) == "number" and r.data.f == 2.5)
        assert(r.data.b == true)
        assert(type(r.data.s) == "string" and r.data.s == "7", "no typed rule: stays text")
        assert(type(r.data.t) == "string" and r.data.t == "9")
        assert(post({ b = "0" }, { b = "boolean" }).data.b == false)
        assert(post({ b = false }, { b = "boolean" }).data.b == false)
    "#)
    .await;
}

/// `NaN`, `inf` and `1e999` parse as numbers in Rust but are never a valid form value.
#[tokio::test]
async fn non_finite_numbers_are_refused() {
    run(r#"
        local rules = { n = "number", m = "number|max_value:100", k = "min_value:1" }
        for _, bad in ipairs({ "NaN", "inf", "-inf", "infinity", "1e999" }) do
            local r = post({ n = bad, m = bad, k = bad }, rules)
            assert(r.errs and r.errs.n and r.errs.m and r.errs.k, bad)
        end
        assert(post({ n = "1e3", m = "99.5", k = "2" }, rules).errs == nil)
    "#)
    .await;
}
