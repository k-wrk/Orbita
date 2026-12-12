use super::safe_join;

#[test]
fn rejects_parent_dir_and_symlink_escape() {
    let base = std::env::temp_dir().join(format!("ob-sj-{}", std::process::id()));
    let root = base.join("root");
    let outside = base.join("outside");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    assert!(safe_join(&root, "../x").is_err());
    assert!(safe_join(&root, "a/b.txt").is_ok());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        assert!(safe_join(&root, "link/secret.txt").is_err());
    }
    let _ = std::fs::remove_dir_all(&base);
}
