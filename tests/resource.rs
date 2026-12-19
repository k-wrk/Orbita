//! `ob g resource`, `ob resource diff` and `ob resource apply`, end to end.

use std::path::PathBuf;
use std::process::Command;

struct Project {
    dir: PathBuf,
}

impl Project {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ob-resource-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = Project { dir };
        p.run(&["init", "--api"], &[]);
        p
    }

    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> (bool, String) {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ob"));
        c.args(args)
            .current_dir(&self.dir)
            .env("NO_COLOR", "1")
            // The commands that change a database ask first; a test run has no terminal and no one to ask.
            .env("CI", "1");
        for (k, v) in env {
            c.env(k, v);
        }
        let out = c.output().expect("failed to run ob");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.success(), text)
    }

    fn ok(&self, args: &[&str]) -> String {
        let (ok, text) = self.run(args, &[]);
        assert!(ok, "`ob {}` failed:\n{text}", args.join(" "));
        text
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.dir.join(rel)).unwrap_or_else(|_| panic!("{rel} is missing"))
    }

    /// Registers the routes of a resource in the scaffold's `src/app.tyl`.
    fn register(&self, name: &str) {
        let app = self.read("src/app.tyl");
        let app = app.replace(
            "    register_items(app)",
            &format!("    register_items(app)\n    require(\"./apps/{name}/routes\")(app)"),
        );
        std::fs::write(self.dir.join("src/app.tyl"), app).unwrap();
    }
}

#[test]
fn a_new_resource_gets_a_model_routes_a_migration_and_passing_tests() {
    let p = Project::new("new");
    let out = p.ok(&[
        "g",
        "resource",
        "post",
        "title:string:required:unique",
        "views:integer",
    ]);
    // The path is printed with the separator of the platform.
    assert!(
        out.contains("migrations/") || out.contains("migrations\\"),
        "{out}"
    );
    for f in [
        "resources/post.toml",
        "resources/.applied/post.toml",
        "src/apps/post/model.generated.tyl",
        "src/apps/post/routes.generated.tyl",
        "src/apps/post/resource.generated.tyl",
        "src/apps/post/model.tyl",
        "src/apps/post/routes.tyl",
        "src/apps/post/post_test.tyl",
    ] {
        assert!(p.dir.join(f).is_file(), "{f} was not written");
    }
    assert!(
        p.read("src/apps/post/routes.generated.tyl")
            .contains("GENERATED")
    );
    p.register("post");
    p.ok(&["db", "migrate"]);
    let tests = p.ok(&["test"]);
    assert!(tests.contains("0 failed"), "{tests}");
    assert!(tests.contains("Post resource"), "{tests}");
}

