use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", out);
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn configure_git(dir: &Path) {
    for (k, v) in [
        ("user.name", "Test"),
        ("user.email", "test@example.com"),
        ("commit.gpgsign", "false"),
        ("core.hooksPath", ".git/hooks"),
    ] {
        git(dir, &["config", k, v]);
    }
}

fn handoff(dir: &Path, workspace: &Path, args: &[&str]) -> Output {
    cli(dir, workspace, &[&["handoff"][..], args].concat())
}

fn cli(dir: &Path, workspace: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gtd"))
        .current_dir(dir)
        .arg("--root")
        .arg(workspace)
        .arg("--json")
        .args(args)
        .output()
        .unwrap()
}

fn cli_plain(dir: &Path, workspace: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gtd"))
        .current_dir(dir)
        .arg("--root")
        .arg(workspace)
        .args(args)
        .output()
        .unwrap()
}

fn success(out: Output) -> String {
    assert!(out.status.success(), "{:?}", out);
    String::from_utf8(out.stdout).unwrap()
}

fn unique_tmp(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "gtd-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

fn snapshot_tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        let mut entries: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        entries.sort();
        for p in entries {
            let rel = p.strip_prefix(base).unwrap().to_path_buf();
            let meta = fs::symlink_metadata(&p).unwrap();
            if meta.is_dir() {
                walk(base, &p, out);
            } else if meta.is_file() {
                out.insert(rel, fs::read(&p).unwrap());
            }
        }
    }
    let mut map = BTreeMap::new();
    walk(root, root, &mut map);
    map
}

#[test]
fn daily_append_isolated_commits_and_concurrency() {
    let tmp = unique_tmp("handoff-git");
    let ws = tmp.join("workspace");
    let a = tmp.join("alpha");
    let b = tmp.join("beta");
    for dir in [&tmp, &a, &b] {
        fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q"]);
    }
    fs::create_dir(&ws).unwrap();
    git(&ws, &["init", "-q"]);
    let initial = success(cli(&a, &ws, &[]));
    assert_eq!(initial, success(cli(&a, &ws, &["resume"])));
    assert!(initial.contains("\"tasks\""));
    for args in [
        vec!["handoff"],
        vec!["fresh"],
        vec!["resume", "oops"],
        vec!["resume", "--stdin"],
        vec!["handoff", "--limit", "1"],
        vec!["handoff", "-p", "alpha"],
    ] {
        assert!(!cli(&a, &ws, &args).status.success(), "args={args:?}");
    }
    assert_eq!(fs::read_dir(&ws).unwrap().count(), 1);
    assert!(!ws.join(".git/gtd-handoff.lock").exists());
    configure_git(&ws);
    fs::write(ws.join("other"), "pending").unwrap();
    git(&ws, &["add", "other"]);
    let w1 = success(handoff(&a, &ws, &["one"]));
    assert!(w1.contains("\"appended\": true") && w1.contains("\"committed\": true"));
    let rel = git(&ws, &["show", "--format=", "--name-only", "HEAD"]);
    assert!(rel.starts_with("handoffs/alpha/") && rel.ends_with(".md"));
    let path = ws.join(&rel);
    let original = fs::read_to_string(&path).unwrap();
    assert!(success(handoff(&a, &ws, &["one"])).contains("\"appended\": false"));
    let duplicate = success(cli(&a, &ws, &["fresh", "one"]));
    assert!(duplicate.contains("\"appended\": false") && duplicate.contains("gtd resume"));
    assert!(!success(cli(&b, &ws, &["resume"])).contains("one"));
    std::thread::scope(|scope| {
        for text in ["two", "three", "four"] {
            scope.spawn(|| {
                success(handoff(&a, &ws, &[text]));
            });
        }
    });
    let updated = fs::read_to_string(&path).unwrap();
    assert!(updated.starts_with(&original));
    for text in ["two", "three", "four"] {
        assert!(updated.contains(text));
    }
    assert_eq!(git(&ws, &["rev-list", "--count", "HEAD"]), "4");
    assert_eq!(git(&ws, &["diff", "--cached", "--name-only"]), "other");
    assert!(!success(cli(&a, &ws, &["resume", "--limit", "2"])).contains("one"));
    let older = path.with_file_name("2000-01-01.md");
    fs::write(older, original.replace("one", "historic")).unwrap();
    assert!(success(cli(&a, &ws, &["resume", "--limit", "5"])).contains("historic"));
    assert!(!success(cli(&a, &ws, &["resume", "--since", "2020-01-01"])).contains("historic"));
    assert!(success(cli(&a, &ws, &["resume", "--since", "2000-01-01"])).contains("historic"));
    success(cli(&b, &ws, &["add", "beta task"]));
    assert!(success(cli(&b, &ws, &["resume", "-p", "beta"])).contains("beta task"));
    assert!(!success(cli(&a, &ws, &[])).contains("beta task"));
    success(handoff(&a, &ws, &["-p", "beta", "external update"]));
    assert!(success(cli(&b, &ws, &["resume"])).contains("external update"));
    assert!(success(cli(
        &a,
        &ws,
        &["resume", "-p", "beta", "--handoffs-only", "--limit", "1"]
    ))
    .contains("external update"));
    assert!(!cli(&a, &ws, &["resume", "-p", "beta"]).status.success());
    let head = git(&ws, &["rev-parse", "HEAD"]);
    for args in [
        vec!["-p"],
        vec!["-p", "missing", "oops"],
        vec!["-p", "../beta"],
        vec!["-p", "alpha", "-p", "beta", "oops"],
    ] {
        assert!(!handoff(&a, &ws, &args).status.success());
    }
    assert_eq!(git(&ws, &["rev-parse", "HEAD"]), head);
    fs::write(&path, "manual edit").unwrap();
    let failed = cli(&a, &ws, &["fresh", "five"]);
    assert!(!failed.status.success() && failed.stdout.is_empty());
    assert!(!handoff(&a, &ws, &["five"]).status.success());
    assert_eq!(fs::read_to_string(&path).unwrap(), "manual edit");
    assert!(git(&a, &["status", "--porcelain"]).is_empty());
    fs::remove_dir_all(tmp).unwrap();
}

