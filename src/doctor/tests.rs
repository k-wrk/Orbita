use super::*;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ob-doctor-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn find<'a>(checks: &'a [Check], name: &str) -> &'a Check {
    checks
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("no check '{name}' in {checks:#?}"))
}

#[test]
fn the_queue_check_probes_the_broker_and_names_what_is_missing() {
    let mut cfg = AppConfig::default();
    let mut out = Vec::new();
    check_queue(&cfg, &mut out);
    assert!(out.is_empty(), "the database driver adds nothing: {out:?}");

    cfg.queue.driver = "rabbitmq".into();
    cfg.queue.amqp_url = "amqp://u:secret@127.0.0.1:1/".into(); // nothing listens on port 1
    check_queue(&cfg, &mut out);
    let broker = out
        .iter()
        .find(|c| c.status == Status::Fail)
        .expect("unreachable broker fails");
    assert!(!broker.message.contains("secret"), "{}", broker.message);
    assert!(
        out.iter().any(|c| c.message.contains("[queue] store")),
        "{out:?}"
    );

    let mut out = Vec::new();
    cfg.queue.driver = "mybus".into();
    check_queue(&cfg, &mut out);
    assert!(out[0].message.contains("driver_module"), "{out:?}");
}

#[test]
fn host_port_drops_credentials_and_defaults_the_port() {
    assert_eq!(
        host_port("postgres://u:secret@db.internal:6432/app", 5432),
        Some(("db.internal".into(), 6432))
    );
    assert_eq!(
        host_port("mysql://root@localhost/app?ssl=1", 3306),
        Some(("localhost".into(), 3306))
    );
    assert_eq!(
        host_port("redis://127.0.0.1:6379/0", 6379),
        Some(("127.0.0.1".into(), 6379))
    );
    assert_eq!(host_port("postgres://u:p@h:notaport/x", 5432), None);
    assert_eq!(host_port("not a url", 1), None);
    assert!(!format!("{:?}", host_port("postgres://u:secret@h/x", 1)).contains("secret"));
}

#[test]
fn backend_is_detected_from_the_url() {
    assert_eq!(backend("postgresql://x"), Backend::Postgres);
    assert_eq!(backend("MYSQL://x"), Backend::Mysql);
    assert_eq!(backend("storage/app.db"), Backend::Sqlite);
}

#[test]
fn exit_status_follows_failures_and_strict_warnings() {
    let ok = vec![Check::ok("a", "")];
    let warn = vec![Check::ok("a", ""), Check::warn("b", "")];
    let fail = vec![Check::fail("c", "")];
    assert!(!exit_failed(&ok, true));
    assert!(!exit_failed(&warn, false));
    assert!(exit_failed(&warn, true));
    assert!(exit_failed(&fail, false));
}

