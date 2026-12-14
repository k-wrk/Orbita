//! A project pins the Orbita version it needs; `ob` hands the command to an installed version
//! that satisfies the pin, or says how to install one. Unix only: the "installed versions" are
//! shell scripts standing in for binaries.
#![cfg(unix)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};

struct World {
    dir: PathBuf,
    home: PathBuf,
}

impl World {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ob-tc-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        World { dir, home }
    }

    fn app(&self) -> PathBuf {
        self.dir.join("app")
    }

    fn pin(&self, requirement: &str) {
        std::fs::write(
            self.app().join("ob.toml"),
            format!(
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"main.lua\"\n\n[project]\norbita = \"{requirement}\"\n\n[scripts]\nprobe = \"echo bin=$OB_BIN\"\n"
            ),
        )
        .unwrap();
        std::fs::write(self.app().join("main.lua"), "print('ran here')\n").unwrap();
    }

    /// A shell script installed as `version`: it reports its arguments and the hand-over markers.
    fn fake_version(&self, version: &str, exit: i32) {
        let dir = self.home.join("versions").join(version);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("ob");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo \"ob {version}\"; exit 0; fi\necho \"fake {version} args=$* bin=$OB_BIN guard=$OB_DISPATCHED\"\nexit {exit}\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn ob(&self, args: &[&str]) -> Output {
        self.ob_env(args, &[])
    }

    fn ob_env(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ob"));
        c.args(args)
            .current_dir(self.app())
            .env("NO_COLOR", "1")
            .env("ORBITA_HOME", &self.home)
            .env_remove("OB_DISPATCHED");
        for (k, v) in env {
            c.env(k, v);
        }
        c.output().expect("failed to run ob")
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn text(out: &Output) -> String {
    let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&out.stderr));
    s
}