#[test]
fn non_git_workspace_read_write_and_concurrency() {
    let tmp = unique_tmp("handoff-nogit");
    let ws = tmp.join("workspace");
    let repo = tmp.join("app");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&ws).unwrap();
    git(&repo, &["init", "-q"]);
    configure_git(&repo);
    fs::write(repo.join("a.txt"), "hello").unwrap();
    git(&repo, &["add", "a.txt"]);
    git(&repo, &["commit", "-q", "-m", "init"]);

    // Reading in a non-Git workspace must succeed without handoff_git_required or creating files.
    let before_read = success(cli(&repo, &ws, &["resume"]));
    assert!(before_read.contains("\"days\": []"));
    assert!(before_read.contains("\"entries\": []"));
    assert_eq!(fs::read_dir(&ws).unwrap().count(), 0);

    // Writing in a non-Git workspace appends atomically with lock and does not commit.
    let w = success(handoff(&repo, &ws, &["decision: use plain files"]));
    assert!(w.contains("\"appended\": true"));
    assert!(w.contains("\"committed\": false"));
    assert!(!ws.join(".git").exists());

    // Dedup still works on retry.
    let dup = success(handoff(&repo, &ws, &["decision: use plain files"]));
    assert!(dup.contains("\"appended\": false"));

    // Concurrent writes in non-Git workspace are serialized safely.
    std::thread::scope(|scope| {
        for text in ["concurrent-1", "concurrent-2", "concurrent-3"] {
            scope.spawn(|| {
                success(handoff(&repo, &ws, &[text]));
            });
        }
    });

    let resumed = success(cli(&repo, &ws, &["resume", "--limit", "10"]));
    for text in [
        "decision: use plain files",
        "concurrent-1",
        "concurrent-2",
        "concurrent-3",
    ] {
        assert!(resumed.contains(text), "missing {text} in {resumed}");
    }

    fs::remove_dir_all(tmp).unwrap();
}

