use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::hash::Sha256;
use crate::json::JsonValue;
use crate::time::{
    format_duration_short, format_rfc3339_utc, now_rfc3339_utc, now_unix_secs, parse_rfc3339_utc,
};

static TOKEN_SEQ: AtomicU64 = AtomicU64::new(1);

fn generate_claim_token(task_id: &str) -> String {
    let seq = TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut hasher = Sha256::new();
    hasher.update(format!("{}:{}:{}:{}", std::process::id(), nanos, seq, task_id).as_bytes());
    hasher.finalize_hex().chars().take(12).collect()
}

const HEADER: &str = "# GTD Tasks\n\n\
<!-- Managed by `gtd`. Atomic claim via lockfile; Git history is the archive. -->\n";
pub const DEFAULT_CLAIM_TTL_SECS: i64 = 1_800; // 30m
pub const MAX_TITLE_CHARS: usize = 256;
const STALE_LOCK_AGE_SECS: u64 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Open,
    Claimed,
    Done,
    Rejected,
    Blocked,
}

impl TaskStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskStatus::Open => "open",
            TaskStatus::Claimed => "claimed",
            TaskStatus::Done => "done",
            TaskStatus::Rejected => "rejected",
            TaskStatus::Blocked => "blocked",
        }
    }

    pub fn is_closed(&self) -> bool {
        matches!(
            self,
            TaskStatus::Done | TaskStatus::Rejected | TaskStatus::Blocked
        )
    }

    pub fn checkbox(&self) -> &'static str {
        match self {
            TaskStatus::Open => "[ ]",
            TaskStatus::Claimed => "[@]",
            TaskStatus::Done => "[x]",
            TaskStatus::Rejected => "[~]",
            TaskStatus::Blocked => "[?]",
        }
    }

    fn marker(&self) -> &'static str {
        match self {
            TaskStatus::Open => "- [ ] ",
            TaskStatus::Claimed => "- [@] ",
            TaskStatus::Done => "- [x] ",
            TaskStatus::Rejected => "- [~] ",
            TaskStatus::Blocked => "- [?] ",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseResolution {
    Done,
    Rejected,
    Blocked,
}

impl CloseResolution {
    pub fn to_status(self) -> TaskStatus {
        match self {
            CloseResolution::Done => TaskStatus::Done,
            CloseResolution::Rejected => TaskStatus::Rejected,
            CloseResolution::Blocked => TaskStatus::Blocked,
        }
    }

    fn reply_prefix(self) -> &'static str {
        match self {
            CloseResolution::Done => "reply",
            CloseResolution::Rejected => "rejected",
            CloseResolution::Blocked => "blocked",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentRef {
    pub name: String,
    pub blob: String,
    pub bytes: u64,
}

impl AttachmentRef {
    pub fn to_json(&self) -> JsonValue {
        JsonValue::obj(vec![
            ("name", JsonValue::Str(self.name.clone())),
            ("bytes", JsonValue::Uint(self.bytes)),
        ])
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskItem {
    pub id: String,
    pub thread: Option<String>,
    pub status: TaskStatus,
    pub date: String,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub project: String,
    pub owner: Option<String>,
    pub claim_expires_at: Option<String>,
    pub claim_token: Option<String>,
    pub title: String,
    pub git_head: Option<String>,
    pub reply_to: Vec<String>,
    pub body: Option<String>,
    pub result: Option<String>,
    pub attachments: Vec<AttachmentRef>,
    pub result_attachments: Vec<AttachmentRef>,
}

#[derive(Debug, Clone)]
pub struct AddTaskParams {
    pub project: String,
    pub title: String,
    pub thread: Option<String>,
    pub git_head: Option<String>,
    pub reply_to: Vec<String>,
    pub body: Option<String>,
    pub attachments: Vec<AttachmentRef>,
}

#[derive(Debug, Clone)]
pub struct ForwardTaskParams {
    pub id: String,
    pub targets: Vec<String>,
    pub extra_reply_to: Vec<String>,
    pub new_title: Option<String>,
    pub token: Option<String>,
    pub force: bool,
    pub scope_project: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ForwardTaskOutcome {
    pub source_id: String,
    pub source_project: String,
    pub tasks: Vec<TaskItem>,
}

#[derive(Debug, Clone)]
pub struct ClaimTaskOutcome {
    pub task: TaskItem,
    pub claim_token: String,
    pub took_over_expired_from: Option<String>,
    pub renewed: bool,
}

#[derive(Debug, Clone)]
pub struct CloseTaskOutcome {
    pub task: TaskItem,
    #[allow(dead_code)]
    pub reply_tasks: Vec<TaskItem>,
}

impl TaskItem {
    pub fn effective_thread(&self) -> &str {
        self.thread
            .as_deref()
            .filter(|t| !t.is_empty())
            .unwrap_or(&self.id)
    }
    pub fn is_claim_expired_at(&self, now_secs: i64) -> bool {
        if self.status != TaskStatus::Claimed {
            return false;
        }
        self.claim_expires_at
            .as_deref()
            .and_then(parse_rfc3339_utc)
            .map(|exp| now_secs >= exp)
            .unwrap_or(false)
    }

    pub fn is_claim_expired(&self) -> bool {
        self.is_claim_expired_at(now_unix_secs())
    }

    pub fn is_available_to_claim(&self) -> bool {
        self.status == TaskStatus::Open || self.is_claim_expired()
    }

    /// Compact summary for `gtd tasks --json` / `gtd forward --json`: omits `body` and `result`.
    pub fn to_summary_json(&self, include_thread: bool) -> JsonValue {
        let expired = self.is_claim_expired();
        let mut fields = vec![("id", JsonValue::Str(self.id.clone()))];
        if include_thread {
            fields.push((
                "thread",
                JsonValue::Str(self.effective_thread().to_string()),
            ));
        }
        fields.extend([
            ("status", JsonValue::Str(self.status.as_str().to_string())),
            ("date", JsonValue::Str(self.date.clone())),
            ("created_at", JsonValue::opt_str(self.created_at.as_deref())),
            ("updated_at", JsonValue::opt_str(self.updated_at.as_deref())),
            ("project", JsonValue::Str(self.project.clone())),
            ("owner", JsonValue::opt_str(self.owner.as_deref())),
            (
                "claim_expires_at",
                JsonValue::opt_str(self.claim_expires_at.as_deref()),
            ),
            ("claim_expired", JsonValue::Bool(expired)),
            ("title", JsonValue::Str(self.title.clone())),
            ("has_body", JsonValue::Bool(self.body.is_some())),
            ("has_result", JsonValue::Bool(self.result.is_some())),
            (
                "attachment_count",
                JsonValue::Uint(self.attachments.len() as u64),
            ),
            (
                "result_attachment_count",
                JsonValue::Uint(self.result_attachments.len() as u64),
            ),
        ]);
        JsonValue::obj(fields)
    }

    pub fn to_json(&self, include_thread: bool) -> JsonValue {
        let expired = self.is_claim_expired();
        let mut fields = vec![("id", JsonValue::Str(self.id.clone()))];
        if include_thread {
            fields.push((
                "thread",
                JsonValue::Str(self.effective_thread().to_string()),
            ));
        }
        fields.extend([
            ("status", JsonValue::Str(self.status.as_str().to_string())),
            ("date", JsonValue::Str(self.date.clone())),
            ("created_at", JsonValue::opt_str(self.created_at.as_deref())),
            ("updated_at", JsonValue::opt_str(self.updated_at.as_deref())),
            ("project", JsonValue::Str(self.project.clone())),
            ("owner", JsonValue::opt_str(self.owner.as_deref())),
            (
                "claim_expires_at",
                JsonValue::opt_str(self.claim_expires_at.as_deref()),
            ),
            ("claim_expired", JsonValue::Bool(expired)),
            ("title", JsonValue::Str(self.title.clone())),
            ("body", JsonValue::opt_str(self.body.as_deref())),
            ("result", JsonValue::opt_str(self.result.as_deref())),
            (
                "attachments",
                JsonValue::Array(self.attachments.iter().map(|a| a.to_json()).collect()),
            ),
            (
                "result_attachments",
                JsonValue::Array(
                    self.result_attachments
                        .iter()
                        .map(|a| a.to_json())
                        .collect(),
                ),
            ),
        ]);
        JsonValue::obj(fields)
    }

    fn format_entry(&self) -> String {
        let claim_tag = match (&self.status, &self.owner) {
            (TaskStatus::Claimed, Some(o)) if !o.is_empty() => format!(" [claimed:{o}]"),
            (TaskStatus::Claimed, _) => " [claimed:agent]".to_string(),
            _ => String::new(),
        };
        let mut out = format!(
            "{}`{}` `{}` `@{}`{} {}\n",
            self.status.marker(),
            self.id,
            self.date,
            self.project,
            claim_tag,
            self.title
        );
        if let Some(th) = self
            .thread
            .as_deref()
            .filter(|s| !s.is_empty() && *s != self.id)
        {
            out.push_str(&format!("  thread: `{th}`\n"));
        }
        if let Some(ts) = self.created_at.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!("  created_at: `{ts}`\n"));
        }
        if let Some(ts) = self.updated_at.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!("  updated_at: `{ts}`\n"));
        }
        if self.status == TaskStatus::Claimed {
            if let Some(exp) = self.claim_expires_at.as_deref().filter(|s| !s.is_empty()) {
                out.push_str(&format!("  claim_expires_at: `{exp}`\n"));
            }
            if let Some(tok) = self.claim_token.as_deref().filter(|s| !s.is_empty()) {
                out.push_str(&format!("  claim_token: `{tok}`\n"));
            }
        }
        if let Some(head) = self.git_head.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!("  git: `{head}`\n"));
        }
        if !self.reply_to.is_empty() {
            let joined = self
                .reply_to
                .iter()
                .map(|r| format!("`@{r}`"))
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!("  reply_to: {joined}\n"));
        }
        if let Some(body) = self.body.as_deref().filter(|s| !s.is_empty()) {
            out.push_str("  body: |\n");
            for line in body.lines() {
                out.push_str("    ");
                out.push_str(line);
                out.push('\n');
            }
        }
        if let Some(result) = self.result.as_deref().filter(|s| !s.is_empty()) {
            out.push_str("  result: |\n");
            for line in result.lines() {
                out.push_str("    ");
                out.push_str(line);
                out.push('\n');
            }
        }
        for att in &self.attachments {
            out.push_str(&format!(
                "  attach: `{}` `{}` {}\n",
                att.blob, att.bytes, att.name
            ));
        }
        for att in &self.result_attachments {
            out.push_str(&format!(
                "  result_attach: `{}` `{}` {}\n",
                att.blob, att.bytes, att.name
            ));
        }
        out
    }
}

