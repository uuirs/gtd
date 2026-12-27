use std::fs;
use std::path::{Path, PathBuf};

use crate::code_ro::CodeSnapshot;
use crate::git_ro::{ChangesReport, GitSnapshot};
use crate::json::JsonValue;
use crate::registry::ProjectEntry;
use crate::time::{format_relative, now_unix_secs};

const AUTO_START: &str = "<!-- gtd:auto:start -->";
const AUTO_END: &str = "<!-- gtd:auto:end -->";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    Fresh,
    Stale,
    Unobserved,
    Missing,
}

impl Freshness {
    pub fn as_str(&self) -> &'static str {
        match self {
            Freshness::Fresh => "fresh",
            Freshness::Stale => "stale",
            Freshness::Unobserved => "unobserved",
            Freshness::Missing => "missing",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaleReason {
    HeadChanged,
    DirtyChanged,
    Both,
}

impl StaleReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            StaleReason::HeadChanged => "head_changed",
            StaleReason::DirtyChanged => "dirty_changed",
            StaleReason::Both => "both",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ViewMeta {
    pub project: String,
    pub path: String,
    pub freshness: String,
    pub observed_at: Option<String>,
    pub observed_branch: Option<String>,
    pub observed_head: Option<String>,
    pub observed_dirty_hash: Option<String>,
    pub last_scanned_at: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ViewDoc {
    pub meta: ViewMeta,
    pub agent_body: String,
}

pub fn view_path(root: &Path, project: &str) -> PathBuf {
    root.join("views").join(format!("{project}.md"))
}

pub fn worktree_views_dir(root: &Path, project: &str) -> PathBuf {
    root.join("views").join("worktrees").join(project)
}

pub fn worktree_view_path(root: &Path, project: &str, worktree: &str) -> PathBuf {
    worktree_views_dir(root, project).join(format!("{worktree}.md"))
}

pub fn view_path_for(root: &Path, project: &str, worktree: Option<&str>) -> PathBuf {
    match worktree {
        Some(wt) => worktree_view_path(root, project, wt),
        None => view_path(root, project),
    }
}

pub fn load_view(root: &Path, entry: &ProjectEntry) -> Option<ViewDoc> {
    load_view_for(root, entry, None)
}

pub fn load_view_for(
    root: &Path,
    entry: &ProjectEntry,
    worktree: Option<&str>,
) -> Option<ViewDoc> {
    let path = view_path_for(root, &entry.name, worktree);
    let content = fs::read_to_string(path).ok()?;
    Some(parse_view_doc(&content, entry))
}

pub fn compute_freshness(
    meta: Option<&ViewMeta>,
    git: Option<&GitSnapshot>,
) -> (Freshness, Option<StaleReason>) {
    let Some(git) = git else {
        return (Freshness::Missing, None);
    };
    let Some(meta) = meta else {
        return (Freshness::Unobserved, None);
    };
    let (Some(obs_head), Some(obs_dirty)) = (
        meta.observed_head.as_deref(),
        meta.observed_dirty_hash.as_deref(),
    ) else {
        return (Freshness::Unobserved, None);
    };
    let head_same = obs_head == git.head;
    let dirty_same = obs_dirty == git.dirty_hash;
    match (head_same, dirty_same) {
        (true, true) => (Freshness::Fresh, None),
        (false, true) => (Freshness::Stale, Some(StaleReason::HeadChanged)),
        (true, false) => (Freshness::Stale, Some(StaleReason::DirtyChanged)),
        (false, false) => (Freshness::Stale, Some(StaleReason::Both)),
    }
}

pub fn default_agent_body() -> String {
    String::from(
        "## Project Profile\n\
         _Unobserved. Agent should inspect project structure once and summarize here._\n\n\
         ## Progress & Notes\n\
         _Unobserved. Agent should record current status, blockers, and key notes._\n",
    )
}

pub fn render_auto_block(
    git: Option<&GitSnapshot>,
    code: Option<&CodeSnapshot>,
    changes: Option<&ChangesReport>,
) -> String {
    let now = now_unix_secs();
    let mut out = String::new();
    out.push_str(AUTO_START);
    out.push('\n');
    out.push_str("## Snapshot (Read-Only)\n");
    match git {
        Some(g) => {
            let ab = match (g.ahead, g.behind) {
                (Some(a), Some(b)) => format!(", ahead {a} / behind {b}"),
                _ => String::new(),
            };
            out.push_str(&format!(
                "- Branch: `{}` (`{}`){ab}\n",
                g.branch,
                g.short_head()
            ));
            if g.is_clean() {
                out.push_str("- Working tree: clean\n");
            } else {
                out.push_str(&format!(
                    "- Working tree: dirty (staged {}, unstaged {}, untracked {}, conflicted {})\n",
                    g.staged, g.unstaged, g.untracked, g.conflicted
                ));
            }
            if let Some(last) = g.recent_commits.first() {
                out.push_str(&format!(
                    "- Last commit: {} — `{}` {}\n",
                    format_relative(last.timestamp, now),
                    last.sha.chars().take(7).collect::<String>(),
                    last.subject
                ));
            } else {
                out.push_str("- Last commit: none (empty repo)\n");
            }
        }
        None => {
            out.push_str("- Git: missing or invalid repository\n");
        }
    }

    if let Some(c) = code {
        out.push_str(&format!("- Code (static): {}\n", c.summary_line()));
    }

    if let Some(ch) = changes {
        if ch.history_diverged {
            out.push_str("- Changes since observed: unobserved or history diverged\n");
        } else if ch.commits_since.is_empty() && ch.dirty_files.is_empty() {
            out.push_str("- Changes since observed: none\n");
        } else {
            out.push_str(&format!(
                "- Changes since observed: {} new commits, {} committed files, {} dirty files\n",
                ch.commits_since.len(),
                ch.committed_files.len(),
                ch.dirty_files.len()
            ));
        }
    }

    out.push_str(AUTO_END);
    out
}

pub fn write_view_for(
    root: &Path,
    entry: &ProjectEntry,
    worktree: Option<&str>,
    meta: &ViewMeta,
    auto_block: &str,
    agent_body: &str,
) -> Result<PathBuf, String> {
    let path = view_path_for(root, &entry.name, worktree);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }

    let mut doc = String::new();
    doc.push_str("---\n");
    doc.push_str(&format!("project: {}\n", yaml_val(&meta.project)));
    doc.push_str(&format!("path: {}\n", yaml_val(&meta.path)));
    doc.push_str(&format!("freshness: {}\n", yaml_val(&meta.freshness)));
    if let Some(v) = &meta.observed_at {
        doc.push_str(&format!("observed_at: {}\n", yaml_val(v)));
    }
    if let Some(v) = &meta.observed_branch {
        doc.push_str(&format!("observed_branch: {}\n", yaml_val(v)));
    }
    if let Some(v) = &meta.observed_head {
        doc.push_str(&format!("observed_head: {}\n", yaml_val(v)));
    }
    if let Some(v) = &meta.observed_dirty_hash {
        doc.push_str(&format!("observed_dirty_hash: {}\n", yaml_val(v)));
    }
    if let Some(v) = &meta.last_scanned_at {
        doc.push_str(&format!("last_scanned_at: {}\n", yaml_val(v)));
    }
    doc.push_str("---\n\n");
    doc.push_str(auto_block);
    doc.push_str("\n\n");
    doc.push_str(agent_body.trim_start());
    if !doc.ends_with('\n') {
        doc.push('\n');
    }

    crate::atomic_write(&path, &doc)?;
    Ok(path)
}

/// Removes `views/<project>.md` and any per-worktree views for `<project>`.
pub fn remove_project_views(root: &Path, project: &str) -> Result<bool, String> {
    let mut removed = false;
    let vp = view_path(root, project);
    if vp.exists() {
        fs::remove_file(&vp).map_err(|e| format!("failed to remove view for '{project}': {e}"))?;
        removed = true;
    }
    let wt_dir = worktree_views_dir(root, project);
    if wt_dir.is_dir() {
        fs::remove_dir_all(&wt_dir)
            .map_err(|e| format!("failed to remove worktree views for '{project}': {e}"))?;
        removed = true;
    }
    Ok(removed)
}

/// Prunes orphaned per-worktree views whose underlying worktree path no longer exists.
pub fn prune_orphan_worktree_views(root: &Path, dry_run: bool) -> usize {
    let wt_root = root.join("views").join("worktrees");
    if !wt_root.is_dir() {
        return 0;
    }
    let mut pruned = 0usize;
    let Ok(proj_dirs) = fs::read_dir(&wt_root) else {
        return 0;
    };
    for proj_entry in proj_dirs.flatten() {
        let proj_dir = proj_entry.path();
        if !proj_dir.is_dir() {
            continue;
        }
        let Ok(files) = fs::read_dir(&proj_dir) else {
            continue;
        };
        for file_entry in files.flatten() {
            let file_path = file_entry.path();
            if !file_path.is_file() {
                continue;
            }
            let Ok(content) = fs::read_to_string(&file_path) else {
                continue;
            };
            let recorded_path = extract_frontmatter_path(&content);
            let is_valid = recorded_path
                .as_deref()
                .map(|p| Path::new(p).is_dir())
                .unwrap_or(false);
            if !is_valid {
                if !dry_run {
                    let _ = fs::remove_file(&file_path);
                }
                pruned += 1;
            }
        }
        if !dry_run {
            let _ = fs::remove_dir(&proj_dir);
        }
    }
    pruned
}

fn extract_frontmatter_path(content: &str) -> Option<String> {
    let rest = content.strip_prefix("---\n")?;
    let end_idx = rest.find("\n---\n")?;
    for line in rest[..end_idx].lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim() == "path" {
                let val = unquote_yaml(v.trim());
                if !val.is_empty() {
                    return Some(val);
                }
            }
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct ProjectCheckResult {
    pub entry: ProjectEntry,
    pub worktree: Option<String>,
    pub freshness: Freshness,
    pub stale_reason: Option<StaleReason>,
    pub meta: ViewMeta,
    pub git: Option<GitSnapshot>,
    pub code: Option<CodeSnapshot>,
    pub changes: Option<ChangesReport>,
    pub open_tasks: usize,
    pub claimed_tasks: usize,
    pub error: Option<String>,
}

impl ProjectCheckResult {
    pub fn needs_code_read(&self) -> bool {
        self.freshness != Freshness::Fresh
    }

    pub fn needs_attention(&self) -> bool {
        self.needs_code_read()
            || self.open_tasks > 0
            || self.claimed_tasks > 0
            || self.error.is_some()
    }

    pub fn to_json(&self) -> JsonValue {
        JsonValue::obj(vec![
            ("project", JsonValue::Str(self.entry.name.clone())),
            ("worktree", JsonValue::opt_str(self.worktree.as_deref())),
            (
                "tags",
                JsonValue::Array(
                    self.entry
                        .tags
                        .iter()
                        .map(|t| JsonValue::Str(t.clone()))
                        .collect(),
                ),
            ),
            (
                "freshness",
                JsonValue::Str(self.freshness.as_str().to_string()),
            ),
            (
                "stale_reason",
                JsonValue::opt_str(self.stale_reason.map(|r| r.as_str())),
            ),
            (
                "snapshot_id",
                JsonValue::opt_str(self.git.as_ref().map(|g| g.snapshot_id.as_str())),
            ),
            ("needs_code_read", JsonValue::Bool(self.needs_code_read())),
            ("needs_attention", JsonValue::Bool(self.needs_attention())),
            (
                "observed_at",
                JsonValue::opt_str(self.meta.observed_at.as_deref()),
            ),
            (
                "observed_head",
                JsonValue::opt_str(self.meta.observed_head.as_deref()),
            ),
            ("open_tasks", JsonValue::Uint(self.open_tasks as u64)),
            ("claimed_tasks", JsonValue::Uint(self.claimed_tasks as u64)),
            (
                "git",
                self.git
                    .as_ref()
                    .map(|g| g.to_json())
                    .unwrap_or(JsonValue::Null),
            ),
            (
                "code",
                self.code
                    .as_ref()
                    .map(|c| c.to_json())
                    .unwrap_or(JsonValue::Null),
            ),
            (
                "changes",
                self.changes
                    .as_ref()
                    .map(|c| c.to_json())
                    .unwrap_or(JsonValue::Null),
            ),
            ("error", JsonValue::opt_str(self.error.as_deref())),
        ])
    }
}

fn parse_view_doc(content: &str, entry: &ProjectEntry) -> ViewDoc {
    let mut meta = ViewMeta {
        project: entry.name.clone(),
        path: entry.path.to_string_lossy().to_string(),
        ..Default::default()
    };

    let body = if let Some(rest) = content.strip_prefix("---\n") {
        if let Some(end_idx) = rest.find("\n---\n") {
            let fm = &rest[..end_idx];
            for line in fm.lines() {
                if let Some((k, v)) = line.split_once(':') {
                    let key = k.trim();
                    let val = unquote_yaml(v.trim());
                    match key {
                        "freshness" => meta.freshness = val,
                        "observed_at" => meta.observed_at = non_empty(val),
                        "observed_branch" => meta.observed_branch = non_empty(val),
                        "observed_head" => meta.observed_head = non_empty(val),
                        "observed_dirty_hash" => meta.observed_dirty_hash = non_empty(val),
                        "last_scanned_at" => meta.last_scanned_at = non_empty(val),
                        _ => {}
                    }
                }
            }
            &rest[end_idx + 5..]
        } else {
            content
        }
    } else {
        content
    };

    let agent_body = strip_auto_block(body);
    let agent_body = if agent_body.trim().is_empty() {
        default_agent_body()
    } else {
        agent_body
    };

    ViewDoc { meta, agent_body }
}

fn strip_auto_block(body: &str) -> String {
    if let (Some(start), Some(end)) = (body.find(AUTO_START), body.find(AUTO_END)) {
        if start < end {
            let before = body[..start].trim();
            let after = body[end + AUTO_END.len()..].trim_start();
            if before.is_empty() {
                return after.to_string();
            }
            return format!("{before}\n\n{after}");
        }
    }
    body.trim_start().to_string()
}

fn non_empty(s: String) -> Option<String> {
    if s.is_empty() || s == "null" || s == "~" {
        None
    } else {
        Some(s)
    }
}

fn yaml_val(s: &str) -> String {
    if s.is_empty()
        || s.contains(':')
        || s.contains('#')
        || s.contains('"')
        || s.contains('\n')
        || s.starts_with(' ')
        || s.ends_with(' ')
    {
        let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        s.to_string()
    }
}

fn unquote_yaml(s: &str) -> String {
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        s[1..s.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_preserve_agent_body() {
        let entry = ProjectEntry {
            name: "demo".to_string(),
            path: PathBuf::from("/tmp/demo"),
            tags: vec![],
        };
        let raw = "---\n\
project: demo\n\
path: /tmp/demo\n\
freshness: fresh\n\
observed_at: \"2026-12-16T00:00:00Z\"\n\
observed_head: abc1234\n\
observed_dirty_hash: clean\n\
---\n\n\
<!-- gtd:auto:start -->\n\
old auto content\n\
<!-- gtd:auto:end -->\n\n\
## Project Profile\n\
My custom agent notes.\n";

        let doc = parse_view_doc(raw, &entry);
        assert_eq!(doc.meta.observed_head.as_deref(), Some("abc1234"));
        assert_eq!(
            doc.agent_body.trim(),
            "## Project Profile\nMy custom agent notes."
        );
    }
}
