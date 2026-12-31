use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

fn run_gtd(
    root: &Path,
    cwd: &Path,
    args: &[&str],
    stdin_data: Option<&str>,
) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_gtd"));
    cmd.current_dir(cwd)
        .env("GTD_ROOT", root)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn().expect("spawn gtd");
    if let Some(data) = stdin_data {
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(data.as_bytes())
            .expect("write stdin");
    }
    child.wait_with_output().expect("wait gtd")
}

fn ok_stdout(root: &Path, cwd: &Path, args: &[&str], stdin_data: Option<&str>) -> String {
    let out = run_gtd(root, cwd, args, stdin_data);
    assert!(
        out.status.success(),
        "args={args:?}\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn extract_id(json_str: &str) -> String {
    let key = "\"id\": \"";
    let start = json_str.find(key).expect("id field") + key.len();
    let end = json_str[start..].find('"').expect("closing quote") + start;
    json_str[start..end].to_string()
}

#[test]
fn unified_content_patch_and_all_history_views() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("gtd-content-test-{nonce}"));
    let root = base.join("root");
    let proj = base.join("proj");
    std::fs::create_dir_all(&proj).unwrap();

    ok_stdout(&root, &proj, &["init", "--dir", "--name", "demo"], None);

    let created = ok_stdout(
        &root,
        &proj,
        &[
            "--json",
            "ask",
            "Checklist task",
            "--body",
            "Goal: ship v0.1\n- [ ] step 1\n- [ ] step 2",
        ],
        None,
    );
    let id = extract_id(&created);

    // Append a progress note; unified --content includes body + progress note.
    ok_stdout(
        &root,
        &proj,
        &["update", &id, "Found issue: old value 120"],
        None,
    );
    let raw1 = ok_stdout(&root, &proj, &["show", &id, "--content"], None);
    assert_eq!(
        raw1.trim_end(),
        "Goal: ship v0.1\n- [ ] step 1\n- [ ] step 2\n\nFound issue: old value 120"
    );

    // Patch both original body line and appended progress line in one shot (with off line numbers and *** Begin/End Patch wrappers).
    let patch = "\
*** Begin Patch
--- a/content
+++ b/content
@@ -99,3 +99,3 @@
 Goal: ship v0.1
-- [ ] step 1
+- [x] step 1
 - [ ] step 2
@@
-Found issue: old value 120
+Found issue: updated value 125
*** End Patch
";
    ok_stdout(
        &root,
        &proj,
        &["update", &id, "--patch", "--stdin"],
        Some(patch),
    );

    // Default show projects the revised content without pre-revision progress clutter.
    let shown = ok_stdout(&root, &proj, &["show", &id], None);
    assert!(
        shown.contains("Content (revised; use --all for history):"),
        "{shown}"
    );
    assert!(shown.contains("- [x] step 1"), "{shown}");
    assert!(shown.contains("updated value 125"), "{shown}");
    assert!(!shown.contains("old value 120"), "{shown}");
    assert!(!shown.contains("\nProgress:\n"), "{shown}");

    // Appending after revision appears in default show's Progress and in unified --content.
    ok_stdout(&root, &proj, &["update", &id, "Post-revision note"], None);
    let shown2 = ok_stdout(&root, &proj, &["show", &id], None);
    assert!(shown2.contains("\nProgress:\n"), "{shown2}");
    assert!(shown2.contains("Post-revision note"), "{shown2}");
    assert!(!shown2.contains("old value 120"), "{shown2}");

    let raw2 = ok_stdout(&root, &proj, &["show", &id, "--content"], None);
    assert_eq!(
        raw2.trim_end(),
        "Goal: ship v0.1\n- [x] step 1\n- [ ] step 2\n\nFound issue: updated value 125\n\nPost-revision note"
    );

    // Full --all view preserves original body and every append-only entry.
    let all_view = ok_stdout(&root, &proj, &["show", &id, "--all"], None);
    assert!(
        all_view.contains("\nBody:\nGoal: ship v0.1\n- [ ] step 1"),
        "{all_view}"
    );
    assert!(all_view.contains("old value 120"), "{all_view}");
    assert!(all_view.contains("(agent, content)"), "{all_view}");
    assert!(all_view.contains("Post-revision note"), "{all_view}");

    // Full --content replacement consolidates everything cleanly.
    ok_stdout(
        &root,
        &proj,
        &["update", &id, "--content", "--stdin"],
        Some("Goal: ship v0.1\nAll steps consolidated: value=125"),
    );
    let raw3 = ok_stdout(&root, &proj, &["show", &id, "--content"], None);
    assert_eq!(
        raw3.trim_end(),
        "Goal: ship v0.1\nAll steps consolidated: value=125"
    );

    // JSON show --content returns clean machine-readable payload.
    let json_content = ok_stdout(&root, &proj, &["--json", "show", &id, "--content"], None);
    assert!(json_content.contains("\"revised\": true"), "{json_content}");
    assert!(
        json_content.contains("All steps consolidated: value=125"),
        "{json_content}"
    );

    // Non-matching patch fails cleanly without modifying content.
    let bad_patch = run_gtd(
        &root,
        &proj,
        &["update", &id, "--patch", "--stdin"],
        Some("@@\n-nonexistent line\n+replacement\n"),
    );
    assert!(!bad_patch.status.success());
    let err = String::from_utf8_lossy(&bad_patch.stderr);
    assert!(err.contains("did not match current content"), "{err}");

    // Flag conflicts are rejected.
    assert!(
        !run_gtd(&root, &proj, &["show", &id, "--content", "--all"], None)
            .status
            .success()
    );
    assert!(!run_gtd(
        &root,
        &proj,
        &["update", &id, "--content", "--patch", "x"],
        None
    )
    .status
    .success());
    assert!(!run_gtd(
        &root,
        &proj,
        &["update", &id, "--content", "--start", "x"],
        None
    )
    .status
    .success());

    let _ = std::fs::remove_dir_all(&base);
}
