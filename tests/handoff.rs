use std::{
    fs,
    path::Path,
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
fn success(out: Output) -> String {
    assert!(out.status.success(), "{:?}", out);
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn daily_append_isolated_commits_and_concurrency() {
    let tmp = std::env::temp_dir().join(format!(
        "gtd-handoff-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let ws = tmp.join("workspace");
    let a = tmp.join("alpha");
    let b = tmp.join("beta");
    for dir in [&tmp, &a, &b] {
        fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q"]);
    }
    fs::create_dir(&ws).unwrap();
    let missing = handoff(&a, &ws, &["one"]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("handoff_git_required"));
    assert_eq!(fs::read_dir(&ws).unwrap().count(), 0);
    let failed = cli(&a, &ws, &["fresh", "one"]);
    assert!(!failed.status.success() && failed.stdout.is_empty());
    git(&ws, &["init", "-q"]);
    let initial = success(cli(&a, &ws, &[]));
    assert_eq!(initial, success(cli(&a, &ws, &["resume"])));
    assert!(initial.contains("\"tasks\""));
    for args in [
        vec!["handoff"],
        vec!["fresh"],
        vec!["resume", "oops"],
        vec!["resume", "--stdin"],
    ] {
        assert!(!cli(&a, &ws, &args).status.success());
    }
    assert_eq!(fs::read_dir(&ws).unwrap().count(), 1);
    assert!(!ws.join(".git/gtd-handoff.lock").exists());
    for (k, v) in [
        ("user.name", "Test"),
        ("user.email", "test@example.com"),
        ("commit.gpgsign", "false"),
        ("core.hooksPath", ".git/hooks"),
    ] {
        git(&ws, &["config", k, v]);
    }
    fs::write(ws.join("other"), "pending").unwrap();
    git(&ws, &["add", "other"]);
    success(handoff(&a, &ws, &["one"]));
    let rel = git(&ws, &["show", "--format=", "--name-only", "HEAD"]);
    assert!(rel.starts_with("handoffs/alpha/") && rel.ends_with(".md"));
    let path = ws.join(&rel);
    let original = fs::read_to_string(&path).unwrap();
    assert!(success(handoff(&a, &ws, &["one"])).contains("false"));
    let duplicate = success(cli(&a, &ws, &["fresh", "one"]));
    assert!(duplicate.contains("false") && duplicate.contains("gtd resume"));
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
    assert!(!success(handoff(&a, &ws, &["--limit", "2"])).contains("one"));
    let older = path.with_file_name("2000-01-01.md");
    fs::write(older, original.replace("one", "historic")).unwrap();
    assert!(!success(handoff(&a, &ws, &["--days", "1"])).contains("historic"));
    assert!(success(handoff(&a, &ws, &["--days", "2"])).contains("historic"));
    assert!(success(handoff(&a, &ws, &["--limit", "5"])).contains("historic"));
    success(cli(&b, &ws, &["add", "beta task"]));
    assert!(success(cli(&b, &ws, &["resume", "-p", "beta"])).contains("beta task"));
    assert!(!success(cli(&a, &ws, &[])).contains("beta task"));
    success(handoff(&a, &ws, &["-p", "beta", "external update"]));
    assert!(success(cli(&b, &ws, &["resume"])).contains("external update"));
    assert!(success(handoff(&a, &ws, &["-p", "beta", "--limit", "1"])).contains("external update"));
    assert!(!success(handoff(&a, &ws, &["--days", "1"])).contains("external update"));
    let legacy = handoff(&a, &ws, &["-p", "beta"]);
    assert!(String::from_utf8_lossy(&legacy.stderr).contains("gtd resume"));
    assert_eq!(
        success(legacy),
        success(cli(&a, &ws, &["resume", "-p", "beta", "--handoffs-only"]))
    );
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