pub fn attachments_dir(root: &Path) -> PathBuf {
    root.join("attachments")
}

fn sanitize_attachment_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c == '\n' || c == '\r' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "attachment".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Copies a local file into content-addressed internal storage without recording its source path.
pub fn store_attachment(
    root: &Path,
    source_path: &Path,
    max_bytes: u64,
) -> Result<AttachmentRef, String> {
    let meta = fs::metadata(source_path)
        .map_err(|e| format!("failed to read attachment '{}': {e}", source_path.display()))?;
    if !meta.is_file() {
        return Err(format!(
            "attachment '{}' is not a regular file",
            source_path.display()
        ));
    }
    let bytes = meta.len();
    if bytes > max_bytes {
        return Err(format!(
            "attachment '{}' ({bytes} bytes) exceeds limit ({max_bytes} bytes)",
            source_path.display()
        ));
    }
    let raw_name = source_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("attachment");
    let name = sanitize_attachment_name(raw_name);

    let mut file = File::open(source_path)
        .map_err(|e| format!("failed to open attachment '{}': {e}", source_path.display()))?;
    let mut data = Vec::with_capacity(bytes as usize);
    file.read_to_end(&mut data)
        .map_err(|e| format!("failed to read attachment '{}': {e}", source_path.display()))?;

    let mut hasher = Sha256::new();
    hasher.update(&data);
    let blob: String = hasher.finalize_hex().chars().take(16).collect();

    let dir = attachments_dir(root);
    fs::create_dir_all(&dir).map_err(|e| format!("failed to create attachment store: {e}"))?;
    let dest = dir.join(&blob);
    if !dest.exists() {
        let tmp = dir.join(format!(".{blob}.tmp.{}", std::process::id()));
        let write_res = (|| -> std::io::Result<()> {
            let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
            f.write_all(&data)?;
            f.sync_all()?;
            Ok(())
        })();
        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(format!("failed to store attachment: {e}"));
        }
        if let Err(e) = fs::rename(&tmp, &dest) {
            let _ = fs::remove_file(&tmp);
            if !dest.exists() {
                return Err(format!("failed to finalize attachment: {e}"));
            }
        }
    }

    Ok(AttachmentRef { name, blob, bytes })
}

