//! `ob init`: AGENTS.md by default, `--agent`, `--no-agent`; the old `--agent-init` is an error that names `--agent`.

use std::path::PathBuf;
use std::process::Command;

fn empty(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ob-agent-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn ob(dir: &PathBuf, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

#[test]
fn a_new_project_gets_agents_md_unless_no_agent_says_otherwise() {
    let dir = empty("default");
    let (ok, text) = ob(&dir, &["init"]);
    assert!(ok, "{text}");
    assert!(dir.join("AGENTS.md").exists(), "{text}");

    let dir2 = empty("web");
    assert!(ob(&dir2, &["init", "--web"]).0);
    assert!(dir2.join("AGENTS.md").exists());

    let dir3 = empty("no");
    let (ok, text) = ob(&dir3, &["init", "--no-agent"]);
    assert!(ok, "{text}");
    assert!(!dir3.join("AGENTS.md").exists());
    assert!(dir3.join("ob.toml").exists());
    for d in [dir, dir2, dir3] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn agent_alone_writes_only_the_guide_and_the_old_spelling_works_with_a_warning() {
    let dir = empty("alone");
    let (ok, text) = ob(&dir, &["init", "--agent"]);
    assert!(ok, "{text}");
    assert!(dir.join("AGENTS.md").exists());
    assert!(
        !dir.join("ob.toml").exists(),
        "--agent alone writes only AGENTS.md"
    );
    assert!(!text.contains("deprecated"), "{text}");

    let old = empty("old");
    let (ok, text) = ob(&old, &["init", "--agent-init"]);
    assert!(!ok, "the removed spelling fails: {text}");
    assert!(!old.join("AGENTS.md").exists(), "and writes nothing");
    assert!(
        text.contains("removed in 0.9.20") && text.contains("ob init --agent"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(old);
}

#[test]
fn an_existing_agents_md_is_never_overwritten() {
    for args in [vec!["init", "--web"], vec!["init", "--agent"], vec!["init"]] {
        let dir = empty("keep");
        std::fs::write(dir.join("AGENTS.md"), "MY NOTES").unwrap();
        let (ok, text) = ob(&dir, &args);
        assert!(ok, "{text}");
        assert_eq!(
            std::fs::read_to_string(dir.join("AGENTS.md")).unwrap(),
            "MY NOTES",
            "{args:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn agent_skills_shows_the_difference_and_replaces_only_after_update() {
    let dir = empty("skills");
    assert!(ob(&dir, &["init", "--web"]).0);
    let (ok, text) = ob(&dir, &["agent", "skills"]);
    assert!(ok && text.contains("up to date"), "{text}");

    let skill = dir.join(".agents/skills/testing-orbita/SKILL.md");
    let original = std::fs::read_to_string(&skill).unwrap();
    assert!(
        original.contains("orbita-version: "),
        "the skill carries the version"
    );
    std::fs::write(&skill, original.replace("## Habits", "## My habits")).unwrap();
    std::fs::remove_file(dir.join(".agents/skills/building-orbita-ui/SKILL.md")).unwrap();

    let (ok, text) = ob(&dir, &["agent", "skills"]);
    assert!(ok, "{text}");
    assert!(
        text.contains("changed  testing-orbita") && text.contains("- ## My habits"),
        "{text}"
    );
    assert!(text.contains("missing  building-orbita-ui"), "{text}");
    assert!(
        std::fs::read_to_string(&skill)
            .unwrap()
            .contains("My habits"),
        "showing changes nothing"
    );

    let (ok, text) = ob(&dir, &["agent", "skills", "--update", "--yes"]);
    assert!(ok, "{text}");
    assert_eq!(std::fs::read_to_string(&skill).unwrap(), original);
    assert!(skill.with_extension("md.bak").exists(), "your copy is kept");
    assert!(
        dir.join(".agents/skills/building-orbita-ui/SKILL.md")
            .exists()
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn agent_ignore_writes_missing_files_and_keeps_existing_ones() {
    let dir = empty("ignore");
    std::fs::write(dir.join(".aiderignore"), "mine\n").unwrap();
    let (ok, text) = ob(&dir, &["agent", "ignore"]);
    assert!(ok, "{text}");
    assert!(
        std::fs::read_to_string(dir.join(".geminiignore"))
            .unwrap()
            .contains("storage/")
    );
    assert_eq!(
        std::fs::read_to_string(dir.join(".aiderignore")).unwrap(),
        "mine\n"
    );
    assert!(
        text.contains("\"permissions\"") && text.contains("Content exclusion"),
        "{text}"
    );
    assert!(
        !dir.join(".claude").exists(),
        "settings.json is never written"
    );
    let _ = std::fs::remove_dir_all(dir);
}
