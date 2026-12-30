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

    let task = success(cli(&repo, &ws, &["ask", "check changes"]));
    let id = task_id(&task);
    let write_out = success(cli(&repo, &ws, &["update", id, "--start", "baseline"]));
    assert!(write_out.contains(&head0));
    assert!(write_out.contains("\"branch\": \"main\""));
    assert!(write_out.contains("\"dirty\": false"));

    assert_eq!(git(&repo, &["status", "--porcelain"]), status_before);
    assert_eq!(snapshot_tree(&repo.join(".git")), dot_git_before);

    // Dirty working tree sets dirty=true without mutating target repo.
    fs::write(repo.join("untracked.tmp"), "wip").unwrap();
    let dirty_status_before = git(&repo, &["status", "--porcelain"]);
    let dirty_git_before = snapshot_tree(&repo.join(".git"));
    let dirty_write = success(cli(&repo, &ws, &["update", id, "--release", "dirty"]));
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

    let task = success(cli(&repo, &ws, &["ask", "inspect missing revision"]));
    let id = task_id(&task);
    success(cli(&repo, &ws, &["update", id, "--start"]));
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
    success(plain(&outer, &["ask", "outer-only"]));
    assert!(success(plain(&leaf, &["tasks"])).contains("outer-only"));
    success(plain(
        &outer,
        &["init", "--dir", "--name", "book", "drafts"],
    ));
    assert!(!success(plain(&leaf, &["tasks"])).contains("outer-only"));
    let task = success(plain(&leaf, &["ask", "write"]));
    let id = task_id(&task);
    let start = success(plain(&leaf, &["update", id, "--start", "working"]));
    assert!(start.contains("\"anchor\": null"));
    success(plain(
        &leaf,
        &["update", id, "--release", "finish the draft"],
    ));
    assert!(success(plain(&leaf, &["--open"])).contains(id));
    assert_eq!(
        success(plain(&leaf, &[])),
        success(plain(&leaf, &["tasks"]))
    );
    assert!(!success(plain(&base, &["repos"])).contains("\"valid\": false"));
    assert_eq!(snapshot_tree(&outer), before);
    git(&inner, &["init", "-q"]);
    let upgraded = success(cli(&leaf, &ws, &["update", id, "--start", "now tracked"]));
    assert!(upgraded.contains("\"anchor\": {") && upgraded.contains("\"book\""));
    let shown = success(cli(&inner, &ws, &["show", id]));
    assert!(shown.contains("finish the draft") && shown.contains("now tracked"));
    success(cli(&leaf, &ws, &["close", id]));
    assert!(!success(cli(&leaf, &ws, &[])).contains(id));
    git(&leaf, &["init", "-q"]);
    assert!(success(cli(&leaf, &ws, &["ask", "nested"])).contains("\"chapter\""));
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
    let task = success(cli(&link, &ws, &["ask", "private draft"]));
    let id = task_id(&task);
    let saved = success(cli(&link, &ws, &["update", id, "--start", "notes"]));
    assert!(saved.contains("\"docs\"") && saved.contains("\"anchor\": null"));
    fs::remove_file(&link).unwrap();
    symlink(&other, &link).unwrap();
    assert!(success(cli(&link, &ws, &["ask", "other task"])).contains("\"other\""));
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
    let plugin = run(&["ask", "plugin"]);
    let plugin = task_id(&plugin);
    run(&["update", plugin, "--start", "checked plugin paths"]);
    run(&["update", plugin, "--release", "verify loader"]);
    for _ in 0..6 {
        let done = run(&["ask", "compiler"]);
        run(&["close", task_id(&done)]);
    }
    let ui = run(&["ask", "layout"]);
    let ui = task_id(&ui);
    run(&["update", ui, "--start", "narrow screen"]);
    let active = run(&[]);
    assert_eq!(active, run(&["tasks"]));
    assert!(active.contains(plugin) && active.contains(ui));
    assert!(!active.contains("compiler") && !active.contains("verify loader"));
    assert!(run(&["--all"]).contains("compiler"));
    assert!(!run(&["--open"]).contains(ui));
    run(&["update", ui, "--release", "check grid"]);
    assert!(run(&["--open"]).contains(ui));
    let detail = run(&["show", plugin]);
    assert!(detail.contains("checked plugin paths") && detail.contains("verify loader"));
    assert!(!detail.contains("check grid"));
    for args in [
        &["handoff", "ignored"][..],
        &["resume"],
        &["fresh", "ignored"],
        &["ask", "--project", "other", "ignored"],
        &["close", ui, "--done"],
        &["tasks", "--open", "--all"],
    ] {
        assert!(!cli(&project, &ws, args).status.success(), "{args:?}");
    }
    assert!(!ws.join("handoffs").exists());
    assert!(run(&["--open"]).contains(ui));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn coordinator_works_locally_and_routes_blind() {
    let base = unique_tmp("coordinator");
    let ws = base.join("workspace");
    let hq = base.join("hq");
    let a = base.join("client");
    let b = base.join("backend");
    for dir in [&hq, &a, &b] {
        fs::create_dir_all(dir).unwrap();
        success(cli(dir, &ws, &["init", "--dir"]));
    }
    fs::write(ws.join("config.toml"), "[policy]\nadmin_repos = [\"hq\"]\n").unwrap();
    let admin = |args: &[&str]| success(cli(&hq, &ws, args));
    assert!(admin(&["--help"]).contains("Coordinator Mode"));
    let local = admin(&["ask", "manage rollout", "--body", "local plan"]);
    let local = task_id(&local);
    assert!(admin(&["show", local]).contains("local plan"));
    admin(&["update", local, "--start", "start"]);
    admin(&["update", local, "--release", "check targets"]);
    admin(&["close", local, "--result", "verified"]);
    assert!(admin(&["show", local]).contains("verified"));
    let task = success(cli(
        &a,
        &ws,
        &["ask", "route login", "--body", "private notes"],
    ));
    let id = task_id(&task);
    let board = admin(&["tasks", "-A"]);
    assert!(board.contains(id) && !board.contains("private notes"));
    for command in ["show", "update", "close"] {
        assert!(!cli(&hq, &ws, &[command, id]).status.success());
        assert!(!cli(&hq, &ws, &[command, id, "-A"]).status.success());
    }
    let export = base.join("export");
    assert!(!cli(
        &hq,
        &ws,
        &["show", id, "--export", export.to_str().unwrap()]
    )
    .status
    .success());
    assert!(!export.exists());
    for args in [
        vec!["forward", id, "hq"],
        vec!["forward", id, "backend", "hq"],
    ] {
        assert!(!cli(&hq, &ws, &args).status.success());
    }
    assert!(success(cli(&a, &ws, &["show", id])).contains("private notes"));
    let routed = admin(&["forward", id, "backend", "--reply"]);
    assert!(!routed.contains("private notes"));
    let id = task_id(&routed);
    let sent = admin(&["--sent"]);
    assert!(sent.contains(id) && !sent.contains("private notes") && !sent.contains("thread"));
    assert!(!cli(&hq, &ws, &["--sent", "client"]).status.success());
    assert!(success(cli(&b, &ws, &["show", id])).contains("private notes"));
    success(cli(&b, &ws, &["close", id, "--result", "fixed"]));
    let replies = admin(&["--open"]);
    let reply = task_id(&replies);
    assert!(admin(&["show", reply]).contains("fixed"));
    admin(&["close", reply]);
    assert!(!cli(&b, &ws, &["tasks", "-A"]).status.success());
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn all_destinations_must_be_registered_before_dispatch() {
    let base = unique_tmp("registered");
    let ws = base.join("ws");
    let source = base.join("source");
    let dest = base.join("dest");
    let inbox = base.join("inbox");
    for dir in [&source, &dest, &inbox] {
        fs::create_dir_all(dir).unwrap();
        success(cli(dir, &ws, &["init", "--dir"]));
    }
    let run = |args: &[&str]| success(cli(&source, &ws, args));
    let reject = |args: &[&str]| {
        let out = cli(&source, &ws, args);
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(
            !out.status.success() && err.contains("not_found") && err.contains("is not registered"),
            "{args:?}: {err}"
        );
    };
    reject(&["ask", "-p", "global", "unregistered"]);
    reject(&["ask", "-p", "typo", "bad", "--attach", "absent-file"]);
    reject(&["ask", "first", "--reply-to", "inbox", "--reply-to", "typo"]);
    assert_eq!(run(&[]).trim(), "[]");
    let created = run(&["ask", "route me", "--reply-to", "inbox"]);
    let id = task_id(&created);
    let before = run(&["show", id]);
    reject(&["forward", id, "typo"]);
    reject(&["forward", id, "dest", "typo"]);
    reject(&[
        "forward",
        id,
        "dest",
        "--reply-to",
        "source",
        "--reply-to",
        "typo",
    ]);
    assert_eq!(run(&["show", id]), before);
    assert_eq!(success(cli(&dest, &ws, &[])).trim(), "[]");
    let routed = run(&["forward", id, "dest", "--reply"]);
    let id = task_id(&routed);
    fs::write(
        ws.join("config.toml"),
        "[policy]\nadmin_repos = [\"source\"]\n",
    )
    .unwrap();
    let offline = base.join("offline");
    fs::rename(&inbox, &offline).unwrap();
    assert!(!cli(&source, &ws, &["remove", "inbox"]).status.success());
    assert!(run(&["repos"]).contains("\"inbox\""));
    success(cli(&dest, &ws, &["close", id, "--result", "verified"]));
    fs::rename(&offline, &inbox).unwrap();
    assert!(success(cli(&inbox, &ws, &[])).contains("route me"));
    assert!(run(&[]).contains("route me"));
    fs::remove_dir_all(&dest).unwrap();
    assert!(!cli(&source, &ws, &["remove", "dest"]).status.success());
    assert!(run(&["repos"]).contains("\"dest\""));
    let named = base.join("named");
    fs::create_dir(&named).unwrap();
    success(cli(&named, &ws, &["init", "--dir", "--name", "global"]));
    run(&["ask", "-p", "global", "ordinary alias"]);
    assert!(success(cli(&named, &ws, &[])).contains("ordinary alias"));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn removal_is_explicit_scoped_and_preserves_shared_files() {
    let base = unique_tmp("remove");
    let ws = base.join("ws");
    let a = base.join("alpha");
    let b = base.join("beta");
    for dir in [&a, &b] {
        fs::create_dir_all(dir).unwrap();
        success(cli(dir, &ws, &["init", "--dir"]));
    }
    fs::write(a.join("spec"), "shared").unwrap();
    fs::write(a.join("result"), "private").unwrap();
    let before = snapshot_tree(&a);
    let task = success(cli(&a, &ws, &["ask", "alpha work", "--attach", "spec"]));
    let id = task_id(&task);
    success(cli(&a, &ws, &["update", id, "--start", "private progress"]));
    success(cli(&a, &ws, &["close", id, "--attach", "result"]));
    let shared = success(cli(
        &b,
        &ws,
        &[
            "ask",
            "keep",
            "--attach",
            "../alpha/spec",
            "--reply-to",
            "alpha",
        ],
    ));
    let other = task_id(&shared);
    success(cli(&b, &ws, &["update", other, "--start", "still working"]));
    assert!(!cli(&a, &ws, &["remove", "alpha", "--with-tasks"])
        .status
        .success());
    fs::write(
        ws.join("config.toml"),
        "[policy]\nadmin_repos = [\"alpha\"]\n",
    )
    .unwrap();
    let run = |args: &[&str]| success(cli(&a, &ws, args));
    let outbound = run(&["ask", "-p", "beta", "request without subscription"]);
    let outbound_id = task_id(&outbound);
    let original = snapshot_tree(&ws);
    for args in [
        vec!["remove"],
        vec!["remove", "alpha"],
        vec!["remove", "alpha", "beta"],
        vec!["remove", "missing"],
        vec!["remove", "beta", "--with-tasks"],
        vec!["remove", "--auto"],
        vec!["prune"],
    ] {
        assert!(!cli(&a, &ws, &args).status.success(), "{args:?}");
        assert_eq!(snapshot_tree(&ws), original);
    }
    assert!(run(&["remove", "alpha", "--with-tasks"]).contains("\"removed_tasks\": 1"));
    assert_eq!(snapshot_tree(&a), before);
    assert!(!ws.join(format!("progress/{id}.md")).exists());
    assert_eq!(fs::read_dir(ws.join("attachments")).unwrap().count(), 1);
    assert!(success(cli(&b, &ws, &["show", other, "--export", "out"])).contains("still working"));
    assert_eq!(fs::read_to_string(b.join("out/spec")).unwrap(), "shared");
    assert!(!success(cli(&b, &ws, &["repos"])).contains("alpha"));
    success(cli(&a, &ws, &["init", "--dir"]));
    assert!(!cli(&b, &ws, &["ask", "--back", outbound_id, "old route?"])
        .status
        .success());
    assert!(success(cli(&b, &ws, &["--open"])).contains(outbound_id));
    success(cli(&b, &ws, &["close", other]));
    assert_eq!(run(&["--all"]).trim(), "[]");
    assert!(run(&["remove", "alpha"]).contains("\"removed_tasks\": 0"));
    assert_eq!(snapshot_tree(&a), before);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn close_is_final_even_under_contention() {
    let base = unique_tmp("final");
    let ws = base.join("workspace");
    let dir = base.join("project");
    fs::create_dir_all(&dir).unwrap();
    let run = |args: &[&str]| success(cli(&dir, &ws, args));
    run(&["init", "--dir"]);
    fs::write(dir.join("proof.txt"), "original").unwrap();
    let check_error = |out: Output| {
        assert!(!out.status.success());
        assert!(String::from_utf8(out.stderr)
            .unwrap()
            .contains("already_closed"));
    };
    for flag in [None, Some("--reject"), Some("--blocked")] {
        let added = run(&["ask", "final"]);
        let id = task_id(&added);
        let mut args = vec!["close", id, "--result", "first", "--attach", "proof.txt"];
        args.extend(flag);
        run(&args);
        let before = run(&["show", id]);
        check_error(cli(&dir, &ws, &args));
        check_error(cli(
            &dir,
            &ws,
            &["close", id, "--reject", "--result", "second"],
        ));
        assert_eq!(run(&["show", id]), before);
    }
    let added = run(&["ask", "race"]);
    let id = task_id(&added);
    let close = |result: &str| cli(&dir, &ws, &["close", id, "--result", result]);
    std::thread::scope(|scope| {
        let first = scope.spawn(|| close("first"));
        let second = close("second");
        let first = first.join().unwrap();
        assert_ne!(first.status.success(), second.status.success());
        check_error(if first.status.success() {
            second
        } else {
            first
        });
    });
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn list_uses_log_time_without_rewriting_index() {
    use std::time::{Duration, SystemTime};
    let base = unique_tmp("report");
    let ws = base.join("workspace");
    let dir = base.join("project");
    fs::create_dir_all(&dir).unwrap();
    let run = |args: &[&str]| success(cli(&dir, &ws, args));
    let list = || success(cli_plain(&dir, &ws, &["tasks"]));
    run(&["init", "--dir"]);
    let added = run(&["ask", "report"]);
    let id = task_id(&added);
    run(&["update", id, "--start", "start"]);
    let index = ws.join("TASKS.md");
    let before = fs::read(&index).unwrap();
    let log = ws.join("progress").join(format!("{id}.md"));
    fs::File::options()
        .write(true)
        .open(&log)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(7500))
        .unwrap();
    assert!(list().contains("last report 2h"));
    run(&["update", id, "next"]);
    let fresh = list();
    assert!(fresh.contains("last report ") && !fresh.contains("last report 2h"));
    assert_eq!(fs::read(index).unwrap(), before);
    fs::remove_file(log).unwrap();
    assert!(list().contains(", updated "));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn clarification_returns_only_to_the_direct_sender() {
    let base = unique_tmp("clarification");
    let ws = base.join("workspace");
    let a = base.join("requester");
    let hq = base.join("coordinator");
    let b = base.join("worker");
    for dir in [&a, &hq, &b] {
        fs::create_dir_all(dir).unwrap();
        success(cli(dir, &ws, &["init", "--dir"]));
    }
    fs::write(
        ws.join("config.toml"),
        "[policy]\nadmin_repos = [\"coordinator\"]\n",
    )
    .unwrap();
    let admin = |args: &[&str]| success(cli(&hq, &ws, args));
    let worker = |args: &[&str]| success(cli(&b, &ws, args));
    fs::write(a.join("spec"), "shared inputs").unwrap();
    let request = success(cli(
        &a,
        &ws,
        &[
            "ask",
            "-p",
            "coordinator",
            "Support operator",
            "--reply",
            "--attach",
            "spec",
        ],
    ));
    let id = task_id(&request);
    assert!(admin(&["show", id]).contains("\"from\": \"requester\""));
    admin(&["update", id, "--start", "private routing note"]);
    let original = admin(&["show", id]);
    let copy = admin(&["forward", id, "worker"]);
    let child = task_id(&copy);
    assert_ne!(child, id);
    let details = worker(&["show", child, "--export", "out"]);
    assert_eq!(fs::read(b.join("out/spec")).unwrap(), b"shared inputs");
    for hidden in [
        "\"from\"",
        "coordinator",
        "requester",
        "private routing note",
        "\"thread\"",
    ] {
        assert!(!details.contains(hidden), "{details}");
    }
    assert!(!cli(&hq, &ws, &["ask", "--back", child, "other project"])
        .status
        .success());
    let blank = cli(&b, &ws, &["ask", "--back", child, "  "]);
    assert!(!blank.status.success());
    assert!(String::from_utf8(blank.stderr)
        .unwrap()
        .contains("\"code\": \"invalid_argument\""));
    let question = ["ask", "--back", child, "Dynamic shapes?"];
    assert_eq!(success(cli_plain(&b, &ws, &question)),
        "Question submitted.\nTask returned to the requester for reconsideration.\nNo further action required.\n");
    assert!(worker(&["show", child]).contains("\"status\": \"blocked\""));
    assert!(!cli(&b, &ws, &question).status.success());
    assert_eq!(admin(&["show", id]), original);
    let pending = admin(&["--open"]);
    assert_eq!(pending.matches("[Clarification requested]").count(), 1);
    let feedback = admin(&["show", task_id(&pending), "--export", "returned"]);
    assert_eq!(
        fs::read(hq.join("returned/spec")).unwrap(),
        b"shared inputs"
    );
    assert!(feedback.contains("Original request\\nSupport operator"));
    assert!(feedback.contains("Dynamic shapes?") && feedback.contains("\"from\": \"worker\""));
    assert!(feedback.contains(&format!("\"thread\": \"{id}\"")));
    assert_eq!(success(cli(&a, &ws, &[])).trim(), "[]");

    admin(&["update", id, "--release", "private handoff"]);
    let extra = admin(&["forward", id, "worker", "--no-inherit-reply", "--reply"]);
    let next = task_id(&extra);
    assert_ne!(next, child);
    assert!(worker(&["show", next]).contains("\"progress\": []"));
    worker(&["close", next, "--result", "complete"]);
    assert!(admin(&["--open"]).contains("[reply]"));
    assert_eq!(success(cli(&a, &ws, &[])).trim(), "[]");
    let local = worker(&["ask", "local task"]);
    let error = cli(&b, &ws, &["ask", "--back", task_id(&local), "why?"]);
    assert!(!error.status.success());
    assert!(String::from_utf8(error.stderr)
        .unwrap()
        .contains("\"code\": \"no_external_requester\""));
    assert!(worker(&["--open"]).contains("local task"));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn worker_can_recover_request_inputs_without_execution_history() {
    let base = unique_tmp("returned-inputs");
    let ws = base.join("workspace");
    let a = base.join("client");
    let b = base.join("backend");
    for dir in [&a, &b] {
        fs::create_dir_all(dir).unwrap();
        success(cli(dir, &ws, &["init", "--dir"]));
    }
    fs::write(a.join("schema"), "v1").unwrap();
    let title = "x".repeat(256);
    let request = success(cli(
        &a,
        &ws,
        &[
            "ask",
            "-p",
            "backend",
            &title,
            "--body",
            "spec v1\nsecond line",
            "--attach",
            "schema",
        ],
    ));
    let id = task_id(&request);
    fs::remove_file(a.join("schema")).unwrap();
    success(cli(&b, &ws, &["update", id, "--start", "private attempt"]));
    success(cli(&b, &ws, &["ask", "--back", id, "which version?"]));
    let pending = success(cli(&a, &ws, &["--open"]));
    let feedback = success(cli_plain(
        &a,
        &ws,
        &["show", task_id(&pending), "--export", "returned"],
    ));
    assert!(
        feedback.contains(&format!(
            "Question\nwhich version?\n\nOriginal request\n{title}\n\nspec v1\nsecond line"
        )),
        "{feedback}"
    );
    assert!(!feedback.contains("private attempt") && !feedback.contains("backend"));
    assert_eq!(fs::read(a.join("returned/schema")).unwrap(), b"v1");
    assert_eq!(fs::read_dir(ws.join("attachments")).unwrap().count(), 1);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn responses_end_the_exchange_and_local_work_stays_on_one_task() {
    let base = unique_tmp("response-kind");
    let ws = base.join("workspace");
    let a = base.join("client");
    let b = base.join("backend");
    for dir in [&a, &b] {
        fs::create_dir_all(dir).unwrap();
        success(cli(dir, &ws, &["init", "--dir"]));
    }
    let client = |args: &[&str]| success(cli(&a, &ws, args));
    let backend = |args: &[&str]| success(cli(&b, &ws, args));
    let reject = |args: &[&str], code: &str| {
        let before = snapshot_tree(&ws);
        let out = cli(&a, &ws, args);
        assert!(!out.status.success());
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(err.contains(&format!("\"code\": \"{code}\"")), "{err}");
        assert_eq!(snapshot_tree(&ws), before);
        err
    };
    for action in ["question", "done", "blocked", "rejected"] {
        // A user-supplied prefix cannot change a request's kind.
        let sent = client(&[
            "ask",
            "-p",
            "backend",
            "[Clarification requested] API",
            "--reply",
        ]);
        assert!(sent.contains("\"kind\": \"request\""));
        let id = task_id(&sent);
        match action {
            "question" => backend(&["ask", "--back", id, "Which version?"]),
            "done" => backend(&["close", id]),
            "blocked" => backend(&["close", id, "--blocked"]),
            _ => backend(&["close", id, "--reject"]),
        };
        let pending = client(&["--open"]);
        assert_eq!(pending.matches("\"kind\": \"response\"").count(), 1);
        let response = task_id(&pending);
        client(&["update", response, "--start", "reviewing"]);
        assert!(client(&["show", response]).contains("\"kind\": \"response\""));
        let err = reject(
            &["ask", "--back", response, "v2 please"],
            "response_cannot_ask_back",
        );
        assert!(err.contains("gtd ask -p"));
        client(&["close", response]);
        assert_eq!(backend(&[]).trim(), "[]");
    }
    reject(&["ask", "local", "--reply"], "local_reply_not_allowed");
    reject(
        &["ask", "local", "--reply-to", "client"],
        "local_reply_not_allowed",
    );
    let local = client(&["ask", "local"]);
    let id = task_id(&local);
    client(&["update", id, "--start", "first attempt"]);
    let err = reject(&["ask", "--back", id, "why?"], "no_external_requester");
    assert!(err.contains("update") && err.contains("--release"));
    client(&["update", id, "--release", "next check"]);
    let details = client(&["show", id]);
    assert!(details.contains("first attempt") && details.contains("next check"));
    assert_eq!(task_id(&client(&["--open"])), id);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn updates_append_and_only_explicit_transitions_change_the_index() {
    let base = unique_tmp("update");
    let ws = base.join("workspace");
    let dir = base.join("project");
    fs::create_dir_all(&dir).unwrap();
    let run = |args: &[&str]| success(cli(&dir, &ws, args));
    run(&["init", "--dir"]);
    let added = run(&["ask", "review"]);
    let id = task_id(&added);
    let index = || fs::read(ws.join("TASKS.md")).unwrap();
    let log = || fs::read(ws.join("progress").join(format!("{id}.md"))).unwrap();
    let open = index();
    let note = run(&["update", id, "first", "--by", "alice"]);
    assert!(note.contains("\"status\": \"open\"") && note.contains("\"owner\": null"));
    let initial = log();
    run(&["update", id, "--release", "still available"]);
    assert_eq!(open, index());
    assert!(log().starts_with(&initial));
    let start = run(&["update", id, "--start", "--by", "alice"]);
    assert!(start.contains("\"started\": true"));
    let active = index();
    let before = log();
    run(&["update", id, "--by", "bob", "second"]);
    let repeated = run(&["update", id, "--start", "--by", "bob"]);
    assert!(repeated.contains("\"owner\": \"alice\"") && repeated.contains("\"started\": false"));
    assert_eq!(active, index());
    assert!(log().starts_with(&before));
    let before = log();
    for args in [
        &["update", id, "--start", "--release"][..],
        &["progress", id, "legacy"],
    ] {
        assert!(!cli(&dir, &ws, args).status.success());
    }
    assert_eq!(before, log());
    assert_eq!(active, index());
    let released = run(&["update", id, "--release", "next check"]);
    assert!(released.contains("\"status\": \"open\"") && released.contains("\"owner\": null"));
    let history = run(&["show", id]);
    assert_eq!(history.matches("\"event\": \"start\"").count(), 1);
    assert_eq!(history.matches("\"event\": \"release\"").count(), 1);
    assert_eq!(history.matches("\"event\": \"progress\"").count(), 3);
    run(&["close", id]);
    let closed = log();
    assert!(!cli(&dir, &ws, &["update", id, "late"]).status.success());
    assert_eq!(closed, log());
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn update_retries_report_previous_time_without_refreshing_activity() {
    let base = unique_tmp("update-retry");
    let ws = base.join("workspace");
    let dir = base.join("project");
    fs::create_dir_all(&dir).unwrap();
    let run = |args: &[&str]| success(cli(&dir, &ws, args));
    run(&["init", "--dir"]);
    let added = run(&["ask", "review"]);
    let id = task_id(&added);
    let path = ws.join("progress").join(format!("{id}.md"));
    let index = || fs::read(ws.join("TASKS.md")).unwrap();
    let open = index();
    for args in [
        &["update", id][..],
        &["update", id, "  "],
        &["update", id, "--stdin"],
    ] {
        let out = cli(&dir, &ws, args);
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("invalid_argument"));
    }
    let fresh = run(&["update", id, "--release"]);
    assert!(fresh.contains("\"previous_update_at\": \""));
    assert!(!path.exists());
    assert_eq!(open, index());
    for (flag, expected) in [
        ("--start", "already started"),
        ("--release", "already open"),
    ] {
        run(&["update", id, flag, "--by", "alice"]);
        run(&["update", id, "checkpoint"]);
        // Give the last note a distinct timestamp in the isolated fixture.
        let log = fs::read_to_string(&path).unwrap();
        let pos = log.rfind("gtd-progress at=").unwrap() + "gtd-progress at=".len();
        let old = "2025-03-04T05:06:07Z";
        let mut fixture = log;
        fixture.replace_range(pos..pos + old.len(), old);
        fs::write(&path, &fixture).unwrap();
        let before = index();
        let out = cli_plain(&dir, &ws, &["update", id, flag, "--by", "bob"]);
        assert!(out.stderr.is_empty());
        let text = success(out);
        assert!(
            text.contains(expected) && text.contains(old) && !text.contains("alice"),
            "{text}"
        );
        let json = run(&["update", id, flag]);
        assert!(json.contains("\"already_in_state\": true") && json.contains("\"entry\": null"));
        assert_eq!(fs::read_to_string(&path).unwrap(), fixture);
        let with_note = run(&["update", id, flag, "new evidence"]);
        assert!(with_note.contains(&format!("\"previous_update_at\": \"{old}\"")));
        assert!(with_note.contains("\"event\": \"progress\""));
        assert_eq!(index(), before);
        let after = fs::read_to_string(&path).unwrap();
        assert!(after.starts_with(&fixture) && after.ends_with("new evidence\n"));
    }
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn sent_lists_only_direct_requests_and_preserves_recipient_privacy() {
    let base = unique_tmp("sent");
    let ws = base.join("workspace");
    let [a, b, c, d] = ["client", "api", "web", "ios"].map(|name| base.join(name));
    for dir in [&a, &b, &c, &d] {
        fs::create_dir_all(dir).unwrap();
        success(cli(dir, &ws, &["init", "--dir"]));
    }
    let client = |args: &[&str]| success(cli(&a, &ws, args));
    let api = |args: &[&str]| success(cli(&b, &ws, args));
    client(&["ask", "local"]);
    api(&["ask", "-p", "client", "incoming"]);
    let request = client(&[
        "ask",
        "-p",
        "api",
        "login",
        "--body",
        "private body",
        "--reply",
    ]);
    let id = task_id(&request);
    let follow = api(&["forward", id, "web"]);
    let downstream = task_id(&follow);
    let source = client(&["ask", "interfaces"]);
    client(&["forward", task_id(&source), "web", "ios"]);
    api(&["update", id, "--start", "--by", "alice", "private progress"]);
    let sent = client(&["--sent"]);
    assert_eq!(sent.matches("\"id\":").count(), 3);
    assert!(sent.contains(id) && sent.contains("in_progress") && !sent.contains(downstream));
    for hidden in [
        "local",
        "incoming",
        "alice",
        "private",
        "owner",
        "updated_at",
        "attachment",
        "thread",
        "from",
        "body",
        "result",
        "reply_to",
    ] {
        assert!(!sent.contains(hidden), "{hidden}: {sent}");
    }
    let text = success(cli_plain(&a, &ws, &["--sent"]));
    assert!(text.contains("[@]") && text.contains("@api") && text.contains("login"));
    assert!(!text.contains("alice") && !text.contains("last report") && !text.contains("+body"));
    assert_eq!(
        client(&["tasks", "--sent", "--open"])
            .matches("\"id\":")
            .count(),
        2
    );
    assert!(!client(&["--sent", "--open"]).contains(id));
    assert_eq!(
        client(&["--sent", "--limit", "1", "--offset", "1"])
            .matches("\"id\":")
            .count(),
        1
    );
    assert!(!client(&[]).contains(id));
    for args in [
        &["--sent", "api"][..],
        &["--sent", "-A"],
        &["--sent", "--thread", id],
        &["show", id],
        &["update", id, "note"],
        &["close", id],
    ] {
        assert!(!cli(&a, &ws, args).status.success());
    }
    assert!(!cli(&base, &ws, &["--sent"]).status.success());
    api(&["close", id, "--result", "private result"]);
    assert!(!client(&["--sent"]).contains(id));
    let all = client(&["--sent", "--all"]);
    assert!(all.contains(id) && all.contains("\"done\"") && !all.contains("result"));
    let api_sent = api(&["--sent", "--all"]);
    assert!(api_sent.contains(downstream) && !api_sent.contains("[reply]"));
    assert_eq!(api_sent.matches("\"id\":").count(), 2);
    assert_eq!(success(cli(&c, &ws, &["--sent", "--all"])).trim(), "[]");
    fs::remove_dir_all(base).unwrap();
}