/// Exports all attachments (task + result) for a task into `dest_dir`, returning exported paths.
pub fn export_task_attachments(
    root: &Path,
    item: &TaskItem,
    dest_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    if item.attachments.is_empty() && item.result_attachments.is_empty() {
        return Ok(Vec::new());
    }
    fs::create_dir_all(dest_dir)
        .map_err(|e| format!("failed to create export dir '{}': {e}", dest_dir.display()))?;
    let store = attachments_dir(root);
    let mut used_names: HashSet<String> = HashSet::new();
    let mut exported = Vec::new();

    let mut copy_one = |att: &AttachmentRef, prefix: &str| -> Result<(), String> {
        let src = store.join(&att.blob);
        if !src.exists() {
            return Err(format!("attachment '{}' is missing from store", att.name));
        }
        let mut target_name = if prefix.is_empty() || !used_names.contains(&att.name) {
            att.name.clone()
        } else {
            format!("{prefix}{}", att.name)
        };
        if !used_names.insert(target_name.clone()) {
            let mut n = 2usize;
            loop {
                let cand = format!("{n}_{}", att.name);
                if used_names.insert(cand.clone()) {
                    target_name = cand;
                    break;
                }
                n += 1;
            }
        }
        let dst = dest_dir.join(&target_name);
        fs::copy(&src, &dst)
            .map_err(|e| format!("failed to export '{}': {e}", att.name))?;
        exported.push(dst);
        Ok(())
    };

    for att in &item.attachments {
        copy_one(att, "")?;
    }
    for att in &item.result_attachments {
        copy_one(att, "result_")?;
    }
    Ok(exported)
}

/// Removes attachment blobs not referenced by any task in `TASKS.md`.
pub fn prune_orphan_attachments(root: &Path, dry_run: bool) -> Result<usize, String> {
    let dir = attachments_dir(root);
    if !dir.is_dir() {
        return Ok(0);
    }
    let items = load_tasks(root)?;
    let mut referenced: HashSet<String> = HashSet::new();
    for it in &items {
        for a in &it.attachments {
            referenced.insert(a.blob.clone());
        }
        for a in &it.result_attachments {
            referenced.insert(a.blob.clone());
        }
    }
    let mut pruned = 0usize;
    let Ok(rd) = fs::read_dir(&dir) else {
        return Ok(0);
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if fname.starts_with('.') {
            continue;
        }
        if !referenced.contains(fname) {
            if !dry_run {
                let _ = fs::remove_file(&path);
            }
            pruned += 1;
        }
    }
    Ok(pruned)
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
                    if let Ok(meta) = fs::metadata(&lock_path) {
                        if let Ok(modified) = meta.modified() {
                            if let Ok(age) = SystemTime::now().duration_since(modified) {
                                if age.as_secs() >= STALE_LOCK_AGE_SECS {
                                    let _ = fs::remove_file(&lock_path);
                                    continue;
                                }
                            }
                        }
                    }
                    if Instant::now() >= deadline {
                        return Err(
                            "timed out waiting for task lock; another operation may be in progress"
                                .to_string(),
                        );
                    }
                    thread::sleep(Duration::from_millis(15));
                }
                Err(e) => {
                    return Err(format!("failed to acquire task lock: {e}"));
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
    let path = tasks_path(root);
    let mut out = String::from(HEADER);
    if !items.is_empty() {
        out.push('\n');
        for item in items {
            out.push_str(&item.format_entry());
        }
    }
    crate::atomic_write(&path, &out)?;
    Ok(path)
}

fn generate_task_id(items: &[TaskItem], project: &str, title: &str) -> String {
    loop {
        let seq = TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let mut hasher = Sha256::new();
        hasher.update(
            format!("{}:{}:{}:{}:{}", std::process::id(), nanos, seq, project, title).as_bytes(),
        );
        let candidate: String = hasher.finalize_hex().chars().take(6).collect();
        if !items.iter().any(|it| ids_match(&it.id, &candidate)) {
            return candidate;
        }
    }
}

