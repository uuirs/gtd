use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

use crate::config::GitConfig;
use crate::hash::Sha256;
use crate::json::JsonValue;
use crate::time::format_rfc3339_utc;

#[derive(Debug, Clone)]
pub struct CommitInfo {
    pub sha: String,
    pub timestamp: i64,
    pub subject: String,
}

impl CommitInfo {
    pub fn to_json(&self) -> JsonValue {
        JsonValue::obj(vec![
            ("sha", JsonValue::Str(self.sha.clone())),
            (
                "short_sha",
                JsonValue::Str(self.sha.chars().take(7).collect()),
            ),
            ("timestamp", JsonValue::Int(self.timestamp)),
            (
                "date_utc",
                JsonValue::Str(format_rfc3339_utc(self.timestamp)),
            ),
            ("subject", JsonValue::Str(self.subject.clone())),
        ])
    }
}

#[derive(Debug, Clone)]
pub struct DirtyFile {
    pub status: String,
    pub path: String,
}

impl DirtyFile {
    pub fn to_json(&self) -> JsonValue {
        JsonValue::obj(vec![
            ("status", JsonValue::Str(self.status.clone())),
            ("path", JsonValue::Str(self.path.clone())),
        ])
    }
}

#[derive(Debug, Clone)]
pub struct GitSnapshot {
    pub branch: String,
    pub head: String,
    pub ahead: Option<u64>,
    pub behind: Option<u64>,
    pub staged: usize,
    pub unstaged: usize,
    pub untracked: usize,
    pub conflicted: usize,
    pub dirty_files: Vec<DirtyFile>,
    pub dirty_hash: String,
    pub snapshot_id: String,
    pub unstaged_diff_stat: String,
    pub staged_diff_stat: String,
    pub stash_count: usize,
    pub recent_commits: Vec<CommitInfo>,
}

impl GitSnapshot {
    pub fn is_clean(&self) -> bool {
        self.dirty_files.is_empty()
    }

    pub fn short_head(&self) -> String {
        if self.head == "EMPTY" {
            "EMPTY".to_string()
        } else {
            self.head.chars().take(7).collect()
        }
    }

    pub fn to_json(&self) -> JsonValue {
        JsonValue::obj(vec![
            ("branch", JsonValue::Str(self.branch.clone())),
            ("head", JsonValue::Str(self.head.clone())),
            ("short_head", JsonValue::Str(self.short_head())),
            (
                "ahead",
                self.ahead.map(JsonValue::Uint).unwrap_or(JsonValue::Null),
            ),
            (
                "behind",
                self.behind.map(JsonValue::Uint).unwrap_or(JsonValue::Null),
            ),
            ("clean", JsonValue::Bool(self.is_clean())),
            ("staged", JsonValue::Uint(self.staged as u64)),
            ("unstaged", JsonValue::Uint(self.unstaged as u64)),
            ("untracked", JsonValue::Uint(self.untracked as u64)),
            ("conflicted", JsonValue::Uint(self.conflicted as u64)),
            ("dirty_hash", JsonValue::Str(self.dirty_hash.clone())),
            ("snapshot_id", JsonValue::Str(self.snapshot_id.clone())),
            (
                "dirty_files",
                JsonValue::Array(self.dirty_files.iter().map(|f| f.to_json()).collect()),
            ),
            (
                "unstaged_diff_stat",
                JsonValue::Str(self.unstaged_diff_stat.clone()),
            ),
            (
                "staged_diff_stat",
                JsonValue::Str(self.staged_diff_stat.clone()),
            ),
            ("stash_count", JsonValue::Uint(self.stash_count as u64)),
            (
                "recent_commits",
                JsonValue::Array(self.recent_commits.iter().map(|c| c.to_json()).collect()),
            ),
        ])
    }
}

#[derive(Debug, Clone)]
pub struct ChangedFile {
    pub status: String,
    pub path: String,
}

