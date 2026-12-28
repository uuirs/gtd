use std::io::{Error, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const UNAVAILABLE: &str = "Cannot run Git. Install Git and make sure it is executable on PATH.";
pub const NOT_REPO: &str = "Not a Git repository. Specify an existing working tree or run `git init` in the target directory first to create one.";
pub const DENIED: &str =
    "Cannot access Git repository. Check directory permissions and repository ownership.";
pub const FAILED: &str = "Cannot resolve Git working tree. Run `git status` in the target directory to diagnose the problem.";

pub fn path_error(e: Error) -> &'static str {
    if e.kind() == ErrorKind::PermissionDenied {
        DENIED
    } else {
        FAILED
    }
}

fn git_failure(dir: &Path, stderr: &str) -> &'static str {
    let msg = stderr.to_ascii_lowercase();
    if [
        "permission denied",
        "operation not permitted",
        "dubious ownership",
        "access is denied",
        "access denied",
    ]
    .iter()
    .any(|s| msg.contains(s))
    {
        return DENIED;
    }
    if msg.contains("not a git repository") {
        // Git can report a missing repository even when its metadata is inaccessible.
        for parent in dir.ancestors() {
            let meta = parent.join(".git");
            match meta.symlink_metadata() {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return path_error(e),
                Ok(_) => {
                    if meta
                        .join("HEAD")
                        .metadata()
                        .is_err_and(|e| e.kind() == ErrorKind::PermissionDenied)
                    {
                        return DENIED;
                    }
                    return FAILED;
                }
            }
        }
        return NOT_REPO;
    }
    FAILED
}

fn run_git_ro_str(repo: &Path, args: &[&str]) -> Result<String, &'static str> {
    let output = Command::new("git")
        .env("LC_ALL", "C")
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|_| UNAVAILABLE)?;
    if !output.status.success() {
        return Err(git_failure(repo, &String::from_utf8_lossy(&output.stderr)));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitWorktreeInfo {
    pub worktree_root: PathBuf,
    pub main_repo_root: PathBuf,
}

pub fn detect_git_worktree(dir: &Path) -> Option<GitWorktreeInfo> {
    resolve_git_worktree(dir).ok()
}

pub fn resolve_git_worktree(dir: &Path) -> Result<GitWorktreeInfo, &'static str> {
    detect_git_worktree_depth(dir, 0)
}

fn detect_git_worktree_depth(dir: &Path, depth: usize) -> Result<GitWorktreeInfo, &'static str> {
    let out = run_git_ro_str(
        dir,
        &[
            "rev-parse",
            "--show-toplevel",
            "--git-dir",
            "--git-common-dir",
            "--show-superproject-working-tree",
        ],
    )?;
    let mut lines = out.lines();
    let top_raw = lines.next().ok_or(FAILED)?.trim();
    let git_dir_raw = lines.next().ok_or(FAILED)?.trim();
    let common_dir_raw = lines.next().ok_or(FAILED)?.trim();
    let super_raw = lines.next().map(|s| s.trim()).unwrap_or("");
    if top_raw.is_empty() || git_dir_raw.is_empty() || common_dir_raw.is_empty() {
        return Err(FAILED);
    }

    // If inside a Git submodule (including nested submodules), always attribute to the outermost superproject.
    if depth < 16 && !super_raw.is_empty() {
        let super_path = PathBuf::from(super_raw);
        return detect_git_worktree_depth(&super_path, depth + 1).map_err(|err| {
            if err == NOT_REPO {
                FAILED
            } else {
                err
            }
        });
    }

    let worktree_root = PathBuf::from(top_raw).canonicalize().map_err(path_error)?;
    let resolve_git_path = |raw: &str| -> Result<PathBuf, &'static str> {
        let p = PathBuf::from(raw);
        let joined = if p.is_absolute() { p } else { dir.join(p) };
        joined.canonicalize().map_err(path_error)
    };
    let git_dir = resolve_git_path(git_dir_raw)?;
    let common_dir = resolve_git_path(common_dir_raw)?;

    if git_dir == common_dir {
        Ok(GitWorktreeInfo {
            main_repo_root: worktree_root.clone(),
            worktree_root,
        })
    } else {
        let main_repo_root = if common_dir.file_name().and_then(|n| n.to_str()) == Some(".git") {
            common_dir
                .parent()
                .and_then(|p| p.canonicalize().ok())
                .unwrap_or_else(|| worktree_root.clone())
        } else {
            worktree_root.clone()
        };
        Ok(GitWorktreeInfo {
            worktree_root,
            main_repo_root,
        })
    }
}

pub fn detect_git_toplevel(dir: &Path) -> Option<PathBuf> {
    detect_git_worktree(dir).map(|w| w.worktree_root)
}