#[test]
fn diff_shows_the_changes_and_apply_keeps_what_the_project_wrote() {
    let p = Project::new("diff");
    p.ok(&["g", "resource", "post", "title:string:required"]);
    // Nothing changed yet.
    assert!(p.ok(&["resource", "diff"]).contains("up to date"));

    // The project's own code, and an edit of the resource.
    let mine = format!("{}\n-- mine\n", p.read("src/apps/post/routes.tyl"));
    std::fs::write(p.dir.join("src/apps/post/routes.tyl"), &mine).unwrap();
    let resource = p.read("resources/post.toml")
        + "\n[[fields]]\nname = \"stock\"\ntype = \"integer\"\ndefault = 0\n\n[[fields]]\nname = \"sku\"\ntype = \"string\"\nunique = true\n";
    std::fs::write(p.dir.join("resources/post.toml"), resource).unwrap();

    let diff = p.ok(&["resource", "diff", "post"]);
    assert!(diff.contains("+ field stock (integer)"), "{diff}");
    assert!(
        diff.contains("ALTER TABLE posts ADD COLUMN stock INTEGER DEFAULT 0"),
        "{diff}"
    );
    assert!(
        diff.contains("posts.sku was not added: it is UNIQUE"),
        "{diff}"
    );
    // A diff writes nothing.
    assert!(
        !p.read("src/apps/post/routes.generated.tyl")
            .contains("stock")
    );

    let applied = p.ok(&["resource", "apply", "post"]);
    assert!(applied.contains("alter_posts"), "{applied}");
    assert!(
        p.read("src/apps/post/routes.generated.tyl")
            .contains("stock")
    );
    assert_eq!(
        p.read("src/apps/post/routes.tyl"),
        mine,
        "routes.tyl is the project's"
    );
    let migration = std::fs::read_dir(p.dir.join("migrations"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|f| f.to_string_lossy().contains("alter_posts"))
        .expect("the alter migration");
    let sql = std::fs::read_to_string(migration).unwrap();
    assert!(
        sql.contains("ADD COLUMN stock") && sql.contains("DROP COLUMN stock"),
        "{sql}"
    );

    // Applied: nothing left to do.
    assert!(p.ok(&["resource", "diff"]).contains("up to date"));
}

#[test]
fn apply_writes_a_generated_file_again_when_it_differs_and_clears_text_with_an_empty_string() {
    let p = Project::new("regen");
    p.ok(&[
        "g",
        "resource",
        "post",
        "title:string:required",
        "note:string",
    ]);
    // A hand edit of a generated file is undone, even though the resource did not change.
    let routes = p.dir.join("src/apps/post/routes.generated.tyl");
    let original = std::fs::read_to_string(&routes).unwrap();
    std::fs::write(&routes, "-- tampered\n").unwrap();
    let out = p.ok(&["resource", "apply", "post"]);
    assert!(out.contains("routes.generated.tyl"), "{out}");
    assert_eq!(std::fs::read_to_string(&routes).unwrap(), original);
    // An optional text field is cleared by sending an empty string; a required one never is.
    assert!(original.contains("if body.note == \"\" then"), "{original}");
    assert!(!original.contains("body.title"), "{original}");
    assert!(p.ok(&["resource", "apply", "post"]).contains("up to date"));
}

#[test]
fn a_bad_resource_file_is_refused_with_the_reason() {
    let p = Project::new("bad");
    std::fs::create_dir_all(p.dir.join("resources")).unwrap();
    let cases = [
        (
            "[[fields]]\nname = \"id\"\ntype = \"integer\"\n",
            "reserved",
        ),
        (
            "[[fields]]\nname = \"a\"\ntype = \"string\"\nmin_length = 9\nmax_length = 3\n",
            "above max_length",
        ),
        (
            "[[fields]]\nname = \"a\"\ntype = \"integer\"\none_of = [\"x\"]\n",
            "apply to string fields",
        ),
        (
            "[[fields]]\nname = \"a\"\ntype = \"integer\"\ndefault = \"x\"\n",
            "default does not match",
        ),
        (
            "[[fields]]\nname = \"a\"\ntype = \"string\"\n[admin]\nlist = [\"nope\"]\n",
            "not a field",
        ),
        (
            "store = \"redis\"\n[[fields]]\nname = \"a\"\ntype = \"string\"\n",
            "unknown variant",
        ),
        (
            "colour = 1\n[[fields]]\nname = \"a\"\ntype = \"string\"\n",
            "unknown field",
        ),
        ("", "at least one"),
    ];
    for (i, (toml, why)) in cases.iter().enumerate() {
        std::fs::write(p.dir.join("resources/bad.toml"), toml).unwrap();
        let (ok, text) = p.run(&["resource", "apply", "bad"], &[]);
        assert!(!ok, "case {i} was accepted:\n{text}");
        assert!(text.contains(why), "case {i}: expected '{why}' in:\n{text}");
    }
    assert!(
        !p.dir.join("src/apps/bad").exists(),
        "nothing is written for a bad file"
    );
}

#[test]
fn the_store_and_the_table_cannot_change_once_applied() {
    let p = Project::new("frozen");
    p.ok(&["g", "resource", "post", "title:string"]);
    let original = p.read("resources/post.toml");
    std::fs::write(
        p.dir.join("resources/post.toml"),
        original.replace("store = \"sql\"", "store = \"mongo\""),
    )
    .unwrap();
    let (ok, text) = p.run(&["resource", "apply", "post"], &[]);
    assert!(!ok && text.contains("store cannot change"), "{text}");
    std::fs::write(
        p.dir.join("resources/post.toml"),
        format!("table = \"articles\"\n{original}"),
    )
    .unwrap();
    let (ok, text) = p.run(&["resource", "apply", "post"], &[]);
    assert!(!ok && text.contains("table cannot change"), "{text}");
}

#[test]
fn hidden_fields_are_never_returned_and_unique_ones_answer_409() {
    let p = Project::new("hidden");
    p.ok(&[
        "g",
        "resource",
        "member",
        "email:string:required:unique",
        "secret:string",
    ]);
    let toml = p.read("resources/member.toml").replace(
        "name = \"secret\"\ntype = \"string\"",
        "name = \"secret\"\ntype = \"string\"\nhidden = true",
    );
    std::fs::write(p.dir.join("resources/member.toml"), toml).unwrap();
    p.ok(&["resource", "apply", "member"]);
    p.register("member");
    let test = "local json = require(\"ob:json\")\nlocal router = require(\"ob:router\")\ndescribe(\"extra\", function()\n    test(\"hidden and unique\", function()\n        local app = router.new()\n        require(\"./routes\")(app)\n        local function post(email)\n            return app:handle({ method = \"POST\", path = \"/api/v1/members\", headers = { [\"content-type\"] = \"application/json\" }, body = json.encode({ email = email, secret = \"s3\" }) })\n        end\n        local first = post(\"a@example.com\")\n        expect(first.status).to_be(201)\n        expect(json.decode(first.body).member.secret).to_be(nil)\n        expect(post(\"a@example.com\").status).to_be(409)\n    end)\nend)\n";
    std::fs::write(p.dir.join("src/apps/member/extra_test.tyl"), test).unwrap();
    p.ok(&["db", "migrate"]);
    let tests = p.ok(&["test"]);
    assert!(tests.contains("0 failed"), "{tests}");
}

/// The same flow on a real MongoDB, when `ORBITA_TEST_MONGO_URL` names one.
#[test]
fn a_mongo_resource_passes_its_generated_tests() {
    let Ok(url) = std::env::var("ORBITA_TEST_MONGO_URL") else {
        return;
    };
    // A database of its own per run: the generated tests create a record with a fixed unique title, and a
    // server that keeps its data between runs would answer 409 the second time.
    let url = format!("{url}_{}", std::process::id());
    let p = Project::new("mongo");
    let out = p.ok(&[
        "g",
        "resource",
        "note",
        "title:string:required:unique",
        "stars:integer",
        "--store",
        "mongo",
    ]);
    assert!(
        !out.contains("migrations/"),
        "a mongo resource has no SQL migration:\n{out}"
    );
    assert!(
        p.read("src/apps/note/model.generated.tyl")
            .contains("create_index")
    );
    p.register("note");
    let twice = "local json = require(\"ob:json\")\nlocal router = require(\"ob:router\")\ndescribe(\"extra\", function()\n    test(\"a duplicate is a 409\", function()\n        local app = router.new()\n        require(\"./routes\")(app)\n        local title = \"dup-\" .. tostring(os.time()) .. tostring(math.random(1, 1000000))\n        local function post()\n            return app:handle({ method = \"POST\", path = \"/api/v1/notes\", headers = { [\"content-type\"] = \"application/json\" }, body = json.encode({ title = title }) })\n        end\n        expect(post().status).to_be(201)\n        expect(post().status).to_be(409)\n    end)\nend)\n";
    std::fs::write(p.dir.join("src/apps/note/extra_test.tyl"), twice).unwrap();
    let (ok, text) = p.run(&["test", "src/apps/note"], &[("MONGODB_URL", &url)]);
    assert!(ok && text.contains("0 failed"), "{text}");
}

#[test]
fn ob_tasks_lists_the_scripts_of_the_manifest() {
    let p = Project::new("tasks");
    let text = p.ok(&["tasks"]);
    assert!(text.contains("ob run <name>"), "{text}");
    assert!(
        text.contains("dev") && text.contains("ob run --watch src/main.tyl"),
        "{text}"
    );
    assert!(text.contains("test") && text.contains("ob test"), "{text}");
    let json = p.ok(&["tasks", "--json"]);
    let scripts: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
    assert_eq!(scripts["test"], "ob test");
}

/// `ob tasks`, run by hand with the color switches the tests normally turn off.
fn tasks_output(p: &Project, env: &[(&str, &str)]) -> String {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ob"));
    c.arg("tasks")
        .current_dir(&p.dir)
        .env_remove("NO_COLOR")
        .env_remove("CLICOLOR_FORCE")
        .env_remove("FORCE_COLOR")
        .env_remove("CLICOLOR");
    for (k, v) in env {
        c.env(k, v);
    }
    String::from_utf8_lossy(&c.output().expect("failed to run ob").stdout).into_owned()
}

#[test]
fn colors_follow_the_terminal_and_the_usual_switches() {
    let p = Project::new("colors");
    // Piped (as here): plain text, so `ob tasks | grep` and CI logs have no escape codes.
    assert!(!tasks_output(&p, &[]).contains('\x1b'));
    // CLICOLOR_FORCE / FORCE_COLOR paint a pipe; NO_COLOR beats them; CLICOLOR=0 does not paint.
    assert!(tasks_output(&p, &[("CLICOLOR_FORCE", "1")]).contains("\x1b[1;36m"));
    assert!(tasks_output(&p, &[("FORCE_COLOR", "1")]).contains('\x1b'));
    assert!(!tasks_output(&p, &[("CLICOLOR_FORCE", "1"), ("NO_COLOR", "1")]).contains('\x1b'));
    assert!(!tasks_output(&p, &[("CLICOLOR_FORCE", "0")]).contains('\x1b'));
}

#[test]
fn references_scope_timestamps_enums_and_registration() {
    let dir = std::env::temp_dir().join(format!("ob-resource-{}-web", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let p = Project { dir };
    p.ok(&["init", "--web"]);
    // The web scaffold ships a test that passes.
    assert!(p.ok(&["test"]).contains("4 passed"));
    assert!(
        p.read("src/apps/home/routes/_404.html")
            .contains("lang=\"en\"")
    );

    p.ok(&["g", "resource", "project", "name:string:required"]);
    let out = p.ok(&[
        "g",
        "resource",
        "task",
        "title:string:required",
        "project_id:integer:required:ref=projects",
        "status:string:in=todo,doing,done:default=todo",
        "owner_id:integer",
    ]);
    assert!(
        out.contains("registered the routes in src/app.tyl"),
        "{out}"
    );
    // The app is built in src/app.tyl (create_app), so the line goes there, before `return app`;
    // main.tyl only serves it and is left alone.
    let app = p.read("src/app.tyl");
    assert!(
        app.contains("require(\"./apps/task/routes\")(app)")
            && app.find("apps/task/routes") < app.rfind("return app"),
        "{app}"
    );
    assert!(!p.read("src/main.tyl").contains("apps/task/routes"));

    let sql = p.read("migrations/002_create_tasks.sql");
    assert!(
        sql.contains("project_id INTEGER NOT NULL REFERENCES projects(id)"),
        "{sql}"
    );
    assert!(
        sql.contains("CREATE INDEX IF NOT EXISTS idx_tasks_project_id"),
        "{sql}"
    );
    assert!(sql.contains("updated_at TEXT"), "{sql}");
    let model = p.read("src/apps/task/model.generated.tyl");
    assert!(
        model.contains(":references(\"projects\", \"id\")"),
        "{model}"
    );
    assert!(
        p.read("src/apps/task/routes.generated.tyl")
            .contains("in:todo,doing,done")
    );

    // Turning the scope on later: the routes demand a session and the test starter is not lost.
    let toml = p.read("resources/task.toml").replace(
        "timestamps = true",
        "timestamps = true\nscope = \"owner_id\"",
    );
    std::fs::write(p.dir.join("resources/task.toml"), toml).unwrap();
    let out = p.ok(&["resource", "apply", "task"]);
    assert!(out.contains("scope -> owner_id"), "{out}");
    let routes = p.read("src/apps/task/routes.generated.tyl");
    assert!(
        routes.contains("ctx.user") && routes.contains("owner_id = uid"),
        "{routes}"
    );
    std::fs::remove_file(p.dir.join("src/apps/task/task_test.tyl")).unwrap();
    p.ok(&["resource", "apply", "task"]);
    p.ok(&["db", "migrate"]);
    let tests = p.ok(&["test"]);
    assert!(tests.contains("of another user is a 404"), "{tests}");
    assert!(!tests.contains("FAIL"), "{tests}");
}

#[test]
fn an_expires_in_field_defaults_to_later_and_expired_rows_are_pruned() {
    let p = Project::new("expires");
    std::fs::create_dir_all(p.dir.join("resources")).unwrap();
    std::fs::write(
        p.dir.join("resources/invite.toml"),
        r#"[[fields]]
name = "email"
type = "string"
required = true

[[fields]]
name = "expires_at"
type = "datetime"
required = true
expires_in = "2h"
"#,
    )
    .unwrap();
    p.ok(&["resource", "apply", "invite"]);
    let routes = p.read("src/apps/invite/routes.generated.tyl");
    // Not demanded on create, and filled in with now + 2 hours.
    assert!(
        routes.contains("expires_at = data.expires_at or later(7200)"),
        "{routes}"
    );
    assert!(!routes.contains("expires_at = \"required"), "{routes}");
    let model = p.read("src/apps/invite/model.generated.tyl");
    assert!(
        model.contains("expired = function()") && model.contains("prune_expired = function()"),
        "{model}"
    );
    p.ok(&["db", "migrate"]);

    // Two rows: one already expired, one valid (written through the model, like an app would).
    std::fs::write(
        p.dir.join("seed_rows.tyl"),
        r#"local Invite = require("@src/apps/invite/model")
Invite:create({ email = "old@x.com", expires_at = "2000-01-01 00:00:00" })
Invite:create({ email = "new@x.com", expires_at = "2999-01-01 00:00:00" })
"#,
    )
    .unwrap();
    p.ok(&["run", "-A", "seed_rows.tyl"]);

    let dry = p.ok(&["db", "prune", "--dry-run"]);
    assert!(dry.contains("invite: 1 expired row(s)"), "{dry}");
    let done = p.ok(&["db", "prune"]);
    assert!(done.contains("invite: 1 expired row(s) removed"), "{done}");
    assert!(
        p.ok(&["db", "prune", "--dry-run"])
            .contains("invite: 0 expired")
    );
}

#[test]
fn expires_in_is_checked() {
    let p = Project::new("expires-bad");
    std::fs::create_dir_all(p.dir.join("resources")).unwrap();
    let check = |field: &str, needle: &str| {
        std::fs::write(
            p.dir.join("resources/invite.toml"),
            format!("[[fields]]\nname = \"email\"\ntype = \"string\"\n\n[[fields]]\nname = \"expires_at\"\n{field}\n"),
        )
        .unwrap();
        let (ok, text) = p.run(&["resource", "diff", "invite"], &[]);
        assert!(!ok && text.contains(needle), "{needle}: {text}");
    };
    check(
        "type = \"string\"\nexpires_in = \"1h\"",
        "applies to datetime fields",
    );
    check(
        "type = \"datetime\"\nexpires_in = \"soon\"",
        "is not a duration",
    );
    check(
        "type = \"datetime\"\nexpires_in = \"0h\"",
        "is not a duration",
    );
    check(
        "type = \"datetime\"\nexpires_in = \"1h\"\ndefault = \"2030-01-01\"",
        "not both",
    );
}

#[test]
fn membership_gives_a_role_per_parent_and_hides_other_rows() {
    let p = Project::new("membership");
    std::fs::create_dir_all(p.dir.join("resources")).unwrap();
    std::fs::write(
        p.dir.join("resources/job.toml"),
        r#"[membership]
parent = "team_id"
table = "team_members"
roles = { read = ["viewer", "editor", "owner"], write = ["editor", "owner"], delete = ["owner"] }

[[fields]]
name = "team_id"
type = "integer"
required = true

[[fields]]
name = "title"
type = "string"
required = true
"#,
    )
    .unwrap();
    p.ok(&["resource", "apply", "job"]);
    let routes = p.read("src/apps/job/routes.generated.tyl");
    assert!(
        routes.contains("where_in(\"team_id\", readable_parents(ctx))"),
        "{routes}"
    );
    assert!(routes.contains("ROLES.delete[role]"), "{routes}");
    // The parent cannot be changed by an update.
    let update = routes.split("app:put").nth(1).unwrap();
    assert!(!update.contains("team_id"), "{update}");
    p.ok(&["db", "migrate"]);
    let tests = p.ok(&["test", "src/apps/job"]);
    assert!(tests.contains("11 passed, 0 failed"), "{tests}");
    assert!(tests.contains("a role that only reads"), "{tests}");
}

#[test]
fn a_nested_membership_takes_the_role_from_the_parent_of_the_parent() {
    let p = Project::new("membership-via");
    std::fs::create_dir_all(p.dir.join("resources")).unwrap();
    std::fs::write(
        p.dir.join("resources/step.toml"),
        r#"[membership]
parent = "job_id"
table = "team_members"
roles = { read = ["viewer", "editor", "owner"], write = ["editor", "owner"], delete = ["owner"] }

[membership.via]
table = "jobs"
parent = "team_id"

[[fields]]
name = "job_id"
type = "integer"
required = true

[[fields]]
name = "title"
type = "string"
required = true
"#,
    )
    .unwrap();
    p.ok(&["resource", "apply", "step"]);
    let routes = p.read("src/apps/step/routes.generated.tyl");
    // A step is found through its job, and the role is the one held in the job's team.
    assert!(
        routes.contains("SELECT team_id FROM jobs WHERE id = ?"),
        "{routes}"
    );
    assert!(
        routes.contains("JOIN team_members m ON m.team_id = x.team_id"),
        "{routes}"
    );
    assert!(
        routes.contains("where_in(\"job_id\", readable_parents(ctx))"),
        "{routes}"
    );
    p.ok(&["db", "migrate"]);
    let tests = p.ok(&["test", "src/apps/step"]);
    assert!(tests.contains("11 passed, 0 failed"), "{tests}");
    assert!(tests.contains("a role that only reads"), "{tests}");
}

#[test]
fn membership_is_checked() {
    let p = Project::new("membership-bad");
    std::fs::create_dir_all(p.dir.join("resources")).unwrap();
    let check = |head: &str, needle: &str| {
        std::fs::write(
            p.dir.join("resources/job.toml"),
            format!("{head}\n[[fields]]\nname = \"team_id\"\ntype = \"integer\"\nrequired = true\n\n[[fields]]\nname = \"owner_id\"\ntype = \"integer\"\n"),
        )
        .unwrap();
        let (ok, text) = p.run(&["resource", "diff", "job"], &[]);
        assert!(!ok && text.contains(needle), "{needle}: {text}");
    };
    let roles = "roles = { read = [\"a\"], write = [], delete = [] }";
    check(
        &format!(
            "scope = \"owner_id\"\n[membership]\nparent = \"team_id\"\ntable = \"m\"\n{roles}"
        ),
        "not both",
    );
    check(
        &format!("[membership]\nparent = \"nope\"\ntable = \"m\"\n{roles}"),
        "is not a field",
    );
    check(
        &format!("[membership]\nparent = \"owner_id\"\ntable = \"m\"\n{roles}"),
        "required integer field",
    );
    check(
        "[membership]\nparent = \"team_id\"\ntable = \"m\"\nroles = { read = [], write = [], delete = [] }",
        "at least one role",
    );
}

#[test]
fn the_new_validation_options_generate_routes_that_pass_and_refuse() {
    let p = Project::new("rules");
    std::fs::create_dir_all(p.dir.join("resources")).unwrap();
    std::fs::write(
        p.dir.join("resources/event.toml"),
        r#"[[fields]]
name = "title"
type = "string"
required = true
min_length = 3

[[fields]]
name = "seats"
type = "integer"
required = true
min_value = 1
max_value = 500

[[fields]]
name = "site"
type = "string"
format = "url"

[[fields]]
name = "slug"
type = "string"
format = "slug"
unique = true

[[fields]]
name = "code"
type = "string"
pattern = "[A-Z]{3}-[0-9]+"
example = "ABC-1"
messages = { pattern = "Use the form ABC-123" }

[[fields]]
name = "starts"
type = "string"
format = "date"

[[fields]]
name = "ends"
type = "string"
format = "date"
after = "starts"

[[fields]]
name = "open"
type = "boolean"
"#,
    )
    .unwrap();
    p.ok(&["resource", "apply", "event"]);
    p.register("event");
    p.ok(&["db", "migrate"]);
    let tests = p.ok(&["test"]);
    assert!(tests.contains("0 failed"), "{tests}");

    // A request that breaks several rules is a 422 with one message and one code per field.
    std::fs::write(
        p.dir.join("src/apps/event/rules_test.tyl"),
        r#"local json = require("ob:json")
local router = require("ob:router")

describe("event rules", function()
    test("reports the rule that failed", function()
        local app = router.new()
        require("./routes")(app)
        local res = app:handle({ method = "POST", path = "/api/v1/events", query = {},
            headers = { ["content-type"] = "application/json" },
            body = json.encode({ title = "ok", seats = 0, site = "x", slug = "Bad Slug",
                code = "abc", starts = "2026-05-02", ends = "2026-05-01" }) })
        expect(res.status).to_be(422)
        local body = json.decode(res.body)
        expect(body.codes.title).to_be("min")
        expect(body.codes.seats).to_be("min_value")
        expect(body.codes.site).to_be("url")
        expect(body.codes.slug).to_be("slug")
        expect(body.codes.code).to_be("pattern")
        expect(body.errors.code).to_be("Use the form ABC-123")
        expect(body.codes.ends).to_be("after")
    end)

    test("a valid event keeps its numbers and booleans typed", function()
        local app = router.new()
        require("./routes")(app)
        local res = app:handle({ method = "POST", path = "/api/v1/events", query = {},
            headers = { ["content-type"] = "application/json" },
            body = json.encode({ title = "Launch", seats = "40", slug = "launch", open = "true",
                code = "ABC-12", starts = "2026-05-01", ends = "2026-05-02" }) })
        expect(res.status).to_be(201)
        local event = json.decode(res.body).event
        expect(event.seats).to_be(40)
        -- SQLite stores a boolean as 0 or 1.
        expect(event.open == true or event.open == 1).to_be(true)
    end)
end)
"#,
    )
    .unwrap();
    let again = p.ok(&["test"]);
    assert!(again.contains("0 failed"), "{again}");
    assert!(again.contains("reports the rule that failed"), "{again}");
}