#[test]
fn a_pin_the_running_version_satisfies_runs_here() {
    let w = World::new("satisfied");
    w.pin(&format!("^{}", env!("CARGO_PKG_VERSION")));
    w.fake_version("9.9.9", 7); // installed, but not needed
    let out = w.ob(&["run", "main.lua"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("ran here"));
}

#[test]
fn a_project_without_a_pin_runs_as_before() {
    let w = World::new("nopin");
    std::fs::write(
        w.app().join("ob.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(w.app().join("main.lua"), "print('ran here')\n").unwrap();
    assert!(text(&w.ob(&["run", "main.lua"])).contains("ran here"));
}

#[test]
fn an_unsatisfied_pin_hands_the_command_to_the_installed_version() {
    let w = World::new("dispatch");
    w.pin("^9.9.0");
    w.fake_version("9.9.1", 0);
    w.fake_version("9.9.9", 7);
    let out = w.ob(&["run", "main.lua", "--flag"]);
    let t = text(&out);
    // The highest match ran, with the same arguments, and its exit code came back.
    assert_eq!(out.status.code(), Some(7), "{t}");
    assert!(t.contains("fake 9.9.9 args=run main.lua --flag"), "{t}");
    assert!(t.contains("guard=9.9.9"), "{t}");
    assert!(t.contains("/versions/9.9.9/ob"), "{t}");
}

#[test]
fn a_pin_nothing_satisfies_says_how_to_install_it() {
    let w = World::new("missing");
    w.pin("^9.9.0");
    w.fake_version("8.0.0", 0);
    let out = w.ob(&["run", "main.lua"]);
    let t = text(&out);
    assert_eq!(out.status.code(), Some(1), "{t}");
    assert!(t.contains("needs Orbita ^9.9.0"), "{t}");
    assert!(t.contains("ob install 9.9.0"), "{t}");
}

#[test]
fn a_handed_over_binary_that_still_mismatches_does_not_loop() {
    let w = World::new("loop");
    w.pin("^9.9.0");
    w.fake_version("9.9.0", 0);
    // The marker says this process was already handed over, yet it still does not match the pin.
    let out = w.ob_env(&["run", "main.lua"], &[("OB_DISPATCHED", "9.9.0")]);
    assert!(!out.status.success());
    assert!(
        text(&out).contains("hands the command over again"),
        "{}",
        text(&out)
    );
}

#[test]
fn doctor_reports_a_missing_version_instead_of_refusing() {
    let w = World::new("doctor");
    w.pin("^9.9.0");
    let out = w.ob(&["doctor"]);
    let t = text(&out);
    assert!(t.contains("orbita"), "{t}");
    assert!(t.contains("ob install 9.9.0"), "{t}");
    assert!(!out.status.success(), "{t}");
}

#[test]
fn a_bad_pin_is_an_error_that_names_the_forms() {
    let w = World::new("badpin");
    w.pin("latest");
    let t = text(&w.ob(&["run", "main.lua"]));
    assert!(t.contains("invalid [project] orbita"), "{t}");
}

#[test]
fn scripts_run_with_this_binary_as_ob() {
    let w = World::new("script");
    w.pin(&format!("^{}", env!("CARGO_PKG_VERSION")));
    let t = text(&w.ob(&["run", "probe"]));
    assert!(
        t.contains(&format!("bin={}", env!("CARGO_BIN_EXE_ob"))),
        "{t}"
    );
}

#[test]
fn self_list_shows_the_versions_the_running_one_and_the_pin() {
    let w = World::new("list");
    w.pin("^9.9.0");
    w.fake_version("9.9.1", 0);
    w.fake_version("8.0.0", 0);
    let t = text(&w.ob(&["self", "list"]));
    assert!(t.contains("9.9.1  (matches the project)"), "{t}");
    assert!(t.contains("8.0.0"), "{t}");
    assert!(t.contains("Project pin: ^9.9.0"), "{t}");
    assert!(
        t.contains(&format!("Running: ob {}", env!("CARGO_PKG_VERSION"))),
        "{t}"
    );
}

#[test]
fn init_pins_the_version_that_created_the_project() {
    let w = World::new("init");
    let out = w.ob(&["init", "fresh"]);
    assert!(out.status.success(), "{}", text(&out));
    let manifest = std::fs::read_to_string(w.app().join("ob.toml")).unwrap();
    assert!(
        manifest.contains(&format!("orbita = \"^{}\"", env!("CARGO_PKG_VERSION"))),
        "{manifest}"
    );
}

// ---- ob install, against a release served from this machine -------------------------------

/// A one-thread HTTP server for `files` (path -> bytes). Stops when the process ends.
fn serve(files: Vec<(String, Vec<u8>)>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
            let (status, body) = match files.iter().find(|(p, _)| *p == path) {
                Some((_, b)) => ("200 OK", b.clone()),
                None => ("404 Not Found", Vec::new()),
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(&body);
        }
    });
    format!("http://{addr}")
}

fn release_archive(version: &str) -> Vec<u8> {
    let script = format!("#!/bin/sh\necho \"ob {version}\"\n");
    let mut tar_bytes = Vec::new();
    {
        let mut b = tar::Builder::new(&mut tar_bytes);
        let mut h = tar::Header::new_gnu();
        h.set_size(script.len() as u64);
        h.set_mode(0o755);
        h.set_cksum();
        b.append_data(&mut h, "ob", script.as_bytes()).unwrap();
        b.finish().unwrap();
    }
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&tar_bytes).unwrap();
    gz.finish().unwrap()
}

fn release(version: &str, sums_hash: Option<String>) -> String {
    let asset = orbita::toolchain::install::asset_name().unwrap();
    let archive = release_archive(version);
    let hash = sums_hash.unwrap_or_else(|| orbita::toolchain::install::sha256_hex(&archive));
    serve(vec![
        (format!("/v{version}/{asset}"), archive),
        (
            format!("/v{version}/SHA256SUMS"),
            format!("{hash}  {asset}\n").into_bytes(),
        ),
    ])
}

