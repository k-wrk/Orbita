//! The island runtime redraws by patching: the elements, focus and handlers that did not change stay as they are.
//! The checks run in Node against a small DOM; the test is skipped where Node is not installed.

use std::process::Command;

#[test]
fn a_redraw_patches_the_dom_instead_of_rebuilding_it() {
    let root = env!("CARGO_MANIFEST_DIR");
    let out = match Command::new("node")
        .arg(format!("{root}/tests/js/runtime_patch.mjs"))
        .arg(format!("{root}/assets/ob_runtime.js"))
        .output()
    {
        Ok(out) => out,
        Err(_) => {
            eprintln!("node is not installed: skipping");
            return;
        }
    };
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && !text.contains("FAIL"), "{text}");
    assert!(text.matches("ok  ").count() >= 10, "{text}");
}
