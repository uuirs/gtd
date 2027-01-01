use std::process::Command;

#[test]
fn command_help_is_local_and_does_not_initialize_storage() {
    let root = std::env::temp_dir().join(format!("gtd-help-{}", std::process::id()));
    assert!(!root.exists());
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_gtd"))
            .arg("--root")
            .arg(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let global = run(&["--help"]);
    assert_eq!(global, run(&["help"]));
    let header = format!("gtd {} [Worker]", env!("CARGO_PKG_VERSION"));
    assert!(global.starts_with(&header));
    assert!(!global.contains("--root"));
    assert!(global.contains("List active tasks (default)"));
    assert!(!global.contains("handoff"));
    let ask = run(&["ask", "--help"]);
    assert_eq!(ask, run(&["help", "ask"]));
    assert_eq!(ask, run(&["ask", "-h"]));
    assert!(ask.contains("256") && ask.contains("--stdin") && !ask.contains("COMMANDS:"));
    let commands = global
        .split_once("COMMANDS:\n")
        .unwrap()
        .1
        .split_once("\nGLOBAL FLAGS:")
        .unwrap()
        .0;
    assert!(commands.contains("  ask "));
    for line in commands
        .lines()
        .filter(|line| line.starts_with("  ") && !line.starts_with("   "))
    {
        let name = line.split_whitespace().next().unwrap();
        let page = run(&[name, "--help"]);
        assert!(page.starts_with(&format!("{header}\ngtd {name}")));
        for hidden in [
            "--dir",
            "--name",
            "--rename",
            "--reply-to",
            "--no-inherit-reply",
            "--by",
        ] {
            assert!(!page.contains(hidden), "{name} exposed {hidden}");
        }
        assert_eq!(page, run(&["help", name]));
        assert!(!page.contains("--json"));
        if matches!(name, "repos" | "remove" | "show") {
            assert!(!page.contains("  gtd "));
        }
    }
    assert!(!root.exists());
}

#[test]
fn hidden_worker_flags_still_work_and_other_modes_document_them() {
    let base = std::env::temp_dir().join(format!("gtd-mode-help-{}", std::process::id()));
    let root = base.join("ws");
    for alias in ["worker", "other", "admin"] {
        std::fs::create_dir_all(base.join(alias)).unwrap();
    }
    let invoke = |dir: &str, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_gtd"))
            .current_dir(base.join(dir))
            .env("GTD_HUMAN", "1")
            .arg("--root")
            .arg(&root)
            .args(args)
            .output()
            .unwrap()
    };
    let run = |dir: &str, args: &[&str]| {
        let result = invoke(dir, args);
        assert!(result.status.success(), "{dir} {args:?} {result:?}");
        String::from_utf8(result.stdout).unwrap()
    };
    for alias in ["worker", "other", "admin"] {
        run(alias, &["init", "--dir", "--name", alias]);
    }
    run("worker", &["repos", "--rename", "other", "dest"]);
    run("worker", &["repos", "--grant-admin", "admin"]);
    let created = run("worker", &["--json", "ask", "local", "--reply-to", "dest"]);
    let id = created
        .split_once("\"id\": \"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    assert!(run(
        "worker",
        &["--json", "update", id, "--by", "tester", "note"]
    )
    .contains("tester"));
    run(
        "worker",
        &[
            "forward",
            id,
            "dest",
            "--no-inherit-reply",
            "--reply-to",
            "admin",
        ],
    );
    let check = |dir: &str, label: &str| {
        let header = format!("gtd {} [{label}]", env!("CARGO_PKG_VERSION"));
        let global = run(dir, &["--help"]);
        assert!(global.starts_with(&header));
        assert!(global.contains("--root <dir>"));
        for (cmd, flags) in [
            ("init", &["--dir", "--name"][..]),
            ("repos", &["--rename", "--grant-admin", "--revoke-admin"]),
            ("ask", &["--reply-to"]),
            ("forward", &["--no-inherit-reply", "--reply-to"]),
            ("update", &["--by"]),
        ] {
            let page = run(dir, &["help", cmd]);
            assert!(page.starts_with(&header));
            for flag in flags {
                assert!(page.contains(flag), "{label}: {page}");
                if cmd == "repos" {
                    assert!(page.lines().any(|line| line.trim_start().starts_with(flag)
                        && line.contains("Requires explicit user authorization.")));
                }
            }
        }
    };
    check("admin", "Admin");
    run("worker", &["repos", "--revoke-admin", "admin"]);
    assert!(run("admin", &["--help"]).contains("[Worker]"));
    for cmd in ["ask", "update", "forward", "repos"] {
        let args = if cmd == "repos" {
            vec![cmd, "bad"]
        } else {
            vec![cmd]
        };
        let out = invoke("worker", &args);
        assert!(!out.status.success());
        let err = String::from_utf8(out.stderr).unwrap();
        for flag in ["--by", "--reply-to", "--no-inherit-reply", "--rename"] {
            assert!(!err.contains(flag), "{err}");
        }
    }
    std::fs::write(
        root.join("config.toml"),
        "[policy]\nrestrict_non_tty = false\nrequire_human_env = true\n",
    )
    .unwrap();
    assert!(run("worker", &["--help"]).contains("[Worker]"));
    assert!(!invoke("worker", &["tasks", "-A"]).status.success());
    std::fs::remove_dir_all(base).unwrap();
}
