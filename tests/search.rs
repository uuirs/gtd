use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

fn run_gtd(root: &Path, cwd: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_gtd"))
        .current_dir(cwd)
        .env("GTD_ROOT", root)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run gtd")
}

fn ok_stdout(root: &Path, cwd: &Path, args: &[&str]) -> String {
    let out = run_gtd(root, cwd, args);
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
fn search_bm25_grep_history_all_and_scope() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("gtd-search-test-{nonce}"));
    let root = base.join("root");
    let proj_a = base.join("proj_a");
    let proj_b = base.join("proj_b");
    std::fs::create_dir_all(&proj_a).unwrap();
    std::fs::create_dir_all(&proj_b).unwrap();

    ok_stdout(&root, &proj_a, &["init", "--dir", "--name", "alpha"]);
    ok_stdout(&root, &proj_b, &["init", "--dir", "--name", "beta"]);

    let sample_file = base.join("trace_dump_2026.log");
    std::fs::write(&sample_file, "raw log payload").unwrap();
    let sample_str = sample_file.to_str().unwrap();

    let id1 = extract_id(&ok_stdout(
        &root,
        &proj_a,
        &[
            "--json",
            "ask",
            "Fix login timeout",
            "--body",
            "OAuth token refresh fails with ERR_TIMEOUT_42\nold_secret_marker",
            "--attach",
            sample_str,
        ],
    ));
    let id2 = extract_id(&ok_stdout(
        &root,
        &proj_a,
        &[
            "--json",
            "ask",
            "发布检查清单",
            "--body",
            "确认四平台构建与校验和",
        ],
    ));
    let id3 = extract_id(&ok_stdout(
        &root,
        &proj_a,
        &[
            "--json",
            "ask",
            "Archived migration",
            "--body",
            "Migrated legacy_token_store",
        ],
    ));
    ok_stdout(
        &root,
        &proj_a,
        &[
            "close",
            &id3,
            "--result",
            "Done migrating legacy_token_store",
        ],
    );

    // Task in project beta should not appear in alpha's default search.
    ok_stdout(
        &root,
        &proj_b,
        &[
            "ask",
            "Beta login timeout",
            "--body",
            "ERR_TIMEOUT_42 in beta",
        ],
    );

    // Replace id1 content so `old_secret_marker` only exists in history.
    ok_stdout(
        &root,
        &proj_a,
        &[
            "update",
            &id1,
            "--content",
            "OAuth token refresh fails with ERR_TIMEOUT_42\nnew_clean_marker",
        ],
    );

    // 1. Default BM25 finds English and CJK tasks in alpha only.
    let bm25_en = ok_stdout(&root, &proj_a, &["search", "login timeout"]);
    assert!(bm25_en.contains(&id1), "{bm25_en}");
    assert!(!bm25_en.contains("Beta login timeout"), "{bm25_en}");

    let bm25_zh = ok_stdout(&root, &proj_a, &["search", "四平台构建"]);
    assert!(bm25_zh.contains(&id2), "{bm25_zh}");

    // 2. Literal --grep and --case-sensitive.
    let grep_ci = ok_stdout(&root, &proj_a, &["search", "--grep", "err_timeout_42"]);
    assert!(grep_ci.contains(&id1), "{grep_ci}");

    let grep_cs_miss = ok_stdout(
        &root,
        &proj_a,
        &["search", "--grep", "--case-sensitive", "err_timeout_42"],
    );
    assert!(grep_cs_miss.contains("No matching tasks"), "{grep_cs_miss}");

    let grep_cs_hit = ok_stdout(
        &root,
        &proj_a,
        &["search", "--grep", "--case-sensitive", "ERR_TIMEOUT_42"],
    );
    assert!(grep_cs_hit.contains(&id1), "{grep_cs_hit}");

    // 3. Superseded content is hidden by default, found with --history.
    let miss_hist = ok_stdout(&root, &proj_a, &["search", "--grep", "old_secret_marker"]);
    assert!(miss_hist.contains("No matching tasks"), "{miss_hist}");

    let hit_hist = ok_stdout(
        &root,
        &proj_a,
        &["search", "--grep", "--history", "old_secret_marker"],
    );
    assert!(hit_hist.contains(&id1), "{hit_hist}");

    // 4. Closed tasks excluded by default, included with --all.
    let miss_closed = ok_stdout(&root, &proj_a, &["search", "--grep", "legacy_token_store"]);
    assert!(miss_closed.contains("No matching tasks"), "{miss_closed}");

    let hit_closed = ok_stdout(
        &root,
        &proj_a,
        &["search", "--grep", "--all", "legacy_token_store"],
    );
    assert!(hit_closed.contains(&id3), "{hit_closed}");

    // 5. Attachment names are searchable by both BM25 and --grep.
    let attach_grep = ok_stdout(&root, &proj_a, &["search", "--grep", "trace_dump_2026.log"]);
    assert!(attach_grep.contains(&id1), "{attach_grep}");
    let attach_bm25 = ok_stdout(&root, &proj_a, &["search", "trace_dump_2026"]);
    assert!(attach_bm25.contains(&id1), "{attach_bm25}");

    // 6. JSON output works cleanly.
    let json_out = ok_stdout(&root, &proj_a, &["--json", "search", "login timeout"]);
    assert!(
        json_out.contains(&id1) && json_out.contains("\"score\""),
        "{json_out}"
    );

    // 6. --case-sensitive without --grep fails cleanly.
    assert!(
        !run_gtd(&root, &proj_a, &["search", "--case-sensitive", "foo"])
            .status
            .success()
    );

    let _ = std::fs::remove_dir_all(&base);
}
