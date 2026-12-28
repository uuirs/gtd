use std::{fs, process::Command};

#[test]
fn install_codex_outside_repo() {
    let home = std::env::temp_dir().join(format!("gtd-skill-{}", std::process::id()));
    fs::create_dir(&home).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_gtd"))
            .current_dir(&home)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .args(["install-skill", "--json"])
            .args(args)
            .output()
            .unwrap()
    };
    assert!(!run(&["unknown"]).status.success());
    assert!(run(&["codex"]).status.success());
    assert!(String::from_utf8(run(&["codex"]).stdout)
        .unwrap()
        .contains("unchanged"));
    let dir = home.join(".agents/skills/gtd");
    let file = dir.join("SKILL.md");
    fs::write(&file, "custom").unwrap();
    assert!(!run(&["codex"]).status.success());
    assert_eq!(fs::read_to_string(&file).unwrap(), "custom");
    assert!(run(&["codex", "--force"]).status.success());
    assert_eq!(
        fs::read_to_string(file).unwrap(),
        include_str!("../skills/gtd/SKILL.md")
    );
    assert_eq!(
        fs::read_to_string(dir.join("agents/openai.yaml")).unwrap(),
        include_str!("../skills/gtd/agents/openai.yaml")
    );
    fs::remove_dir_all(home).unwrap();
}