#[test]
fn code_anchor_since_commits_file_cap_and_readonly_target() {
    let tmp = unique_tmp("handoff-anchor");
    let ws = tmp.join("workspace");
    let repo = tmp.join("repo");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&ws).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    configure_git(&repo);
    fs::write(repo.join("base.txt"), "v0").unwrap();
    git(&repo, &["add", "base.txt"]);
    git(&repo, &["commit", "-q", "-m", "initial"]);
    let head0 = git(&repo, &["rev-parse", "HEAD"]);

    // Verify target repo is strictly read-only during handoff write.
    let status_before = git(&repo, &["status", "--porcelain"]);
    let dot_git_before = snapshot_tree(&repo.join(".git"));

    let write_out = success(handoff(&repo, &ws, &["baseline decision"]));
    assert!(write_out.contains(&head0));
    assert!(write_out.contains("\"branch\": \"main\""));
    assert!(write_out.contains("\"dirty\": false"));

    assert_eq!(git(&repo, &["status", "--porcelain"]), status_before);
    assert_eq!(snapshot_tree(&repo.join(".git")), dot_git_before);

    // Dirty working tree sets dirty=true without mutating target repo.
    fs::write(repo.join("untracked.tmp"), "wip").unwrap();
    let dirty_status_before = git(&repo, &["status", "--porcelain"]);
    let dirty_git_before = snapshot_tree(&repo.join(".git"));
    let dirty_write = success(handoff(&repo, &ws, &["dirty decision"]));
    assert!(dirty_write.contains("\"dirty\": true"));
    assert_eq!(git(&repo, &["status", "--porcelain"]), dirty_status_before);
    assert_eq!(snapshot_tree(&repo.join(".git")), dirty_git_before);
    fs::remove_file(repo.join("untracked.tmp")).unwrap();

    // Add 2 commits touching 12 files (> 10 cap) to verify commit count and changed-file capping.
    for i in 0..6 {
        fs::write(repo.join(format!("f{i:02}.txt")), format!("c1-{i}")).unwrap();
    }
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "commit 1"]);
    for i in 6..12 {
        fs::write(repo.join(format!("f{i:02}.txt")), format!("c2-{i}")).unwrap();
    }
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "commit 2"]);

    let dot_git_before_resume = snapshot_tree(&repo.join(".git"));
    let resumed_json = success(cli(&repo, &ws, &["resume", "--handoffs-only"]));
    assert_eq!(snapshot_tree(&repo.join(".git")), dot_git_before_resume);

    assert!(resumed_json.contains("\"status\": \"ok\""));
    assert!(resumed_json.contains("\"commits\": 2"));
    assert!(resumed_json.contains("\"changed_files_total\": 12"));
    assert!(resumed_json.contains("\"truncated\": true"));
    assert!(resumed_json.contains("f00.txt"));
    assert!(resumed_json.contains("f09.txt"));
    assert!(!resumed_json.contains("f10.txt"));

    let resumed_text = success(cli_plain(&repo, &ws, &["resume", "--handoffs-only"]));
    assert!(resumed_text.contains(&head0[..7]));
    assert!(resumed_text.contains("since: 2 commits"));
    assert!(resumed_text.contains("(+2 more)"));

    fs::remove_dir_all(tmp).unwrap();
}

#[test]
fn missing_anchor_commit_reports_unknown() {
    let tmp = unique_tmp("handoff-unknown");
    let ws = tmp.join("workspace");
    let repo = tmp.join("repo");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&ws).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    configure_git(&repo);
    fs::write(repo.join("a.txt"), "1").unwrap();
    git(&repo, &["add", "a.txt"]);
    git(&repo, &["commit", "-q", "-m", "c1"]);

    // Manually plant a handoff entry whose anchor commit does not exist in the repo.
    let dir = ws.join("handoffs/repo");
    fs::create_dir_all(&dir).unwrap();
    let bogus_sha = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef";
    fs::write(
        dir.join("2026-12-29.md"),
        format!(
            "# 2026-12-29\n\n<!-- gtd-handoff 0123456789abcdef head={bogus_sha} branch=main dirty=false -->\n## 10:00:00 +0800\n\nDecision anchored to vanished commit.\n"
        ),
    )
    .unwrap();

    let json_out = success(cli(&repo, &ws, &["resume", "--handoffs-only"]));
    assert!(json_out.contains("\"status\": \"unknown\""));
    assert!(json_out.contains("\"commits\": null"));

    let text_out = success(cli_plain(&repo, &ws, &["resume", "--handoffs-only"]));
    assert!(text_out.contains("deadbee (main, clean) | since: unknown"));

    fs::remove_dir_all(tmp).unwrap();
}

#[test]
fn days_flag_removed_and_soft_limit_warning() {
    let tmp = unique_tmp("handoff-flags");
    let ws = tmp.join("workspace");
    let repo = tmp.join("repo");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&ws).unwrap();
    git(&repo, &["init", "-q"]);
    configure_git(&repo);

    // --days must error on both resume and handoff.
    let resume_days = cli(&repo, &ws, &["resume", "--days", "1"]);
    assert!(!resume_days.status.success());
    let err = String::from_utf8_lossy(&resume_days.stderr);
    assert!(err.contains("invalid_argument") && err.contains("--days"));

    let handoff_days = handoff(&repo, &ws, &["--days", "1"]);
    assert!(!handoff_days.status.success());

    // Invalid --since format must error.
    let bad_since = cli(&repo, &ws, &["resume", "--since", "yesterday"]);
    assert!(!bad_since.status.success());

    // Body > 2KB warns on stderr but still succeeds.
    let big = "x".repeat(2049);
    let out = handoff(&repo, &ws, &[&big]);
    assert!(out.status.success(), "{:?}", out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("warning:") && stderr.contains("2048"));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("\"appended\": true"));

    fs::remove_dir_all(tmp).unwrap();
}

