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
    let mut cmd = Command::new("git");
    for key in GIT_ENV_CLEAR {
        cmd.env_remove(key);
    }
    let output = cmd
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

pub const GIT_ENV_CLEAR: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_PREFIX",
    "GIT_NAMESPACE",
];

const MAX_CHANGED_FILES: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeAnchor {
    pub head: Option<String>,
    pub branch: Option<String>,
    pub dirty: Option<bool>,
}

impl CodeAnchor {
    pub fn to_json(&self) -> crate::json::JsonValue {
        use crate::json::JsonValue;
        JsonValue::obj(vec![
            (
                "head",
                self.head
                    .as_ref()
                    .map(|s| JsonValue::Str(s.clone()))
                    .unwrap_or(JsonValue::Null),
            ),
            (
                "branch",
                self.branch
                    .as_ref()
                    .map(|s| JsonValue::Str(s.clone()))
                    .unwrap_or(JsonValue::Null),
            ),
            (
                "dirty",
                self.dirty.map(JsonValue::Bool).unwrap_or(JsonValue::Null),
            ),
        ])
    }

    pub fn format_attrs(&self) -> String {
        let mut s = String::new();
        if let Some(ref head) = self.head {
            s.push_str(" head=");
            s.push_str(head);
        }
        if let Some(ref branch) = self.branch {
            let safe = branch
                .replace("-->", "--%3E")
                .chars()
                .map(|c| if c.is_whitespace() { '_' } else { c })
                .collect::<String>();
            if !safe.is_empty() {
                s.push_str(" branch=");
                s.push_str(&safe);
            }
        }
        if let Some(dirty) = self.dirty {
            s.push_str(" dirty=");
            s.push_str(if dirty { "true" } else { "false" });
        }
        s
    }

    pub fn parse_attrs<'a>(tokens: impl Iterator<Item = &'a str>) -> Option<Self> {
        let mut head = None;
        let mut branch = None;
        let mut dirty = None;
        for tok in tokens {
            if let Some((k, v)) = tok.split_once('=') {
                match k {
                    "head" if !v.is_empty() => head = Some(v.to_string()),
                    "branch" if !v.is_empty() => branch = Some(v.replace("--%3E", "-->")),
                    "dirty" => match v {
                        "true" => dirty = Some(true),
                        "false" => dirty = Some(false),
                        _ => {}
                    },
                    _ => {}
                }
            }
        }
        if head.is_none() && branch.is_none() && dirty.is_none() {
            None
        } else {
            Some(CodeAnchor {
                head,
                branch,
                dirty,
            })
        }
    }
}

#[derive(Debug, Clone)]
pub enum AnchorSince {
    Ok {
        commits: u64,
        changed_files: Vec<String>,
        changed_files_total: usize,
        truncated: bool,
    },
    Unknown,
}

impl AnchorSince {
    pub fn to_json(&self) -> crate::json::JsonValue {
        use crate::json::JsonValue;
        match self {
            AnchorSince::Ok {
                commits,
                changed_files,
                changed_files_total,
                truncated,
            } => JsonValue::obj(vec![
                ("status", JsonValue::Str("ok".into())),
                ("commits", JsonValue::Uint(*commits)),
                (
                    "changed_files",
                    JsonValue::Array(
                        changed_files
                            .iter()
                            .map(|f| JsonValue::Str(f.clone()))
                            .collect(),
                    ),
                ),
                (
                    "changed_files_total",
                    JsonValue::Uint(*changed_files_total as u64),
                ),
                ("truncated", JsonValue::Bool(*truncated)),
            ]),
            AnchorSince::Unknown => JsonValue::obj(vec![
                ("status", JsonValue::Str("unknown".into())),
                ("commits", JsonValue::Null),
                ("changed_files", JsonValue::Array(vec![])),
                ("changed_files_total", JsonValue::Uint(0)),
                ("truncated", JsonValue::Bool(false)),
            ]),
        }
    }
}

pub(crate) fn git_target_ro(repo_dir: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new("git");
    for key in GIT_ENV_CLEAR {
        cmd.env_remove(key);
    }
    let out = cmd
        .env("LC_ALL", "C")
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(repo_dir)
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
}

