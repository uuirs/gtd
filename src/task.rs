use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use crate::json::JsonValue;
use crate::time::now_rfc3339_utc;

const HEADER: &str = "# GTD Tasks\n\n\
<!-- Managed by `gtd task`. Atomic claim via lockfile; Git history is the archive. -->\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Open,
    Claimed,
    Done,
}

impl TaskStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskStatus::Open => "open",
            TaskStatus::Claimed => "claimed",
            TaskStatus::Done => "done",
        }
    }

    fn marker(&self) -> &'static str {
        match self {
            TaskStatus::Open => "- [ ] ",
            TaskStatus::Claimed => "- [~] ",
            TaskStatus::Done => "- [x] ",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskItem {
    pub id: String,
    pub status: TaskStatus,
    pub date: String,
    pub project: String,
    pub owner: Option<String>,
    pub title: String,
}

impl TaskItem {
    pub fn to_json(&self) -> JsonValue {
        JsonValue::obj(vec![
            ("id", JsonValue::Str(self.id.clone())),
            ("status", JsonValue::Str(self.status.as_str().to_string())),
            ("date", JsonValue::Str(self.date.clone())),
            ("project", JsonValue::Str(self.project.clone())),
            ("owner", JsonValue::opt_str(self.owner.as_deref())),
            ("title", JsonValue::Str(self.title.clone())),
        ])
    }

    fn format_line(&self) -> String {
        let claim_tag = match (&self.status, &self.owner) {
            (TaskStatus::Claimed, Some(o)) if !o.is_empty() => format!(" [claimed:{o}]"),
            (TaskStatus::Claimed, _) => " [claimed:agent]".to_string(),
            _ => String::new(),
        };
        format!(
            "{}`{}` `{}` `@{}`{} {}",
            self.status.marker(),
            self.id,
            self.date,
            self.project,
            claim_tag,
            self.title
        )
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TaskCounts {
    pub open: usize,
    pub claimed: usize,
}

pub fn tasks_path(root: &Path) -> PathBuf {
    root.join("TASKS.md")
}

struct TaskLock {
    path: PathBuf,
}

impl TaskLock {
    fn acquire(root: &Path) -> Result<Self, String> {
        fs::create_dir_all(root)
            .map_err(|e| format!("failed to create {}: {e}", root.display()))?;
        let lock_path = root.join(".tasks.lock");
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(mut f) => {
                    let _ = writeln!(f, "pid={}", std::process::id());
                    return Ok(Self { path: lock_path });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if Instant::now() >= deadline {
                        return Err(format!(
                            "timed out waiting for task lock ({}); if a previous process crashed, remove the lockfile",
                            lock_path.display()
                        ));
                    }
                    thread::sleep(Duration::from_millis(15));
                }
                Err(e) => {
                    return Err(format!(
                        "failed to acquire task lock {}: {e}",
                        lock_path.display()
                    ));
                }
            }
        }
    }
}

impl Drop for TaskLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn load_tasks(root: &Path) -> Result<Vec<TaskItem>, String> {
    let path = tasks_path(root);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let content =
        fs::read_to_string(&path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    Ok(parse_tasks_md(&content))
}

fn save_tasks_unlocked(root: &Path, items: &[TaskItem]) -> Result<PathBuf, String> {
    fs::create_dir_all(root).map_err(|e| format!("failed to create {}: {e}", root.display()))?;
    let path = tasks_path(root);
    let tmp_path = root.join(format!(".tasks.tmp.{}", std::process::id()));

    let mut out = String::from(HEADER);
    if !items.is_empty() {
        out.push('\n');
        for item in items {
            out.push_str(&item.format_line());
            out.push('\n');
        }
    }

    fs::write(&tmp_path, out)
        .map_err(|e| format!("failed to write temp task file {}: {e}", tmp_path.display()))?;
    fs::rename(&tmp_path, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("failed to replace {}: {e}", path.display())
    })?;
    Ok(path)
}

fn next_task_id(items: &[TaskItem]) -> String {
    let max_num = items
        .iter()
        .filter_map(|it| it.id.parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    let next = max_num + 1;
    if next < 100 {
        format!("{next:02}")
    } else {
        next.to_string()
    }
}

fn ids_match(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(na), Ok(nb)) => na == nb,
        _ => false,
    }
}