#[test]
fn explicit_directories_work_without_git_and_respect_nested_roots() {
    let base = unique_tmp("directories");
    let ws = base.join("ws");
    let outer = base.join("research");
    let inner = outer.join("drafts");
    let leaf = inner.join("chapter");
    fs::create_dir_all(&leaf).unwrap();
    // Keep the system date utility available while hiding git.
    #[cfg(unix)]
    std::os::unix::fs::symlink("/bin/date", base.join("date")).unwrap();
    let before = snapshot_tree(&outer);
    let plain = |dir: &Path, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_gtd"))
            .current_dir(dir)
            .env("PATH", &base)
            .arg("--root")
            .arg(&ws)
            .arg("--json")
            .args(args)
            .output()
            .unwrap()
    };
    assert!(!plain(&outer, &["tasks"]).status.success());
    success(plain(&outer, &["init", "--dir"]));
    success(plain(&outer, &["add", "outer-only"]));
    assert!(success(plain(&leaf, &["tasks"])).contains("outer-only"));
    success(plain(
        &outer,
        &["init", "--dir", "--name", "book", "drafts"],
    ));
    assert!(!success(plain(&leaf, &["tasks"])).contains("outer-only"));
    let task = success(plain(&leaf, &["add", "write"]));
    let id = task
        .split("\"id\": \"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    success(plain(&leaf, &["progress", id, "working"]));
    assert!(success(plain(&inner, &["show", id])).contains("working"));
    success(plain(&leaf, &["close", id]));
    let saved = success(plain(&leaf, &["handoff", "keep the draft"]));
    assert!(!saved.contains("\"anchor\""));
    assert!(
        success(plain(&outer, &["resume", "-p", "book", "--handoffs-only"]))
            .contains("keep the draft")
    );
    assert!(!success(plain(&base, &["repos"])).contains("\"valid\": false"));
    assert_eq!(snapshot_tree(&outer), before);
    git(&inner, &["init", "-q"]);
    let upgraded = success(cli(&leaf, &ws, &["handoff", "now tracked"]));
    assert!(upgraded.contains("\"anchor\"") && upgraded.contains("\"book\""));
    git(&leaf, &["init", "-q"]);
    assert!(success(cli(&leaf, &ws, &["add", "nested"])).contains("\"chapter\""));
    assert!(!plain(&leaf, &["tasks"]).status.success());
    fs::remove_dir_all(base).unwrap();
}

#[cfg(unix)]
#[test]
fn canonical_registration_and_redirected_roots() {
    use std::os::unix::fs::symlink;
    let base = unique_tmp("dir-links");
    let ws = base.join("ws");
    let repo = base.join("repo");
    let docs = repo.join("docs");
    let other = base.join("other");
    let link = base.join("shortcut");
    fs::create_dir_all(&docs).unwrap();
    fs::create_dir(&other).unwrap();
    git(&repo, &["init", "-q"]);
    git(&other, &["init", "-q"]);
    success(cli(&docs, &ws, &["init"]));
    symlink(&docs, &link).unwrap();
    success(cli(&base, &ws, &["init", "--dir", "shortcut"]));
    assert!(success(cli(&docs, &ws, &["init", "--dir"])).contains("\"already_registered\": true"));
    let saved = success(cli(&link, &ws, &["handoff", "private draft"]));
    assert!(saved.contains("\"docs\"") && !saved.contains("\"anchor\""));
    fs::remove_file(&link).unwrap();
    symlink(&other, &link).unwrap();
    assert!(success(cli(&link, &ws, &["add", "other task"])).contains("\"other\""));
    assert!(success(cli(&docs, &ws, &["resume"])).contains("private draft"));
    fs::rename(&docs, repo.join("moved")).unwrap();
    symlink(&other, &docs).unwrap();
    assert!(
        !cli(&base, &ws, &["resume", "-p", "docs", "--handoffs-only"])
            .status
            .success()
    );
    assert!(!cli(&other, &ws, &["handoff", "-p", "docs", "wrong"])
        .status
        .success());
    assert!(success(cli(&base, &ws, &["repos"])).contains("\"valid\": false"));
    assert!(!success(cli(&docs, &ws, &["resume"])).contains("private draft"));
    fs::rename(&repo, base.join("old")).unwrap();
    symlink(&other, &repo).unwrap();
    assert!(!cli(&base, &ws, &["handoff", "-p", "repo", "wrong"])
        .status
        .success());
    fs::remove_dir_all(base).unwrap();
}
