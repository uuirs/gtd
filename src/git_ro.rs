use std::path::{Path, PathBuf};
use std::process::Command;
/// Strictly read-only git runner: ALWAYS injects `--no-optional-locks`.
fn run_git_ro(repo: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = Command::new("git")
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|e| format!("failed to execute git: {e}"))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(stderr)
    }
}

fn run_git_ro_str(repo: &Path, args: &[&str]) -> Result<String, String> {
    let bytes = run_git_ro(repo, args)?;
    Ok(String::from_utf8_lossy(&bytes).trim().to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitWorktreeInfo {
    pub worktree_root: PathBuf,
    pub main_repo_root: PathBuf,
}

pub fn detect_git_worktree(dir: &Path) -> Option<GitWorktreeInfo> {
    detect_git_worktree_depth(dir, 0)
}

fn detect_git_worktree_depth(dir: &Path, depth: usize) -> Option<GitWorktreeInfo> {
    let out = run_git_ro_str(
        dir,
        &[
            "rev-parse",
            "--show-toplevel",
            "--git-dir",
            "--git-common-dir",
            "--show-superproject-working-tree",
        ],
    )
    .ok()?;
    let mut lines = out.lines();
    let top_raw = lines.next()?.trim();
    let git_dir_raw = lines.next()?.trim();
    let common_dir_raw = lines.next()?.trim();
    let super_raw = lines.next().map(|s| s.trim()).unwrap_or("");
    if top_raw.is_empty() || git_dir_raw.is_empty() || common_dir_raw.is_empty() {
        return None;
    }

    // If inside a Git submodule (including nested submodules), always attribute to the outermost superproject.
    if depth < 16 && !super_raw.is_empty() {
        let super_path = PathBuf::from(super_raw);
        if let Some(outer) = detect_git_worktree_depth(&super_path, depth + 1) {
            return Some(outer);
        }
    }

    let worktree_root = PathBuf::from(top_raw).canonicalize().ok()?;
    let resolve_git_path = |raw: &str| -> Option<PathBuf> {
        let p = PathBuf::from(raw);
        let joined = if p.is_absolute() { p } else { dir.join(p) };
        joined.canonicalize().ok()
    };
    let git_dir = resolve_git_path(git_dir_raw)?;
    let common_dir = resolve_git_path(common_dir_raw)?;

    if git_dir == common_dir {
        Some(GitWorktreeInfo {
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
        Some(GitWorktreeInfo {
            worktree_root,
            main_repo_root,
        })
    }
}

pub fn detect_git_toplevel(dir: &Path) -> Option<PathBuf> {
    detect_git_worktree(dir).map(|w| w.worktree_root)
}
