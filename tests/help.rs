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
    assert!(global.contains("List active tasks (default)"));
    assert!(!global.contains("handoff"));
    let add = run(&["add", "--help"]);
    assert_eq!(add, run(&["help", "add"]));
    assert_eq!(add, run(&["add", "-h"]));
    assert!(add.contains("256") && add.contains("--stdin") && !add.contains("COMMANDS:"));
    let commands = global
        .split_once("COMMANDS:\n")
        .unwrap()
        .1
        .split_once("\nGLOBAL FLAGS:")
        .unwrap()
        .0;
    assert!(commands.contains("  add "));
    for line in commands
        .lines()
        .filter(|line| line.starts_with("  ") && !line.starts_with("   "))
    {
        let name = line.split_whitespace().next().unwrap();
        let page = run(&[name, "--help"]);
        assert!(page.starts_with(&format!("gtd {name}")));
        assert_eq!(page, run(&["help", name]));
        assert!(!page.contains("--json"));
        if matches!(name, "repos" | "remove" | "show") {
            assert!(!page.contains("  gtd "));
        }
    }
    assert!(!root.exists());
}