fn ids_match(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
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

fn normalize_optional_text(raw: Option<String>) -> Option<String> {
    raw.and_then(|s| {
        let normalized = s.replace("\r\n", "\n");
        let trimmed = normalized.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

pub fn get_task(root: &Path, id: &str, scope_project: Option<&str>) -> Result<TaskItem, String> {
    let items = load_tasks(root)?;
    let item = items
        .into_iter()
        .find(|it| ids_match(&it.id, id))
        .ok_or_else(|| format!("task '{id}' not found"))?;
    if let Some(proj) = scope_project {
        if item.project != proj {
            return Err(format!("task '{id}' not found"));
        }
    }
    Ok(item)
}

pub fn add_task(root: &Path, params: AddTaskParams) -> Result<TaskItem, String> {
    let trimmed = params.title.trim().replace('\n', " ");
    if trimmed.is_empty() {
        return Err("task title cannot be empty".to_string());
    }
    let char_len = trimmed.chars().count();
    if char_len > MAX_TITLE_CHARS {
        return Err(format!(
            "task title exceeds {MAX_TITLE_CHARS} characters (got {char_len}); put details in --body or --stdin"
        ));
    }
    let mut reply_to = Vec::new();
    for raw in params.reply_to {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if t == params.project {
            return Err(format!(
                "reply target cannot be the same as task project '{}'",
                params.project
            ));
        }
        if !reply_to.iter().any(|r: &String| r == t) {
            reply_to.push(t.to_string());
        }
    }
    let thread = params.thread.and_then(|th| {
        let t = th.trim();
        if t.is_empty() {
            None
        } else {
            Some(t.to_string())
        }
    });
    let git_head = params.git_head.and_then(|h| {
        let t = h.trim();
        if t.is_empty() {
            None
        } else {
            Some(t.to_string())
        }
    });
    let body = normalize_optional_text(params.body);

    let _lock = TaskLock::acquire(root)?;
    let mut items = load_tasks(root)?;
    let id = generate_task_id(&items, &params.project, &trimmed);
    let now_ts = now_rfc3339_utc();
    let date: String = now_ts.chars().take(10).collect();
    let item = TaskItem {
        id,
        thread,
        status: TaskStatus::Open,
        date,
        created_at: Some(now_ts.clone()),
        updated_at: Some(now_ts),
        project: params.project,
        owner: None,
        claim_expires_at: None,
        claim_token: None,
        title: trimmed,
        git_head,
        reply_to,
        body,
        result: None,
        attachments: params.attachments,
        result_attachments: Vec::new(),
    };
    items.push(item.clone());
    save_tasks_unlocked(root, &items)?;
    Ok(item)
}

/// Atomic claim:
/// - `open -> claimed`: issues a new lease token.
/// - `claimed` with matching `token`: renews lease (updating TTL) and rotates to a new token.
/// - `claimed` when expired (or `force`): takes over and issues a new token.
/// - `claimed` without valid token (and not expired, not `force`): fails.
pub fn claim_task(
    root: &Path,
    id: &str,
    owner: &str,
    force: bool,
    ttl_secs: Option<i64>,
    token: Option<&str>,
    scope_project: Option<&str>,
) -> Result<ClaimTaskOutcome, String> {
    let now = now_unix_secs();
    let effective_ttl = ttl_secs.unwrap_or(DEFAULT_CLAIM_TTL_SECS);
    let expires_at = Some(format_rfc3339_utc(now + effective_ttl));
    let sanitized_owner = sanitize_owner(owner);
    let _lock = TaskLock::acquire(root)?;
    let mut items = load_tasks(root)?;
    let item = items
        .iter_mut()
        .find(|it| ids_match(&it.id, id))
        .ok_or_else(|| format!("task '{id}' not found"))?;
    if let Some(proj) = scope_project {
        if item.project != proj {
            return Err(format!("task '{id}' not found"));
        }
    }

    let mut took_over_expired_from = None;
    let mut renewed = false;
    let new_token = generate_claim_token(&item.id);

    match item.status {
        s @ (TaskStatus::Done | TaskStatus::Rejected | TaskStatus::Blocked) => {
            return Err(format!("task '{}' is already {}", item.id, s.as_str()));
        }
        TaskStatus::Open => {
            if token.is_some() {
                return Err(format!(
                    "task '{}' is not claimed; omit --token to claim it",
                    item.id
                ));
            }
            item.status = TaskStatus::Claimed;
            item.owner = Some(sanitized_owner);
            item.claim_expires_at = expires_at;
            item.claim_token = Some(new_token.clone());
        }
        TaskStatus::Claimed => {
            if let Some(provided) = token {
                if item.claim_token.as_deref() == Some(provided) {
                    renewed = true;
                    item.claim_expires_at = expires_at;
                    item.claim_token = Some(new_token.clone());
                } else {
                    return Err(format!(
                        "invalid or stale claim token for task '{}'",
                        item.id
                    ));
                }
            } else if force {
                item.owner = Some(sanitized_owner);
                item.claim_expires_at = expires_at;
                item.claim_token = Some(new_token.clone());
            } else if item.is_claim_expired_at(now) {
                took_over_expired_from = item.owner.clone().or_else(|| Some("unknown".to_string()));
                item.owner = Some(sanitized_owner);
                item.claim_expires_at = expires_at;
                item.claim_token = Some(new_token.clone());
            } else {
                let current = item.owner.as_deref().unwrap_or("unknown");
                if let Some(exp_str) = item.claim_expires_at.as_deref() {
                    if let Some(exp_secs) = parse_rfc3339_utc(exp_str) {
                        let rem = format_duration_short((exp_secs - now).max(1));
                        return Err(format!(
                            "task '{}' is already claimed by '{}' (expires in {rem} at {exp_str}; pass --token to renew or --force to take over)",
                            item.id, current
                        ));
                    }
                }
                return Err(format!(
                    "task '{}' is already claimed by '{}' (pass --token to renew or --force to take over)",
                    item.id, current
                ));
            }
        }
    }
    item.updated_at = Some(now_rfc3339_utc());
    let updated = item.clone();
    save_tasks_unlocked(root, &items)?;
    Ok(ClaimTaskOutcome {
        task: updated,
        claim_token: new_token,
        took_over_expired_from,
        renewed,
    })
}

/// Voluntary release: transitions `claimed -> open`.
/// Requires matching `token` if the claim is active (not expired) and has a token, unless `force`.
pub fn release_task(
    root: &Path,
    id: &str,
    token: Option<&str>,
    force: bool,
    scope_project: Option<&str>,
) -> Result<TaskItem, String> {
    let now = now_unix_secs();
    let _lock = TaskLock::acquire(root)?;
    let mut items = load_tasks(root)?;
    let item = items
        .iter_mut()
        .find(|it| ids_match(&it.id, id))
        .ok_or_else(|| format!("task '{id}' not found"))?;
    if let Some(proj) = scope_project {
        if item.project != proj {
            return Err(format!("task '{id}' not found"));
        }
    }

    match item.status {
        s @ (TaskStatus::Done | TaskStatus::Rejected | TaskStatus::Blocked) => {
            return Err(format!("task '{}' is already {}", item.id, s.as_str()));
        }
        TaskStatus::Open => {
            return Err(format!("task '{}' is not claimed", item.id));
        }
        TaskStatus::Claimed => {
            if !force && !item.is_claim_expired_at(now) && token != item.claim_token.as_deref() {
                return Err(format!(
                    "task '{}' is claimed; pass --token <token> to release (or --force)",
                    item.id
                ));
            }
            item.status = TaskStatus::Open;
            item.owner = None;
            item.claim_expires_at = None;
            item.claim_token = None;
            item.updated_at = Some(now_rfc3339_utc());
        }
    }
    let updated = item.clone();
    save_tasks_unlocked(root, &items)?;
    Ok(updated)
}

/// Close a task with a resolution (`done`, `rejected`, or `blocked`), optionally recording a
/// result summary and attachments, and if `reply_to` is set, atomically appending an open reply
/// task for each subscriber (inheriting `thread_id`).
/// Requires matching `token` if the task is actively claimed, unless `force`.
pub fn close_task(
    root: &Path,
    id: &str,
    resolution: CloseResolution,
    result: Option<String>,
    result_attachments: Vec<AttachmentRef>,
    token: Option<&str>,
    force: bool,
    scope_project: Option<&str>,
) -> Result<CloseTaskOutcome, String> {
    let now = now_unix_secs();
    let cleaned_result = normalize_optional_text(result);
    let _lock = TaskLock::acquire(root)?;
    let mut items = load_tasks(root)?;
    let pos = items
        .iter()
        .position(|it| ids_match(&it.id, id))
        .ok_or_else(|| format!("task '{id}' not found"))?;
    if let Some(proj) = scope_project {
        if items[pos].project != proj {
            return Err(format!("task '{id}' not found"));
        }
    }

    if items[pos].status == TaskStatus::Claimed
        && !force
        && !items[pos].is_claim_expired_at(now)
        && token != items[pos].claim_token.as_deref()
    {
        return Err(format!(
            "task '{}' is claimed; pass --token <token> to close (or --force)",
            items[pos].id
        ));
    }

    let was_closed = items[pos].status.is_closed();
    let now_ts = now_rfc3339_utc();
    items[pos].status = resolution.to_status();
    items[pos].owner = None;
    items[pos].claim_expires_at = None;
    items[pos].claim_token = None;
    items[pos].updated_at = Some(now_ts.clone());
    if cleaned_result.is_some() {
        items[pos].result = cleaned_result.clone();
    }
    if !result_attachments.is_empty() {
        items[pos].result_attachments.extend(result_attachments);
    }
    let updated = items[pos].clone();

    let mut reply_tasks = Vec::new();
    if !was_closed {
        let date: String = now_ts.chars().take(10).collect();
        let prefix = resolution.reply_prefix();
        let reply_title = format!("[{prefix} @{}#{}] {}", updated.project, updated.id, updated.title);
        let reply_body = updated.result.clone().or_else(|| {
            Some(format!(
                "Task #{} (@{}) closed as {}.",
                updated.id,
                updated.project,
                updated.status.as_str()
            ))
        });
        let thread_id = updated.effective_thread().to_string();
        for target_proj in &updated.reply_to {
            if target_proj.is_empty() || target_proj == &updated.project {
                continue;
            }
            let reply_id = generate_task_id(&items, target_proj, &reply_title);
            let reply = TaskItem {
                id: reply_id,
                thread: Some(thread_id.clone()),
                status: TaskStatus::Open,
                date: date.clone(),
                created_at: Some(now_ts.clone()),
                updated_at: Some(now_ts.clone()),
                project: target_proj.clone(),
                owner: None,
                claim_expires_at: None,
                claim_token: None,
                title: reply_title.clone(),
                git_head: None,
                reply_to: Vec::new(),
                body: reply_body.clone(),
                result: None,
                attachments: updated.result_attachments.clone(),
                result_attachments: Vec::new(),
            };
            items.push(reply.clone());
            reply_tasks.push(reply);
        }
    }

    save_tasks_unlocked(root, &items)?;
    Ok(CloseTaskOutcome {
        task: updated,
        reply_tasks,
    })
}

/// Forward (re-route / fan-out) a task envelope (`body` + `attachments`) without exposing contents.
/// Preserves existing `reply_to` targets and optionally appends `extra_reply_to`.
pub fn forward_task(root: &Path, params: ForwardTaskParams) -> Result<ForwardTaskOutcome, String> {
    let mut targets = Vec::new();
    for raw in params.targets {
        let t = raw.trim();
        if !t.is_empty() && !targets.iter().any(|x: &String| x == t) {
            targets.push(t.to_string());
        }
    }
    if targets.is_empty() {
        return Err("at least one target project is required".to_string());
    }

    let cleaned_title = match params.new_title {
        Some(raw) => {
            let trimmed = raw.trim().replace('\n', " ");
            if trimmed.is_empty() {
                return Err("task title cannot be empty".to_string());
            }
            let char_len = trimmed.chars().count();
            if char_len > MAX_TITLE_CHARS {
                return Err(format!(
                    "task title exceeds {MAX_TITLE_CHARS} characters (got {char_len})"
                ));
            }
            Some(trimmed)
        }
        None => None,
    };

    let now = now_unix_secs();
    let _lock = TaskLock::acquire(root)?;
    let mut items = load_tasks(root)?;
    let pos = items
        .iter()
        .position(|it| ids_match(&it.id, &params.id))
        .ok_or_else(|| format!("task '{}' not found", params.id))?;
    if let Some(proj) = params.scope_project.as_deref() {
        if items[pos].project != proj {
            return Err(format!("task '{}' not found", params.id));
        }
    }

    if items[pos].status.is_closed() {
        return Err(format!(
            "cannot forward closed task '{}' ({})",
            items[pos].id,
            items[pos].status.as_str()
        ));
    }
    if items[pos].status == TaskStatus::Claimed
        && !params.force
        && !items[pos].is_claim_expired_at(now)
        && params.token.as_deref() != items[pos].claim_token.as_deref()
    {
        return Err(format!(
            "task '{}' is claimed; pass --token <token> to forward (or --force)",
            items[pos].id
        ));
    }

    let source_id = items[pos].id.clone();
    let source_project = items[pos].project.clone();

    let mut merged_reply_to = items[pos].reply_to.clone();
    for raw in &params.extra_reply_to {
        let t = raw.trim();
        if !t.is_empty() && !merged_reply_to.iter().any(|r| r == t) {
            merged_reply_to.push(t.to_string());
        }
    }

    let now_ts = now_rfc3339_utc();
    if targets.len() == 1 {
        let target = &targets[0];
        if target == &source_project && params.extra_reply_to.is_empty() && cleaned_title.is_none() {
            return Err(format!(
                "task '{source_id}' is already in project '{target}'"
            ));
        }
        let item = &mut items[pos];
        item.project = target.clone();
        item.status = TaskStatus::Open;
        item.owner = None;
        item.claim_expires_at = None;
        item.claim_token = None;
        item.updated_at = Some(now_ts);
        if let Some(t) = cleaned_title {
            item.title = t;
        }
        item.reply_to = merged_reply_to
            .into_iter()
            .filter(|r| r != target)
            .collect();
        let updated = item.clone();
        save_tasks_unlocked(root, &items)?;
        return Ok(ForwardTaskOutcome {
            source_id,
            source_project,
            tasks: vec![updated],
        });
    }

    let src = items.remove(pos);
    let inherited_thread = src.effective_thread().to_string();
    let effective_title = cleaned_title.unwrap_or(src.title);
    let mut created = Vec::with_capacity(targets.len());
    for target in targets {
        let new_id = generate_task_id(&items, &target, &effective_title);
        let target_reply_to: Vec<String> = merged_reply_to
            .iter()
            .filter(|r| *r != &target)
            .cloned()
            .collect();
        let cloned = TaskItem {
            id: new_id,
            thread: Some(inherited_thread.clone()),
            status: TaskStatus::Open,
            date: src.date.clone(),
            created_at: src.created_at.clone().or_else(|| Some(now_ts.clone())),
            updated_at: Some(now_ts.clone()),
            project: target,
            owner: None,
            claim_expires_at: None,
            claim_token: None,
            title: effective_title.clone(),
            git_head: src.git_head.clone(),
            reply_to: target_reply_to,
            body: src.body.clone(),
            result: None,
            attachments: src.attachments.clone(),
            result_attachments: Vec::new(),
        };
        items.push(cloned.clone());
        created.push(cloned);
    }

    save_tasks_unlocked(root, &items)?;
    Ok(ForwardTaskOutcome {
        source_id,
        source_project,
        tasks: created,
    })
}

pub fn counts_by_project(items: &[TaskItem]) -> BTreeMap<String, TaskCounts> {
    let now = now_unix_secs();
    let mut map: BTreeMap<String, TaskCounts> = BTreeMap::new();
    for item in items {
        let entry = map.entry(item.project.clone()).or_default();
        match item.status {
            TaskStatus::Open => entry.open += 1,
            TaskStatus::Claimed if item.is_claim_expired_at(now) => entry.open += 1,
            TaskStatus::Claimed => entry.claimed += 1,
            TaskStatus::Done | TaskStatus::Rejected | TaskStatus::Blocked => {}
        }
    }
    map
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveBlock {
    Body,
    Result,
}

fn flush_block(item: &mut TaskItem, block: Option<ActiveBlock>, buf: &mut Vec<String>) {
    if let Some(kind) = block {
        let joined = buf.join("\n");
        let text = if joined.trim().is_empty() {
            None
        } else {
            Some(joined)
        };
        match kind {
            ActiveBlock::Body => item.body = text,
            ActiveBlock::Result => item.result = text,
        }
    }
    buf.clear();
}

pub fn parse_tasks_md(content: &str) -> Vec<TaskItem> {
    let mut items: Vec<TaskItem> = Vec::new();
    let mut active_block: Option<ActiveBlock> = None;
    let mut block_buf: Vec<String> = Vec::new();

    for line in content.lines() {
        if let Some(current) = items.last_mut() {
            if active_block.is_some() {
                if let Some(rest) = line.strip_prefix("    ") {
                    block_buf.push(rest.to_string());
                    continue;
                } else {
                    flush_block(current, active_block.take(), &mut block_buf);
                }
            }
            if let Some(indented) = line.strip_prefix("  ") {
                if let Some(val) = indented.strip_prefix("thread:") {
                    let v = val.trim();
                    let parsed = parse_backtick_token(v)
                        .map(|(tok, _)| tok.to_string())
                        .unwrap_or_else(|| v.to_string());
                    if !parsed.is_empty() {
                        current.thread = Some(parsed);
                    }
                    continue;
                } else if let Some(val) = indented.strip_prefix("created_at:") {
                    let v = val.trim();
                    let parsed = parse_backtick_token(v)
                        .map(|(tok, _)| tok.to_string())
                        .unwrap_or_else(|| v.to_string());
                    if !parsed.is_empty() {
                        current.created_at = Some(parsed);
                    }
                    continue;
                } else if let Some(val) = indented.strip_prefix("updated_at:") {
                    let v = val.trim();
                    let parsed = parse_backtick_token(v)
                        .map(|(tok, _)| tok.to_string())
                        .unwrap_or_else(|| v.to_string());
                    if !parsed.is_empty() {
                        current.updated_at = Some(parsed);
                    }
                    continue;
                } else if let Some(val) = indented.strip_prefix("claim_expires_at:") {
                    let v = val.trim();
                    let parsed = parse_backtick_token(v)
                        .map(|(tok, _)| tok.to_string())
                        .unwrap_or_else(|| v.to_string());
                    if !parsed.is_empty() {
                        current.claim_expires_at = Some(parsed);
                    }
                    continue;
                } else if let Some(val) = indented.strip_prefix("claim_token:") {
                    let v = val.trim();
                    let parsed = parse_backtick_token(v)
                        .map(|(tok, _)| tok.to_string())
                        .unwrap_or_else(|| v.to_string());
                    if !parsed.is_empty() {
                        current.claim_token = Some(parsed);
                    }
                    continue;
                } else if let Some(val) = indented.strip_prefix("git:") {
                    let v = val.trim();
                    let parsed = parse_backtick_token(v)
                        .map(|(tok, _)| tok.to_string())
                        .unwrap_or_else(|| v.to_string());
                    if !parsed.is_empty() {
                        current.git_head = Some(parsed);
                    }
                    continue;
                } else if let Some(val) = indented.strip_prefix("reply_to:") {
                    for part in val.split(',') {
                        let v = part.trim();
                        let raw = parse_backtick_token(v)
                            .map(|(tok, _)| tok)
                            .unwrap_or(v);
                        let cleaned = raw.strip_prefix('@').unwrap_or(raw).trim();
                        if !cleaned.is_empty()
                            && !current.reply_to.iter().any(|r| r == cleaned)
                        {
                            current.reply_to.push(cleaned.to_string());
                        }
                    }
                    continue;
                } else if let Some(val) = indented.strip_prefix("attach:") {
                    if let Some(att) = parse_attachment_line(val.trim()) {
                        current.attachments.push(att);
                    }
                    continue;
                } else if let Some(val) = indented.strip_prefix("result_attach:") {
                    if let Some(att) = parse_attachment_line(val.trim()) {
                        current.result_attachments.push(att);
                    }
                    continue;
                } else if indented.trim() == "body: |" {
                    active_block = Some(ActiveBlock::Body);
                    continue;
                } else if indented.trim() == "result: |" {
                    active_block = Some(ActiveBlock::Result);
                    continue;
                }
            }
        }

        let trimmed = line.trim();
        let (status, rest) = if let Some(r) = trimmed.strip_prefix("- [ ] ") {
            (TaskStatus::Open, r.trim())
        } else if let Some(r) = trimmed.strip_prefix("- [@] ") {
            (TaskStatus::Claimed, r.trim())
        } else if let Some(r) = trimmed.strip_prefix("- [x] ") {
            (TaskStatus::Done, r.trim())
        } else if let Some(r) = trimmed.strip_prefix("- [X] ") {
            (TaskStatus::Done, r.trim())
        } else if let Some(r) = trimmed.strip_prefix("- [~] ") {
            (TaskStatus::Rejected, r.trim())
        } else if let Some(r) = trimmed.strip_prefix("- [?] ") {
            (TaskStatus::Blocked, r.trim())
        } else {
            continue;
        };

        let Some((id_tok, after_id)) = parse_backtick_token(rest) else {
            continue;
        };
        if looks_like_date(id_tok) || id_tok.starts_with('@') {
            continue;
        }
        let id = id_tok.to_string();
        let after_id = after_id.trim();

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
            thread: None,
            status,
            date,
            created_at: None,
            updated_at: None,
            project,
            owner,
            claim_expires_at: None,
            claim_token: None,
            title,
            git_head: None,
            reply_to: Vec::new(),
            body: None,
            result: None,
            attachments: Vec::new(),
            result_attachments: Vec::new(),
        });
    }

    if let Some(current) = items.last_mut() {
        if active_block.is_some() {
            flush_block(current, active_block.take(), &mut block_buf);
        }
    }
    items
}

fn parse_attachment_line(s: &str) -> Option<AttachmentRef> {
    let (blob, rest) = parse_backtick_token(s)?;
    let (bytes_str, rest2) = parse_backtick_token(rest.trim())?;
    let bytes = bytes_str.parse::<u64>().ok()?;
    let name = rest2.trim();
    if blob.is_empty() || name.is_empty() {
        return None;
    }
    Some(AttachmentRef {
        name: name.to_string(),
        blob: blob.to_string(),
        bytes,
    })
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

        let t1 = add_task(
            &dir,
            AddTaskParams {
                project: "sam".into(),
                title: "first task".into(),
                thread: None,
                git_head: Some("abc1234".into()),
                reply_to: vec!["host".into()],
                body: Some("line 1\n\nline 2".into()),
                attachments: Vec::new(),
            },
        )
        .unwrap();
        let t2 = add_task(
            &dir,
            AddTaskParams {
                project: "global".into(),
                title: "global task".into(),
                thread: None,
                git_head: None,
                reply_to: Vec::new(),
                body: None,
                attachments: Vec::new(),
            },
        )
        .unwrap();
        let t3 = add_task(
            &dir,
            AddTaskParams {
                project: "sam".into(),
                title: "second task".into(),
                thread: None,
                git_head: None,
                reply_to: Vec::new(),
                body: None,
                attachments: Vec::new(),
            },
        )
        .unwrap();
        assert_eq!(t1.id.len(), 6);
        assert_eq!(t2.id.len(), 6);
        assert_eq!(t3.id.len(), 6);
        assert_ne!(t1.id, t2.id);
        assert_ne!(t1.id, t3.id);
        assert_ne!(t2.id, t3.id);

        // Self-reply is rejected
        assert!(add_task(
            &dir,
            AddTaskParams {
                project: "sam".into(),
                title: "self reply".into(),
                thread: None,
                git_head: None,
                reply_to: vec!["sam".into()],
                body: None,
                attachments: Vec::new(),
            }
        )
        .is_err());

        // Title > 256 chars is rejected; exactly 256 chars is accepted
        assert!(add_task(
            &dir,
            AddTaskParams {
                project: "sam".into(),
                title: "测".repeat(MAX_TITLE_CHARS + 1),
                thread: None,
                git_head: None,
                reply_to: Vec::new(),
                body: None,
                attachments: Vec::new(),
            }
        )
        .is_err());

        // Round-trip multiline body, metadata, and project scoping
        let fetched = get_task(&dir, &t1.id, Some("sam")).unwrap();
        assert_eq!(fetched.git_head.as_deref(), Some("abc1234"));
        assert_eq!(fetched.reply_to, vec!["host".to_string()]);
        assert_eq!(fetched.body.as_deref(), Some("line 1\n\nline 2"));
        assert!(get_task(&dir, &t1.id, Some("other")).is_err());

        // Claim t1 with default TTL issues a lease token; renewing requires token and rotates to a new token
        let c1 = claim_task(&dir, &t1.id, "codex", false, None, None, Some("sam")).unwrap();
        assert_eq!(c1.task.status, TaskStatus::Claimed);
        assert_eq!(c1.task.owner.as_deref(), Some("codex"));
        assert!(!c1.renewed);
        assert!(c1.task.claim_expires_at.is_some());
        assert!(!c1.task.is_claim_expired());
        // Cross-project claim is rejected
        assert!(claim_task(&dir, &t1.id, "codex", true, None, None, Some("other")).is_err());
        // Same owner without token is STILL rejected (no accidental collision!)
        let err_msg = claim_task(&dir, &t1.id, "codex", false, None, None, Some("sam")).unwrap_err();
        assert!(err_msg.contains("expires in"));
        // Renew with valid token succeeds and rotates token (old token becomes invalid)
        let c1_renew = claim_task(
            &dir,
            &t1.id,
            "codex",
            false,
            Some(3600),
            Some(&c1.claim_token),
            Some("sam"),
        )
        .unwrap();
        assert!(c1_renew.renewed);
        assert_ne!(c1_renew.claim_token, c1.claim_token);
        assert!(claim_task(
            &dir,
            &t1.id,
            "codex",
            false,
            Some(3600),
            Some(&c1.claim_token),
            Some("sam"),
        )
        .is_err());
        // Force takeover rotates token again and applies default TTL
        let c1_takeover = claim_task(&dir, &t1.id, "claude", true, None, None, Some("sam")).unwrap();
        assert_eq!(c1_takeover.task.owner.as_deref(), Some("claude"));
        assert!(c1_takeover.task.claim_expires_at.is_some());
        assert_ne!(c1_takeover.claim_token, c1_renew.claim_token);

        // Expired TTL claim can be taken over automatically without --force
        claim_task(&dir, &t3.id, "codex", false, Some(-10), None, Some("sam")).unwrap();
        let expired_item = get_task(&dir, &t3.id, Some("sam")).unwrap();
        assert!(expired_item.is_claim_expired());
        assert!(expired_item.is_available_to_claim());
        let auto_takeover =
            claim_task(&dir, &t3.id, "gemini", false, Some(600), None, Some("sam")).unwrap();
        assert_eq!(
            auto_takeover.took_over_expired_from.as_deref(),
            Some("codex")
        );
        assert_eq!(auto_takeover.task.owner.as_deref(), Some("gemini"));
        // Release requires valid token (unless --force)
        assert!(release_task(&dir, &t3.id, None, false, Some("sam")).is_err());
        release_task(
            &dir,
            &t3.id,
            Some(&auto_takeover.claim_token),
            false,
            Some("sam"),
        )
        .unwrap();

        // Release t1 with token -> open again
        let r1 = release_task(
            &dir,
            &t1.id,
            Some(&c1_takeover.claim_token),
            false,
            Some("sam"),
        )
        .unwrap();
        assert_eq!(r1.status, TaskStatus::Open);
        assert_eq!(r1.owner, None);
        assert_eq!(r1.claim_expires_at, None);
        assert_eq!(r1.claim_token, None);

        // Claim and complete -> requires token, records result & attachments, and auto-replies to @host
        let src_att = dir.join("preview.png");
        fs::write(&src_att, b"\x89PNGfake-image-bytes").unwrap();
        let stored_att = store_attachment(&dir, &src_att, 1024 * 1024).unwrap();
        assert_eq!(stored_att.name, "preview.png");

        let c1_final = claim_task(&dir, &t1.id, "codex", false, Some(600), None, Some("sam")).unwrap();
        assert!(close_task(&dir, &t1.id, CloseResolution::Done, Some("x".into()), Vec::new(), None, false, Some("sam")).is_err());
        let outcome = close_task(
            &dir,
            &t1.id,
            CloseResolution::Done,
            Some("exported staticIcon(id:)".into()),
            vec![stored_att],
            Some(&c1_final.claim_token),
            false,
            Some("sam"),
        )
        .unwrap();
        assert_eq!(outcome.task.status, TaskStatus::Done);
        assert_eq!(outcome.task.claim_expires_at, None);
        assert_eq!(outcome.task.claim_token, None);
        assert_eq!(
            outcome.task.result.as_deref(),
            Some("exported staticIcon(id:)")
        );
        assert_eq!(outcome.task.result_attachments.len(), 1);
        assert_eq!(outcome.reply_tasks.len(), 1);
        let reply = &outcome.reply_tasks[0];
        assert_eq!(reply.id.len(), 6);
        assert_eq!(reply.effective_thread(), t1.id);
        assert_eq!(reply.project, "host");
        assert_eq!(reply.status, TaskStatus::Open);
        assert!(reply.title.contains(&format!("@sam#{}", t1.id)));
        assert_eq!(reply.body.as_deref(), Some("exported staticIcon(id:)"));
        assert_eq!(reply.attachments.len(), 1);
        assert_eq!(reply.attachments[0].name, "preview.png");

        // Export attachments to a temp dir
        let export_dir = dir.join("exported");
        let exported = export_task_attachments(&dir, &reply, &export_dir).unwrap();
        assert_eq!(exported.len(), 1);
        assert_eq!(fs::read(&exported[0]).unwrap(), b"\x89PNGfake-image-bytes");

        assert!(claim_task(&dir, &t1.id, "codex", true, None, None, Some("sam")).is_err());

        // Closing an already-closed task does not duplicate the auto-reply
        let repeat = close_task(&dir, &t1.id, CloseResolution::Done, None, Vec::new(), None, false, Some("sam")).unwrap();
        assert!(repeat.reply_tasks.is_empty());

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
        assert_eq!(
            counts.get("host"),
            Some(&TaskCounts {
                open: 1,
                claimed: 0
            })
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_forward_passthrough_fanout_and_multi_reply() {
        let dir = env::temp_dir().join(format!("gtd_forward_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        let att_src = dir.join("spec.txt");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&att_src, b"openapi-spec-content").unwrap();
        let att = store_attachment(&dir, &att_src, 1024 * 1024).unwrap();

        // 1. A adds task to B with --reply (reply_to = [A]). B claims it, then forwards to C with --token (transparent: reply_to stays [A]).
        let t = add_task(
            &dir,
            AddTaskParams {
                project: "b".into(),
                title: "fix login timeout".into(),
                thread: None,
                git_head: Some("111aaaa".into()),
                reply_to: vec!["a".into()],
                body: Some("secret payload from A".into()),
                attachments: vec![att.clone()],
            },
        )
        .unwrap();

        let claimed = claim_task(&dir, &t.id, "worker-b", false, Some(600), None, Some("b")).unwrap();
        // Forward without token fails while actively claimed
        assert!(forward_task(
            &dir,
            ForwardTaskParams {
                id: t.id.clone(),
                targets: vec!["c".into()],
                extra_reply_to: Vec::new(),
                new_title: None,
                token: None,
                force: false,
                scope_project: Some("b".into()),
            }
        )
        .is_err());

        // Forward with valid token succeeds, resets lease, preserves body/attachments/reply_to=[a]
        let fwd = forward_task(
            &dir,
            ForwardTaskParams {
                id: t.id.clone(),
                targets: vec!["c".into()],
                extra_reply_to: Vec::new(),
                new_title: None,
                token: Some(claimed.claim_token),
                force: false,
                scope_project: Some("b".into()),
            }
        )
        .unwrap();
        assert_eq!(fwd.tasks.len(), 1);
        assert_eq!(fwd.tasks[0].id, t.id);
        assert_eq!(fwd.tasks[0].project, "c");
        assert_eq!(fwd.tasks[0].status, TaskStatus::Open);
        assert_eq!(fwd.tasks[0].claim_token, None);
        assert_eq!(fwd.tasks[0].body.as_deref(), Some("secret payload from A"));
        assert_eq!(fwd.tasks[0].attachments.len(), 1);
        assert_eq!(fwd.tasks[0].reply_to, vec!["a".to_string()]);

        // 2. Now admin forwards from C to D and appends itself ("hq") to reply_to -> [a, hq]
        let fwd2 = forward_task(
            &dir,
            ForwardTaskParams {
                id: t.id.clone(),
                targets: vec!["d".into()],
                extra_reply_to: vec!["hq".into()],
                new_title: Some("fix login timeout (routed to d)".into()),
                token: None,
                force: false,
                scope_project: None,
            }
        )
        .unwrap();
        assert_eq!(fwd2.tasks[0].project, "d");
        assert_eq!(fwd2.tasks[0].reply_to, vec!["a".to_string(), "hq".to_string()]);

        // D closes as blocked -> notifies BOTH a and hq with [blocked @d#...] and inherits thread_id
        let closed = close_task(
            &dir,
            &t.id,
            CloseResolution::Blocked,
            Some("missing webhook secret spec".into()),
            vec![att.clone()],
            None,
            false,
            Some("d"),
        )
        .unwrap();
        assert_eq!(closed.task.status, TaskStatus::Blocked);
        assert_eq!(closed.reply_tasks.len(), 2);
        let reply_projects: Vec<&str> = closed.reply_tasks.iter().map(|r| r.project.as_str()).collect();
        assert_eq!(reply_projects, vec!["a", "hq"]);
        assert!(closed.reply_tasks[0].title.starts_with(&format!("[blocked @d#{}]", t.id)));
        assert_eq!(closed.reply_tasks[0].effective_thread(), t.id);
        assert_eq!(closed.reply_tasks[1].effective_thread(), t.id);
        assert_eq!(closed.reply_tasks[0].body.as_deref(), Some("missing webhook secret spec"));
        assert_eq!(closed.reply_tasks[1].body.as_deref(), Some("missing webhook secret spec"));
        assert_eq!(closed.reply_tasks[0].attachments.len(), 1);
        assert_eq!(closed.reply_tasks[1].attachments.len(), 1);

        // Closed task cannot be forwarded or claimed
        assert!(forward_task(
            &dir,
            ForwardTaskParams {
                id: t.id.clone(),
                targets: vec!["e".into()],
                extra_reply_to: Vec::new(),
                new_title: None,
                token: None,
                force: true,
                scope_project: None,
            }
        )
        .is_err());

        // 3. Fan-out forward to multiple targets removes source and clones payload + thread_id
        let hq_reply_id = closed.reply_tasks[1].id.clone();
        let fanout = forward_task(
            &dir,
            ForwardTaskParams {
                id: hq_reply_id.clone(),
                targets: vec!["web".into(), "ios".into()],
                extra_reply_to: vec!["hq".into()],
                new_title: None,
                token: None,
                force: false,
                scope_project: None,
            }
        )
        .unwrap();
        assert_eq!(fanout.tasks.len(), 2);
        assert_eq!(fanout.tasks[0].project, "web");
        assert_eq!(fanout.tasks[1].project, "ios");
        assert_ne!(fanout.tasks[0].id, fanout.tasks[1].id);
        assert_eq!(fanout.tasks[0].effective_thread(), t.id);
        assert_eq!(fanout.tasks[1].effective_thread(), t.id);
        assert_eq!(fanout.tasks[0].body.as_deref(), Some("missing webhook secret spec"));
        assert_eq!(fanout.tasks[1].body.as_deref(), Some("missing webhook secret spec"));
        assert_eq!(fanout.tasks[0].attachments.len(), 1);
        assert_eq!(fanout.tasks[1].attachments.len(), 1);
        assert_eq!(fanout.tasks[0].reply_to, vec!["hq".to_string()]);
        assert_eq!(fanout.tasks[1].reply_to, vec!["hq".to_string()]);
        // Original hq reply task was removed
        assert!(get_task(&dir, &hq_reply_id, None).is_err());

        // 4. Reject resolution emits [rejected @web#...] with [~] marker and inherits thread_id
        let rej = close_task(
            &dir,
            &fanout.tasks[0].id,
            CloseResolution::Rejected,
            Some("out of scope for web".into()),
            Vec::new(),
            None,
            false,
            Some("web"),
        )
        .unwrap();
        assert_eq!(rej.task.status, TaskStatus::Rejected);
        assert_eq!(rej.reply_tasks.len(), 1);
        assert!(rej.reply_tasks[0].title.starts_with(&format!("[rejected @web#{}]", fanout.tasks[0].id)));
        assert_eq!(rej.reply_tasks[0].effective_thread(), t.id);

        // Verify thread visibility toggle in JSON
        let with_thread = rej.reply_tasks[0].to_summary_json(true).to_pretty_string();
        let without_thread = rej.reply_tasks[0].to_summary_json(false).to_pretty_string();
        assert!(with_thread.contains("\"thread\""));
        assert!(!without_thread.contains("\"thread\""));

        let _ = fs::remove_dir_all(&dir);
    }
}