impl ChangedFile {
    pub fn to_json(&self) -> JsonValue {
        JsonValue::obj(vec![
            ("status", JsonValue::Str(self.status.clone())),
            ("path", JsonValue::Str(self.path.clone())),
        ])
    }
}

#[derive(Debug, Clone)]
pub struct ChangesReport {
    pub observed_head: Option<String>,
    pub current_head: String,
    pub history_diverged: bool,
    pub commits_since: Vec<CommitInfo>,
    pub committed_files: Vec<ChangedFile>,
    pub dirty_files: Vec<DirtyFile>,
}

impl ChangesReport {
    pub fn to_json(&self) -> JsonValue {
        JsonValue::obj(vec![
            (
                "observed_head",
                JsonValue::opt_str(self.observed_head.as_deref()),
            ),
            ("current_head", JsonValue::Str(self.current_head.clone())),
            ("history_diverged", JsonValue::Bool(self.history_diverged)),
            (
                "commits_since",
                JsonValue::Array(self.commits_since.iter().map(|c| c.to_json()).collect()),
            ),
            (
                "committed_files",
                JsonValue::Array(self.committed_files.iter().map(|f| f.to_json()).collect()),
            ),
            (
                "dirty_files",
                JsonValue::Array(self.dirty_files.iter().map(|f| f.to_json()).collect()),
            ),
        ])
    }
}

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

pub fn is_valid_git_repo(repo: &Path) -> bool {
    if !repo.is_dir() {
        return false;
    }
    matches!(
        run_git_ro_str(repo, &["rev-parse", "--is-inside-work-tree"]),
        Ok(ref s) if s == "true"
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitWorktreeInfo {
    pub worktree_root: PathBuf,
    pub main_repo_root: PathBuf,
    pub worktree_name: Option<String>,
}

fn sanitize_worktree_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('.');
    if trimmed.is_empty() {
        "worktree".to_string()
    } else {
        trimmed.to_string()
    }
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
            worktree_name: None,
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
        let worktree_name = sanitize_worktree_name(
            git_dir
                .file_name()
                .and_then(|n| n.to_str())
                .or_else(|| worktree_root.file_name().and_then(|n| n.to_str()))
                .unwrap_or("worktree"),
        );
        Some(GitWorktreeInfo {
            worktree_root,
            main_repo_root,
            worktree_name: Some(worktree_name),
        })
    }
}

pub fn detect_git_toplevel(dir: &Path) -> Option<PathBuf> {
    detect_git_worktree(dir).map(|w| w.worktree_root)
}

pub fn inspect_git(repo: &Path, cfg: &GitConfig) -> Result<GitSnapshot, String> {
    if !is_valid_git_repo(repo) {
        return Err(format!("not a valid git repository: {}", repo.display()));
    }

    let head = run_git_ro_str(repo, &["rev-parse", "HEAD"]).unwrap_or_else(|_| "EMPTY".to_string());

    let branch = run_git_ro_str(repo, &["symbolic-ref", "--short", "HEAD"])
        .unwrap_or_else(|_| "HEAD (detached)".to_string());

    let (ahead, behind) = match run_git_ro_str(
        repo,
        &["rev-list", "--left-right", "--count", "@{upstream}...HEAD"],
    ) {
        Ok(s) => {
            let parts: Vec<&str> = s.split_whitespace().collect();
            if parts.len() == 2 {
                let b = parts[0].parse::<u64>().ok();
                let a = parts[1].parse::<u64>().ok();
                (a, b)
            } else {
                (None, None)
            }
        }
        Err(_) => (None, None),
    };

    let status_bytes = run_git_ro(repo, &["status", "--porcelain=v1", "-uall", "-z"])
        .map_err(|e| format!("git status failed: {e}"))?;
    let (staged, unstaged, untracked, conflicted, dirty_files) = parse_porcelain_z(&status_bytes);

    let dirty_hash = compute_dirty_fingerprint(repo, &dirty_files, cfg.max_hash_file_bytes)?;
    let snapshot_id = compute_snapshot_id(&head, &dirty_hash);

    let unstaged_diff_stat = run_git_ro_str(repo, &["diff", "--shortstat"]).unwrap_or_default();
    let staged_diff_stat = if head != "EMPTY" {
        run_git_ro_str(repo, &["diff", "--cached", "--shortstat"]).unwrap_or_default()
    } else {
        String::new()
    };

    let stash_count = run_git_ro_str(repo, &["stash", "list"])
        .map(|s| if s.is_empty() { 0 } else { s.lines().count() })
        .unwrap_or(0);

    let recent_commits = if head != "EMPTY" && cfg.recent_commits > 0 {
        let limit = cfg.recent_commits.to_string();
        parse_commits(
            &run_git_ro_str(repo, &["log", "-n", &limit, "--format=%H%x1f%ct%x1f%s"])
                .unwrap_or_default(),
        )
    } else {
        Vec::new()
    };

    Ok(GitSnapshot {
        branch,
        head,
        ahead,
        behind,
        staged,
        unstaged,
        untracked,
        conflicted,
        dirty_files,
        dirty_hash,
        snapshot_id,
        unstaged_diff_stat,
        staged_diff_stat,
        stash_count,
        recent_commits,
    })
}

