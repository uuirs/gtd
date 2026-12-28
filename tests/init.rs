use std::{fs, process::Command};

#[test]
fn errors_before_workspace_creation() {
    let base = std::env::temp_dir().join(format!("gtd-init-errors-{}", std::process::id()));
    fs::create_dir(&base).unwrap();
    let root = base.join("workspace");
    let check = |code: &str, no_git: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_gtd"));
        cmd.current_dir(&base)
            .arg("--root")
            .arg(&root)
            .args(["init", "--json"])
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_CEILING_DIRECTORIES", base.parent().unwrap());
        if no_git {
            cmd.env("PATH", &base);
        }
        let out = cmd.output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && err.contains(code), "{err}");
        assert_eq!(err.contains("git init"), code == "not_git_repository");
        assert!(!root.exists());
    };
    check("git_unavailable", true);
    check("not_git_repository", false);
    assert!(!base.join(".git").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let git = base.join("git");
        fs::write(
            &git,
            "#!/bin/sh\necho 'fatal: detected dubious ownership in repository' >&2\nexit 128\n",
        )
        .unwrap();
        fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
        check("git_access_denied", true);
    }
    fs::remove_dir_all(base).unwrap();
}