fn sanitize_owner(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_whitespace() || c == ']' || c == '[' || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    if cleaned.is_empty() {
        "agent".to_string()
    } else {
        cleaned
    }
}

pub fn add_task(root: &Path, project: String, title: String) -> Result<TaskItem, String> {
    let trimmed = title.trim().replace('\n', " ");
    if trimmed.is_empty() {
        return Err("task title cannot be empty".to_string());
    }
    let _lock = TaskLock::acquire(root)?;
    let mut items = load_tasks(root)?;
    let id = next_task_id(&items);
    let date: String = now_rfc3339_utc().chars().take(10).collect();
    let item = TaskItem {
        id,
        status: TaskStatus::Open,
        date,
        project,
        owner: None,
        title: trimmed,
    };
    items.push(item.clone());
    save_tasks_unlocked(root, &items)?;
    Ok(item)
}

/// Atomic claim: transitions `open -> claimed`. Fails if already claimed (unless `force`) or done.
pub fn claim_task(root: &Path, id: &str, owner: &str, force: bool) -> Result<TaskItem, String> {
    let _lock = TaskLock::acquire(root)?;
    let mut items = load_tasks(root)?;
    let item = items
        .iter_mut()
        .find(|it| ids_match(&it.id, id))
        .ok_or_else(|| format!("task '{id}' not found"))?;

    match item.status {
        TaskStatus::Done => {
            return Err(format!("task '{}' is already done", item.id));
        }
        TaskStatus::Claimed if !force => {
            let current = item.owner.as_deref().unwrap_or("unknown");
            return Err(format!(
                "task '{}' is already claimed by '{}' (use --force to take over)",
                item.id, current
            ));
        }
        TaskStatus::Open | TaskStatus::Claimed => {
            item.status = TaskStatus::Claimed;
            item.owner = Some(sanitize_owner(owner));
        }
    }
    let updated = item.clone();
    save_tasks_unlocked(root, &items)?;
    Ok(updated)
}

/// Voluntary release: transitions `claimed -> open`.
pub fn release_task(root: &Path, id: &str) -> Result<TaskItem, String> {
    let _lock = TaskLock::acquire(root)?;
    let mut items = load_tasks(root)?;
    let item = items
        .iter_mut()
        .find(|it| ids_match(&it.id, id))
        .ok_or_else(|| format!("task '{id}' not found"))?;

    match item.status {
        TaskStatus::Done => {
            return Err(format!("task '{}' is already done", item.id));
        }
        TaskStatus::Open => {
            return Err(format!("task '{}' is not claimed", item.id));
        }
        TaskStatus::Claimed => {
            item.status = TaskStatus::Open;
            item.owner = None;
        }
    }
    let updated = item.clone();
    save_tasks_unlocked(root, &items)?;
    Ok(updated)
}

/// Complete a task: transitions `open|claimed -> done`.
pub fn complete_task(root: &Path, id: &str) -> Result<TaskItem, String> {
    let _lock = TaskLock::acquire(root)?;
    let mut items = load_tasks(root)?;
    let item = items
        .iter_mut()
        .find(|it| ids_match(&it.id, id))
        .ok_or_else(|| format!("task '{id}' not found"))?;

    item.status = TaskStatus::Done;
    item.owner = None;
    let updated = item.clone();
    save_tasks_unlocked(root, &items)?;
    Ok(updated)
}

pub fn counts_by_project(items: &[TaskItem]) -> BTreeMap<String, TaskCounts> {
    let mut map: BTreeMap<String, TaskCounts> = BTreeMap::new();
    for item in items {
        let entry = map.entry(item.project.clone()).or_default();
        match item.status {
            TaskStatus::Open => entry.open += 1,
            TaskStatus::Claimed => entry.claimed += 1,
            TaskStatus::Done => {}
        }
    }
    map
}