pub fn capture_anchor(repo_dir: &Path) -> Option<CodeAnchor> {
    let head = git_target_ro(repo_dir, &["rev-parse", "--verify", "--quiet", "HEAD"])
        .filter(|s| !s.is_empty());
    let branch = git_target_ro(repo_dir, &["rev-parse", "--abbrev-ref", "HEAD"])
        .or_else(|| git_target_ro(repo_dir, &["symbolic-ref", "--short", "HEAD"]))
        .filter(|s| !s.is_empty());
    let dirty = git_target_ro(repo_dir, &["status", "--porcelain"]).map(|s| !s.trim().is_empty());
    if head.is_none() && branch.is_none() && dirty.is_none() {
        None
    } else {
        Some(CodeAnchor {
            head,
            branch,
            dirty,
        })
    }
}

/// One repository and one HEAD snapshot per show invocation. Branch and dirty
/// status belong to each individual progress entry, not the commit comparison.
pub struct AnchorCache<'a> {
    dir: Option<&'a Path>,
    head: std::cell::OnceCell<Option<String>>,
    comparisons: std::collections::HashMap<&'a str, AnchorSince>,
}

impl<'a> AnchorCache<'a> {
    pub fn new(dir: Option<&'a Path>) -> Self {
        Self {
            dir,
            head: std::cell::OnceCell::new(),
            comparisons: Default::default(),
        }
    }

    pub fn evaluate(&mut self, anchor: &'a CodeAnchor) -> &AnchorSince {
        let (Some(dir), Some(sha)) = (self.dir, anchor.head.as_deref()) else {
            return &AnchorSince::Unknown;
        };
        let Some(head) = self.head.get_or_init(|| {
            git_target_ro(dir, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
                .filter(|s| !s.is_empty())
        }) else {
            return &AnchorSince::Unknown;
        };
        self.comparisons
            .entry(sha)
            .or_insert_with(|| compare_anchor(dir, sha, head))
    }
}

fn compare_anchor(dir: &Path, sha: &str, head: &str) -> AnchorSince {
    if sha == head {
        return AnchorSince::Ok {
            commits: 0,
            changed_files: Vec::new(),
            changed_files_total: 0,
            truncated: false,
        };
    }
    let commit_ref = format!("{sha}^{{commit}}");
    if git_target_ro(dir, &["rev-parse", "--verify", "--quiet", &commit_ref]).is_none() {
        return AnchorSince::Unknown;
    }
    let range = format!("{sha}..{head}");
    let Some(commits) = git_target_ro(dir, &["rev-list", "--count", &range])
        .and_then(|s| s.trim().parse::<u64>().ok())
    else {
        return AnchorSince::Unknown;
    };
    let Some(diff_out) = git_target_ro(dir, &["diff", "--name-only", sha, head]) else {
        return AnchorSince::Unknown;
    };
    let mut files = diff_out
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let changed_files: Vec<_> = files
        .by_ref()
        .take(MAX_CHANGED_FILES)
        .map(str::to_owned)
        .collect();
    let total = changed_files.len() + files.count();
    let truncated = total > MAX_CHANGED_FILES;
    AnchorSince::Ok {
        commits,
        changed_files,
        changed_files_total: total,
        truncated,
    }
}

pub fn format_anchor_desc(anchor: &CodeAnchor, since: &AnchorSince) -> String {
    let short_head = match anchor.head.as_deref() {
        Some(h) if h.len() >= 7 => &h[..7],
        Some(h) => h,
        None => "unborn",
    };
    let mut meta_parts = Vec::new();
    if let Some(ref b) = anchor.branch {
        meta_parts.push(b.as_str());
    }
    if let Some(d) = anchor.dirty {
        meta_parts.push(if d { "dirty" } else { "clean" });
    }
    let head_desc = if meta_parts.is_empty() {
        short_head.to_string()
    } else {
        format!("{short_head} ({})", meta_parts.join(", "))
    };
    let since_desc = match since {
        AnchorSince::Unknown => "since: unknown".to_string(),
        AnchorSince::Ok {
            commits,
            changed_files,
            changed_files_total,
            truncated,
        } => {
            let unit = if *commits == 1 { "commit" } else { "commits" };
            if changed_files.is_empty() {
                format!("since: {commits} {unit}")
            } else if *truncated {
                let more = changed_files_total.saturating_sub(changed_files.len());
                format!(
                    "since: {commits} {unit}; changed: {} (+{more} more)",
                    changed_files.join(", ")
                )
            } else {
                format!(
                    "since: {commits} {unit}; changed: {}",
                    changed_files.join(", ")
                )
            }
        }
    };
    format!("{head_desc} | {since_desc}")
}