pub fn inspect_changes(
    repo: &Path,
    observed_head: Option<&str>,
    cfg: &GitConfig,
) -> Result<ChangesReport, String> {
    let snap = inspect_git(repo, cfg)?;
    let mut history_diverged = false;
    let mut commits_since = Vec::new();
    let mut committed_files = Vec::new();
    let limit = cfg.changes_commits_limit.to_string();

    match observed_head {
        None | Some("") => {
            history_diverged = true;
        }
        Some("EMPTY") => {
            if snap.head != "EMPTY" && cfg.changes_commits_limit > 0 {
                let log_out =
                    run_git_ro_str(repo, &["log", "-n", &limit, "--format=%H%x1f%ct%x1f%s"])
                        .unwrap_or_default();
                commits_since = parse_commits(&log_out);
            }
        }
        Some(obs) => {
            if obs != snap.head {
                let is_ancestor =
                    run_git_ro(repo, &["merge-base", "--is-ancestor", obs, "HEAD"]).is_ok();
                if is_ancestor {
                    let range = format!("{obs}..HEAD");
                    if cfg.changes_commits_limit > 0 {
                        let log_out = run_git_ro_str(
                            repo,
                            &["log", "-n", &limit, "--format=%H%x1f%ct%x1f%s", &range],
                        )
                        .unwrap_or_default();
                        commits_since = parse_commits(&log_out);
                    }

                    let diff_out = run_git_ro_str(repo, &["diff", "--name-status", &range])
                        .unwrap_or_default();
                    for line in diff_out.lines() {
                        let mut parts = line.splitn(2, '\t');
                        if let (Some(st), Some(p)) = (parts.next(), parts.next()) {
                            committed_files.push(ChangedFile {
                                status: st.trim().to_string(),
                                path: p.trim().to_string(),
                            });
                        }
                    }
                } else {
                    history_diverged = true;
                }
            }
        }
    }

    Ok(ChangesReport {
        observed_head: observed_head.map(|s| s.to_string()),
        current_head: snap.head,
        history_diverged,
        commits_since,
        committed_files,
        dirty_files: snap.dirty_files,
    })
}