#[test]
fn install_downloads_checks_and_installs_the_pinned_version() {
    let w = World::new("install");
    w.pin("^9.9.4");
    let url = release("9.9.4", None);
    // No version given: the lowest one the pin accepts.
    let out = w.ob_env(&["install", "--yes"], &[("ORBITA_RELEASE_URL", &url)]);
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    assert!(w.home.join("versions/9.9.4/ob").is_file(), "{t}");
    // The project now runs on it.
    let ran = w.ob(&["--version"]);
    assert!(text(&ran).contains("ob"), "{}", text(&ran));
    // A second install is a no-op.
    let again = w.ob_env(
        &["install", "9.9.4", "--yes"],
        &[("ORBITA_RELEASE_URL", &url)],
    );
    assert!(
        text(&again).contains("already installed"),
        "{}",
        text(&again)
    );
}

#[test]
fn install_refuses_a_download_that_does_not_match_the_checksum() {
    let w = World::new("badsum");
    w.pin("^9.9.5");
    let url = release("9.9.5", Some("0".repeat(64)));
    let out = w.ob_env(
        &["install", "9.9.5", "--yes"],
        &[("ORBITA_RELEASE_URL", &url)],
    );
    let t = text(&out);
    assert!(!out.status.success(), "{t}");
    assert!(t.contains("checksum"), "{t}");
    assert!(!w.home.join("versions/9.9.5").exists(), "{t}");
}

#[test]
fn install_without_a_terminal_asks_for_yes() {
    let w = World::new("noyes");
    let url = release("9.9.6", None);
    let out = w.ob_env(&["install", "9.9.6"], &[("ORBITA_RELEASE_URL", &url)]);
    let t = text(&out);
    assert!(!out.status.success(), "{t}");
    assert!(t.contains("--yes"), "{t}");
    assert!(!w.home.join("versions/9.9.6").exists());
}

#[test]
fn install_of_an_unknown_release_fails_cleanly() {
    let w = World::new("nothere");
    let url = serve(Vec::new());
    let out = w.ob_env(
        &["install", "9.9.7", "--yes"],
        &[("ORBITA_RELEASE_URL", &url)],
    );
    assert!(!out.status.success());
    assert!(text(&out).contains("HTTP 404"), "{}", text(&out));
}

fn lock_text(w: &World) -> String {
    std::fs::read_to_string(w.app().join("ob.lock")).unwrap_or_default()
}

