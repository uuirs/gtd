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

fn task_id(json: &str) -> &str {
    json.split_once("\"id\": \"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap()
}

#[test]
fn code_anchor_since_commits_file_cap_and_readonly_target() {
    let tmp = unique_tmp("progress-anchor");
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

    // Verify target repo is strictly read-only during progress writes.
    let status_before = git(&repo, &["status", "--porcelain"]);
    let dot_git_before = snapshot_tree(&repo.join(".git"));

    let task = success(cli(&repo, &ws, &["add", "check changes"]));
    let id = task_id(&task);
    let write_out = success(cli(&repo, &ws, &["progress", id, "baseline"]));
    assert!(write_out.contains(&head0));
    assert!(write_out.contains("\"branch\": \"main\""));
    assert!(write_out.contains("\"dirty\": false"));

    assert_eq!(git(&repo, &["status", "--porcelain"]), status_before);
    assert_eq!(snapshot_tree(&repo.join(".git")), dot_git_before);

    // Dirty working tree sets dirty=true without mutating target repo.
    fs::write(repo.join("untracked.tmp"), "wip").unwrap();
    let dirty_status_before = git(&repo, &["status", "--porcelain"]);
    let dirty_git_before = snapshot_tree(&repo.join(".git"));
    let dirty_write = success(cli(&repo, &ws, &["progress", id, "--release", "dirty"]));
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

    let dot_git_before_show = snapshot_tree(&repo.join(".git"));
    let shown_json = success(cli(&repo, &ws, &["show", id]));
    assert_eq!(snapshot_tree(&repo.join(".git")), dot_git_before_show);

    assert!(shown_json.contains("\"status\": \"ok\""));
    assert!(shown_json.contains("\"commits\": 2"));
    assert!(shown_json.contains("\"changed_files_total\": 12"));
    assert!(shown_json.contains("\"truncated\": true"));
    assert!(shown_json.contains("f00.txt"));
    assert!(shown_json.contains("f09.txt"));
    assert!(!shown_json.contains("f10.txt"));

    let shown_text = success(cli_plain(&repo, &ws, &["show", id]));
    assert!(shown_text.contains(&head0[..7]));
    assert!(shown_text.contains("since: 2 commits"));
    assert!(shown_text.contains("(+2 more)"));

    fs::remove_dir_all(tmp).unwrap();
}

#[test]
fn missing_anchor_commit_reports_unknown() {
    let tmp = unique_tmp("progress-unknown");
    let ws = tmp.join("workspace");
    let repo = tmp.join("repo");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&ws).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    configure_git(&repo);
    fs::write(repo.join("a.txt"), "1").unwrap();
    git(&repo, &["add", "a.txt"]);
    git(&repo, &["commit", "-q", "-m", "c1"]);

    let task = success(cli(&repo, &ws, &["add", "inspect missing revision"]));
    let id = task_id(&task);
    success(cli(&repo, &ws, &["progress", id]));
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let log = ws.join("progress").join(format!("{id}.md"));
    let data = fs::read_to_string(&log).unwrap();
    fs::write(
        log,
        data.replace(&head, "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef"),
    )
    .unwrap();

    let json_out = success(cli(&repo, &ws, &["show", id]));
    assert!(json_out.contains("\"status\": \"unknown\""));
    assert!(json_out.contains("\"commits\": null"));

    let text_out = success(cli_plain(&repo, &ws, &["show", id]));
    assert!(text_out.contains("deadbee (main, clean) | since: unknown"));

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
    let id = task_id(&task);
    let start = success(plain(&leaf, &["progress", id, "working"]));
    assert!(start.contains("\"anchor\": null"));
    success(plain(
        &leaf,
        &["progress", id, "--release", "finish the draft"],
    ));
    assert!(success(plain(&leaf, &["--open"])).contains(id));
    assert_eq!(
        success(plain(&leaf, &[])),
        success(plain(&leaf, &["tasks"]))
    );
    assert!(!success(plain(&base, &["repos"])).contains("\"valid\": false"));
    assert_eq!(snapshot_tree(&outer), before);
    git(&inner, &["init", "-q"]);
    let upgraded = success(cli(&leaf, &ws, &["progress", id, "now tracked"]));
    assert!(upgraded.contains("\"anchor\": {") && upgraded.contains("\"book\""));
    let shown = success(cli(&inner, &ws, &["show", id]));
    assert!(shown.contains("finish the draft") && shown.contains("now tracked"));
    success(cli(&leaf, &ws, &["close", id]));
    assert!(!success(cli(&leaf, &ws, &[])).contains(id));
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
    let task = success(cli(&link, &ws, &["add", "private draft"]));
    let id = task_id(&task);
    let saved = success(cli(&link, &ws, &["progress", id, "notes"]));
    assert!(saved.contains("\"docs\"") && saved.contains("\"anchor\": null"));
    fs::remove_file(&link).unwrap();
    symlink(&other, &link).unwrap();
    assert!(success(cli(&link, &ws, &["add", "other task"])).contains("\"other\""));
    assert!(success(cli(&docs, &ws, &[])).contains("private draft"));
    fs::rename(&docs, repo.join("moved")).unwrap();
    symlink(&other, &docs).unwrap();
    assert!(!cli(&other, &ws, &["show", id]).status.success());
    assert!(success(cli(&base, &ws, &["repos"])).contains("\"valid\": false"));
    assert!(!success(cli(&docs, &ws, &[])).contains("private draft"));
    fs::rename(&repo, base.join("old")).unwrap();
    symlink(&other, &repo).unwrap();
    assert!(!cli(&repo, &ws, &["show", id]).status.success());
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn active_work_survives_unrelated_sessions() {
    let base = unique_tmp("active-work");
    let ws = base.join("workspace");
    let project = base.join("project");
    fs::create_dir_all(&project).unwrap();
    let run = |args: &[&str]| success(cli(&project, &ws, args));
    run(&["init", "--dir"]);
    let plugin = run(&["add", "plugin"]);
    let plugin = task_id(&plugin);
    run(&["progress", plugin, "checked plugin paths"]);
    run(&["progress", plugin, "--release", "verify loader"]);
    for _ in 0..6 {
        let done = run(&["add", "compiler"]);
        run(&["close", task_id(&done)]);
    }
    let ui = run(&["add", "layout"]);
    let ui = task_id(&ui);
    run(&["progress", ui, "narrow screen"]);
    let active = run(&[]);
    assert_eq!(active, run(&["tasks"]));
    assert!(active.contains(plugin) && active.contains(ui));
    assert!(!active.contains("compiler") && !active.contains("verify loader"));
    assert!(run(&["--all"]).contains("compiler"));
    assert!(!run(&["--open"]).contains(ui));
    run(&["progress", ui, "--release", "check grid"]);
    assert!(run(&["--open"]).contains(ui));
    let detail = run(&["show", plugin]);
    assert!(detail.contains("checked plugin paths") && detail.contains("verify loader"));
    assert!(!detail.contains("check grid"));
    for args in [
        &["handoff", "ignored"][..],
        &["resume"],
        &["fresh", "ignored"],
        &["add", "--project", "other", "ignored"],
        &["close", ui, "--done"],
        &["tasks", "--open", "--all"],
    ] {
        assert!(!cli(&project, &ws, args).status.success(), "{args:?}");
    }
    assert!(!ws.join("handoffs").exists());
    assert!(run(&["--open"]).contains(ui));
    fs::remove_dir_all(base).unwrap();
}