fn parse_porcelain_z(bytes: &[u8]) -> (usize, usize, usize, usize, Vec<DirtyFile>) {
    let mut staged = 0;
    let mut unstaged = 0;
    let mut untracked = 0;
    let mut conflicted = 0;
    let mut files = Vec::new();

    let records: Vec<&[u8]> = bytes.split(|&b| b == 0).filter(|r| !r.is_empty()).collect();
    let mut idx = 0;
    while idx < records.len() {
        let rec = records[idx];
        if rec.len() < 3 {
            idx += 1;
            continue;
        }
        let x = rec[0] as char;
        let y = rec[1] as char;
        let path = String::from_utf8_lossy(&rec[3..]).to_string();

        // Renamed/copied entries in -z format are followed by an extra NUL-terminated original path.
        if matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C') {
            idx += 1;
        }

        let is_untracked = x == '?' && y == '?';
        let is_conflict = matches!((x, y), ('U', _) | (_, 'U') | ('A', 'A') | ('D', 'D'));

        if is_untracked {
            untracked += 1;
        } else if is_conflict {
            conflicted += 1;
        } else {
            if x != ' ' {
                staged += 1;
            }
            if y != ' ' {
                unstaged += 1;
            }
        }

        files.push(DirtyFile {
            status: format!("{x}{y}"),
            path,
        });
        idx += 1;
    }

    files.sort_by(|a, b| a.path.cmp(&b.path));
    (staged, unstaged, untracked, conflicted, files)
}

fn compute_dirty_fingerprint(
    repo: &Path,
    dirty_files: &[DirtyFile],
    max_hash_file_bytes: u64,
) -> Result<String, String> {
    if dirty_files.is_empty() {
        return Ok("clean".to_string());
    }
    let mut hasher = Sha256::new();

    // Include index (staged/conflicted) blob OIDs and modes so partial staging changes
    // (e.g. `git add -p` leaving working-tree bytes and `MM` status unchanged) invalidate freshness.
    let staged_paths: Vec<&str> = dirty_files
        .iter()
        .filter(|f| {
            let b = f.status.as_bytes();
            b.len() == 2 && b[0] != b' ' && b[0] != b'?'
        })
        .map(|f| f.path.as_str())
        .collect();
    if !staged_paths.is_empty() {
        hasher.update(b"index\0");
        for chunk in staged_paths.chunks(200) {
            let mut args: Vec<&str> = Vec::with_capacity(chunk.len() + 4);
            args.extend_from_slice(&["ls-files", "--stage", "-z", "--"]);
            args.extend_from_slice(chunk);
            let stage_bytes =
                run_git_ro(repo, &args).map_err(|e| format!("git ls-files --stage failed: {e}"))?;
            hasher.update(&stage_bytes);
            hasher.update(b"\0");
        }
        hasher.update(b"\n");
    }

    for f in dirty_files {
        hasher.update(f.status.as_bytes());
        hasher.update(b"\0");
        hasher.update(f.path.as_bytes());
        hasher.update(b"\0");

        let full_path = repo.join(&f.path);
        match fs::symlink_metadata(&full_path) {
            Ok(meta) if meta.is_file() => {
                let len = meta.len();
                if len <= max_hash_file_bytes {
                    if let Ok(mut file) = File::open(&full_path) {
                        let mut buf = [0u8; 8192];
                        loop {
                            match file.read(&mut buf) {
                                Ok(0) => break,
                                Ok(n) => hasher.update(&buf[..n]),
                                Err(_) => break,
                            }
                        }
                    }
                } else {
                    let mtime = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_nanos())
                        .unwrap_or(0);
                    hasher.update(format!("large:{len}:{mtime}").as_bytes());
                }
            }
            Ok(meta) => {
                hasher.update(format!("other:{}", meta.len()).as_bytes());
            }
            Err(_) => {
                hasher.update(b"deleted");
            }
        }
        hasher.update(b"\n");
    }
    Ok(hasher.finalize_hex())
}

fn compute_snapshot_id(head: &str, dirty_hash: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(head.as_bytes());
    hasher.update(b"\0");
    hasher.update(dirty_hash.as_bytes());
    hasher.finalize_hex().chars().take(16).collect()
}

fn parse_commits(output: &str) -> Vec<CommitInfo> {
    let mut commits = Vec::new();
    for line in output.lines() {
        let mut parts = line.split('\x1f');
        if let (Some(sha), Some(ts), Some(subj)) = (parts.next(), parts.next(), parts.next()) {
            commits.push(CommitInfo {
                sha: sha.to_string(),
                timestamp: ts.parse::<i64>().unwrap_or(0),
                subject: subj.to_string(),
            });
        }
    }
    commits
}