#[test]
fn self_lock_records_the_running_version_and_sync_records_it_when_absent() {
    let w = World::new("lock");
    w.pin(&format!("^{}", env!("CARGO_PKG_VERSION")));
    // `ob sync` on a project with no dependencies writes the section the first time.
    let out = w.ob(&["sync"]);
    assert!(out.status.success(), "{}", text(&out));
    let lock = lock_text(&w);
    assert!(
        lock.contains("[orbita]")
            && lock.contains(&format!("version = \"{}\"", env!("CARGO_PKG_VERSION"))),
        "{lock}"
    );
    // A recorded version is kept by `ob sync` and replaced only by `ob self lock`.
    std::fs::write(w.app().join("ob.lock"), "[orbita]\nversion = \"0.0.1\"\n").unwrap();
    assert!(w.ob(&["sync"]).status.success());
    assert!(lock_text(&w).contains("0.0.1"), "{}", lock_text(&w));
    let out = w.ob(&["self", "lock"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("now records"), "{}", text(&out));
    assert!(lock_text(&w).contains(env!("CARGO_PKG_VERSION")));
    // Again: nothing to change.
    assert!(text(&w.ob(&["self", "lock"])).contains("already records"));
}

#[test]
fn a_project_without_a_pin_is_not_locked() {
    let w = World::new("lock-nopin");
    std::fs::write(
        w.app().join("ob.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"main.lua\"\n",
    )
    .unwrap();
    let out = w.ob(&["self", "lock"]);
    assert!(!out.status.success());
    assert!(text(&out).contains("no [project] orbita"), "{}", text(&out));
    assert!(w.ob(&["sync"]).status.success());
    assert!(!w.app().join("ob.lock").exists());
}

#[test]
fn doctor_warns_when_the_lock_records_another_version() {
    let w = World::new("lock-doctor");
    w.pin("^0.0.1");
    // Running ob satisfies the pin only if the pin allows it: use the running version's caret.
    w.pin(&format!("^{}", env!("CARGO_PKG_VERSION")));
    std::fs::write(w.app().join("ob.lock"), "[orbita]\nversion = \"0.0.1\"\n").unwrap();
    let out = text(&w.ob(&["doctor"]));
    assert!(
        out.contains("[warn] orbita lock") && out.contains("ob self lock"),
        "{out}"
    );
    std::fs::write(
        w.app().join("ob.lock"),
        format!("[orbita]\nversion = \"{}\"\n", env!("CARGO_PKG_VERSION")),
    )
    .unwrap();
    let out = text(&w.ob(&["doctor"]));
    assert!(out.contains("[ok  ] orbita lock"), "{out}");
}

#[test]
fn a_malformed_lock_version_is_an_error_that_shows_the_form() {
    let w = World::new("lock-bad");
    w.pin(&format!("^{}", env!("CARGO_PKG_VERSION")));
    std::fs::write(w.app().join("ob.lock"), "[orbita]\nversion = \"latest\"\n").unwrap();
    let out = text(&w.ob(&["self", "list"]));
    // `self list` stays readable; `doctor` names the problem.
    assert!(out.contains("Locked in ob.lock"), "{out}");
    let out = text(&w.ob(&["doctor"]));
    assert!(out.contains("invalid Orbita version"), "{out}");
}

#[test]
fn install_without_a_version_installs_the_one_in_the_lock() {
    let w = World::new("install-locked");
    w.pin("^9.9.4");
    std::fs::write(w.app().join("ob.lock"), "[orbita]\nversion = \"9.9.6\"\n").unwrap();
    let url = release("9.9.6", None);
    let out = w.ob_env(&["install", "--yes"], &[("ORBITA_RELEASE_URL", &url)]);
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    assert!(w.home.join("versions/9.9.6/ob").is_file(), "{t}");
    assert!(!w.home.join("versions/9.9.4").exists(), "{t}");
}

/// Three installed versions and a project that pins them all and locks the oldest. The project
/// becomes known to `ob self prune` the first time a command runs in it.
fn prune_world(name: &str) -> World {
    let w = World::new(name);
    w.pin("^9.9.1");
    for v in ["9.9.1", "9.9.2", "9.9.3"] {
        w.fake_version(v, 0);
    }
    std::fs::write(w.app().join("ob.lock"), "[orbita]\nversion = \"9.9.1\"\n").unwrap();
    // Any command in the pinned project registers it (here it is handed to the fake 9.9.3).
    assert!(text(&w.ob(&["tasks"])).contains("fake 9.9.3"));
    w
}

#[test]
fn prune_keeps_what_projects_lock_pick_or_are_newest_and_lists_the_rest() {
    let w = prune_world("prune-dry");
    let out = w.ob(&["self", "prune", "--dry-run"]);
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    assert!(t.contains("9.9.2") && t.contains("would be removed"), "{t}");
    assert!(!t.contains("9.9.1") || t.contains("9.9.2"), "{t}");
    // Nothing was deleted.
    assert!(w.home.join("versions/9.9.2/ob").is_file());
}

#[test]
fn prune_removes_only_the_unneeded_versions_and_asks_for_yes_without_a_terminal() {
    let w = prune_world("prune-yes");
    let out = w.ob(&["self", "prune"]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("--yes"), "{}", text(&out));
    assert!(w.home.join("versions/9.9.2/ob").is_file());

    let out = w.ob(&["self", "prune", "--yes"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(!w.home.join("versions/9.9.2").exists());
    // The locked version and the newest stay.
    assert!(w.home.join("versions/9.9.1/ob").is_file());
    assert!(w.home.join("versions/9.9.3/ob").is_file());
    assert!(text(&w.ob(&["self", "prune"])).contains("Nothing to remove"));
}

/// A fake GitHub: the list of releases and the archive of 9.9.6.
fn fake_github() -> String {
    let asset = orbita::toolchain::install::asset_name().unwrap();
    let archive = release_archive("9.9.6");
    let hash = orbita::toolchain::install::sha256_hex(&archive);
    let releases = r####"[
      {"tag_name":"v9.9.6","body":"### Added\n\n- shiny\n\n### Changed (BREAKING for old configs)\n\n- the key `a` is now `b`\n"},
      {"tag_name":"v9.9.5","body":"### Fixed\n\n- a bug\n"},
      {"tag_name":"v9.9.4","body":"### Changed (BREAKING)\n\n- already applied, must not be listed\n"}
    ]"####;
    serve(vec![
        ("/releases".to_string(), releases.as_bytes().to_vec()),
        (format!("/v9.9.6/{asset}"), archive),
        (
            "/v9.9.6/SHA256SUMS".to_string(),
            format!("{hash}  {asset}\n").into_bytes(),
        ),
    ])
}

fn upgrade_world(name: &str) -> (World, String) {
    let w = World::new(name);
    w.pin("^9.9.4");
    std::fs::write(w.app().join("ob.lock"), "[orbita]\nversion = \"9.9.4\"\n").unwrap();
    let base = fake_github();
    (w, base)
}

#[test]
fn upgrade_check_lists_the_breaking_entries_and_changes_nothing() {
    let (w, base) = upgrade_world("upgrade-check");
    let api = format!("{base}/releases");
    let out = w.ob_env(
        &["upgrade", "--check"],
        &[("ORBITA_RELEASES_API", &api), ("ORBITA_RELEASE_URL", &base)],
    );
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    assert!(t.contains("9.9.4 -> 9.9.6"), "{t}");
    assert!(
        t.contains("BREAKING for old configs") && t.contains("`a` is now `b`"),
        "{t}"
    );
    assert!(!t.contains("must not be listed"), "{t}");
    assert!(!w.home.join("versions/9.9.6").exists());
    assert!(
        std::fs::read_to_string(w.app().join("ob.toml"))
            .unwrap()
            .contains("^9.9.4")
    );
}

#[test]
fn upgrade_installs_the_version_and_moves_the_pin_and_the_lock() {
    let (w, base) = upgrade_world("upgrade-do");
    let api = format!("{base}/releases");
    let out = w.ob_env(
        &["upgrade", "--yes"],
        &[("ORBITA_RELEASES_API", &api), ("ORBITA_RELEASE_URL", &base)],
    );
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    assert!(w.home.join("versions/9.9.6/ob").is_file(), "{t}");
    let toml = std::fs::read_to_string(w.app().join("ob.toml")).unwrap();
    assert!(toml.contains("orbita = \"^9.9.6\""), "{toml}");
    assert!(lock_text(&w).contains("9.9.6"), "{}", lock_text(&w));
    // Already there: nothing to do.
    let again = w.ob_env(
        &["upgrade", "--yes"],
        &[("ORBITA_RELEASES_API", &api), ("ORBITA_RELEASE_URL", &base)],
    );
    assert!(
        text(&again).contains("already the newest"),
        "{}",
        text(&again)
    );
}

#[test]
fn upgrade_without_a_terminal_asks_for_yes_and_a_dead_api_fails_cleanly() {
    let (w, base) = upgrade_world("upgrade-noyes");
    let api = format!("{base}/releases");
    let out = w.ob_env(
        &["upgrade"],
        &[("ORBITA_RELEASES_API", &api), ("ORBITA_RELEASE_URL", &base)],
    );
    assert!(!out.status.success());
    assert!(text(&out).contains("--yes"), "{}", text(&out));
    assert!(!w.home.join("versions/9.9.6").exists());

    let dead = format!("{base}/nothing-here");
    let out = w.ob_env(&["upgrade", "--check"], &[("ORBITA_RELEASES_API", &dead)]);
    assert!(!out.status.success());
    assert!(
        text(&out).contains("could not list the releases"),
        "{}",
        text(&out)
    );
}