#[test]
fn a_directory_without_ob_toml_fails() {
    let d = tmp("empty");
    let checks = run_checks(&d);
    assert_eq!(find(&checks, "ob.toml").status, Status::Fail);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_broken_config_file_is_reported_not_ignored() {
    let d = tmp("badcfg");
    std::fs::write(d.join("config.toml"), "[server\nport = 1").unwrap();
    let c = check_config_files(&d);
    assert_eq!(c[0].status, Status::Fail);
    assert!(c[0].message.contains("config.toml"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn production_requires_a_long_secret() {
    let mut cfg = AppConfig::default();
    cfg.app.env = "production".into();
    cfg.app.secret = "short".into();
    let c = check_production(&cfg, true);
    assert_eq!(find(&c, "production secret").status, Status::Fail);
    cfg.app.secret = "x".repeat(40);
    let c = check_production(&cfg, true);
    assert_eq!(find(&c, "production secret").status, Status::Ok);
    assert!(
        c.iter()
            .any(|c| c.name == "production url" && c.status == Status::Warn)
    );
    cfg.app.env = "development".into();
    assert!(
        check_production(&cfg, true)
            .iter()
            .all(|c| c.status == Status::Ok)
    );
}

#[test]
fn lockfile_drift_is_a_warning() {
    let d = tmp("lock");
    std::fs::write(
        d.join("ob.toml"),
        "[package]\nname = \"x\"\nversion = \"0.1.0\"\n\n[dependencies]\njson = \"acme/json@v1\"\n",
    )
    .unwrap();
    let c = check_lockfile(&d);
    assert_eq!(c[0].status, Status::Warn);
    assert!(c[0].message.contains("not locked"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn unreachable_database_fails() {
    let d = tmp("db");
    let mut cfg = AppConfig::default();
    // Port 1 on localhost: nothing listens there.
    cfg.database.path = "postgres://u:pw@127.0.0.1:1/app".into();
    let mut out = Vec::new();
    assert!(!check_database(&d, &cfg, &mut out));
    assert_eq!(out[0].status, Status::Fail);
    assert!(
        !out[0].message.contains("pw"),
        "credentials leaked: {}",
        out[0].message
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_secret_already_tracked_by_git_is_flagged_even_when_ignored() {
    let d = tmp("tracked");
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(&d)
            .args(args)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    };
    if !git(&["init", "-q"]) {
        let _ = std::fs::remove_dir_all(&d);
        return; // no git here: nothing to check
    }
    std::fs::write(d.join(".gitignore"), ".env\n").unwrap();
    std::fs::write(d.join(".env"), "A=1\n").unwrap();
    assert_eq!(
        check_gitignore(&d)[0].status,
        Status::Ok,
        "ignored and not tracked"
    );
    assert!(git(&["add", "-f", ".env"]));
    let c = &check_gitignore(&d)[0];
    assert_eq!(c.status, Status::Warn);
    assert!(
        c.message.contains(".env") && c.message.contains("tracked by git"),
        "{}",
        c.message
    );
    assert!(git(&["rm", "-q", "--cached", ".env"]));
    assert_eq!(check_gitignore(&d)[0].status, Status::Ok, "untracked again");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn an_unignored_secret_file_is_flagged() {
    let d = tmp("git");
    std::fs::write(d.join(".gitignore"), "target\n").unwrap();
    std::fs::write(d.join(".env"), "A=1\n").unwrap();
    assert_eq!(check_gitignore(&d)[0].status, Status::Warn);
    std::fs::write(d.join(".gitignore"), "target\n.env\n").unwrap();
    assert_eq!(check_gitignore(&d)[0].status, Status::Ok);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn report_lists_every_check_and_a_summary() {
    let r = format_report(&[Check::ok("a", "fine"), Check::fail("bb", "broken")]);
    assert!(r.contains("[ok  ] a ") && r.contains("[FAIL] bb"));
    assert!(r.contains("2 check(s): 1 failed, 0 warning(s)."));
}

#[test]
fn the_report_is_the_same_text_with_colour_on_or_off() {
    use crate::style::Style;
    let checks = [
        Check::ok("a", "fine"),
        Check::warn("bb", "careful"),
        Check::fail("ccc", "broken"),
    ];
    let plain = format_report_with(&checks, &Style::plain());
    assert_eq!(
        plain,
        "[ok  ] a    fine\n[warn] bb   careful\n[FAIL] ccc  broken\n\n3 check(s): 1 failed, 1 warning(s).\n"
    );
    let coloured = format_report_with(&checks, &Style::colored());
    assert!(coloured.contains("\x1b[") && !plain.contains('\x1b'));
    // Removing the escape codes gives exactly the plain report: colour never moves a column.
    let mut stripped = String::new();
    let mut chars = coloured.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for n in chars.by_ref() {
                if n == 'm' {
                    break;
                }
            }
        } else {
            stripped.push(c);
        }
    }
    assert_eq!(stripped, plain);
}

#[test]
fn a_secret_file_in_an_agent_project_needs_an_ignore_file() {
    let d = std::env::temp_dir().join(format!("ob-agent-ignore-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    assert!(
        check_agent_ignore(&d).is_empty(),
        "no AGENTS.md: nothing to say"
    );
    std::fs::write(d.join("AGENTS.md"), "x").unwrap();
    assert!(check_agent_ignore(&d).is_empty(), "no secret file");
    std::fs::write(d.join(".env"), "A=1").unwrap();
    assert_eq!(check_agent_ignore(&d)[0].status, Status::Warn);
    std::fs::write(d.join(".geminiignore"), "storage/\n.env\n").unwrap();
    assert_eq!(check_agent_ignore(&d)[0].status, Status::Ok);
    let _ = std::fs::remove_dir_all(&d);
}