pub fn parse_tasks_md(content: &str) -> Vec<TaskItem> {
    let mut items = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        let (status, rest) = if let Some(r) = trimmed.strip_prefix("- [ ] ") {
            (TaskStatus::Open, r.trim())
        } else if let Some(r) = trimmed.strip_prefix("- [~] ") {
            (TaskStatus::Claimed, r.trim())
        } else if let Some(r) = trimmed.strip_prefix("- [x] ") {
            (TaskStatus::Done, r.trim())
        } else if let Some(r) = trimmed.strip_prefix("- [X] ") {
            (TaskStatus::Done, r.trim())
        } else {
            continue;
        };

        let (id, after_id) = match parse_backtick_token(rest) {
            Some((tok, after)) if !looks_like_date(tok) && !tok.starts_with('@') => {
                (tok.to_string(), after.trim())
            }
            _ => (format!("{:02}", idx + 1), rest),
        };

        let (date, after_date) = match parse_backtick_token(after_id) {
            Some((d, r)) if looks_like_date(d) => (d.to_string(), r.trim()),
            _ => (String::new(), after_id),
        };

        let (project, after_proj) = if let Some((tok, r)) = parse_backtick_token(after_date) {
            if let Some(proj) = tok.strip_prefix('@') {
                (proj.to_string(), r.trim())
            } else {
                ("global".to_string(), after_date)
            }
        } else {
            ("global".to_string(), after_date)
        };

        let (owner, title) = if let Some(rest_claim) = after_proj.strip_prefix("[claimed:") {
            if let Some(end) = rest_claim.find(']') {
                let who = rest_claim[..end].trim().to_string();
                let title = rest_claim[end + 1..].trim().to_string();
                (if who.is_empty() { None } else { Some(who) }, title)
            } else {
                (None, after_proj.to_string())
            }
        } else {
            (None, after_proj.to_string())
        };

        items.push(TaskItem {
            id,
            status,
            date,
            project,
            owner,
            title,
        });
    }
    items
}

fn looks_like_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[0..4].iter().all(|c| c.is_ascii_digit())
        && b[5..7].iter().all(|c| c.is_ascii_digit())
        && b[8..10].iter().all(|c| c.is_ascii_digit())
}

fn parse_backtick_token(s: &str) -> Option<(&str, &str)> {
    let rest = s.strip_prefix('`')?;
    let end = rest.find('`')?;
    Some((&rest[..end], &rest[end + 1..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    #[test]
    fn test_task_lifecycle_and_atomic_claim() {
        let dir = env::temp_dir().join(format!("gtd_task_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        let t1 = add_task(&dir, "sam".into(), "first task".into()).unwrap();
        let t2 = add_task(&dir, "global".into(), "global task".into()).unwrap();
        let t3 = add_task(&dir, "sam".into(), "second task".into()).unwrap();
        assert_eq!(t1.id, "01");
        assert_eq!(t2.id, "02");
        assert_eq!(t3.id, "03");

        // Claim 01 succeeds; second claim without --force fails; --force takes over
        let c1 = claim_task(&dir, "1", "codex", false).unwrap();
        assert_eq!(c1.status, TaskStatus::Claimed);
        assert_eq!(c1.owner.as_deref(), Some("codex"));
        assert!(claim_task(&dir, "01", "claude", false).is_err());
        let c1_takeover = claim_task(&dir, "01", "claude", true).unwrap();
        assert_eq!(c1_takeover.owner.as_deref(), Some("claude"));

        // Release -> open again
        let r1 = release_task(&dir, "01").unwrap();
        assert_eq!(r1.status, TaskStatus::Open);
        assert_eq!(r1.owner, None);

        // Claim and complete
        claim_task(&dir, "01", "codex", false).unwrap();
        let d1 = complete_task(&dir, "01").unwrap();
        assert_eq!(d1.status, TaskStatus::Done);
        assert!(claim_task(&dir, "01", "codex", true).is_err());

        // Counts only include open & claimed
        let counts = counts_by_project(&load_tasks(&dir).unwrap());
        assert_eq!(
            counts.get("sam"),
            Some(&TaskCounts {
                open: 1,
                claimed: 0
            })
        );
        assert_eq!(
            counts.get("global"),
            Some(&TaskCounts {
                open: 1,
                claimed: 0
            })
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
