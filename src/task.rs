use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::git_ro::{AnchorSince, CodeAnchor};
use crate::hash::Sha256;
use crate::json::JsonValue;
use crate::registry::require_registered;
use crate::time::now_rfc3339_utc;

static ID_SEQ: AtomicU64 = AtomicU64::new(1);

const HEADER: &str = "# GTD Tasks\n\n\
<!-- Managed by `gtd`. Append-only progress logs live in progress/<id>.md. -->\n";
const PROGRESS_MARK: &str = "<!-- gtd-progress ";
pub const MAX_TITLE_CHARS: usize = 256;
pub const TASK_TEXT_SOFT_LIMIT_BYTES: usize = 4096;
const STALE_LOCK_AGE_SECS: u64 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Open,
    InProgress,
    Done,
    Rejected,
    Blocked,
}

impl TaskStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskStatus::Open => "open",
            TaskStatus::InProgress => "in_progress",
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
            TaskStatus::InProgress => "[@]",
            TaskStatus::Done => "[x]",
            TaskStatus::Rejected => "[~]",
            TaskStatus::Blocked => "[?]",
        }
    }

    fn marker(&self) -> &'static str {
        match self {
            TaskStatus::Open => "- [ ] ",
            TaskStatus::InProgress => "- [@] ",
            TaskStatus::Done => "- [x] ",
            TaskStatus::Rejected => "- [~] ",
            TaskStatus::Blocked => "- [?] ",
        }
    }
}

pub const NO_EXTERNAL_REQUESTER: &str =
    "this task has no external requester. Use 'gtd update <id> --release' to hand off unfinished work.";
pub const LOCAL_REPLY: &str =
    "reply target cannot be the same as the task project. Use 'gtd update' for local updates.";
pub const RESPONSE_CANNOT_ASK_BACK: &str =
    "this task is a response. Use 'gtd ask -p <project>' to send a new, self-contained request.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskKind {
    Request,
    Response,
}

impl TaskKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Response => "response",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseResolution {
    AskBack,
    Done,
    Rejected,
    Blocked,
}

impl CloseResolution {
    pub fn to_status(self) -> TaskStatus {
        match self {
            CloseResolution::Done => TaskStatus::Done,
            CloseResolution::Rejected => TaskStatus::Rejected,
            CloseResolution::AskBack | CloseResolution::Blocked => TaskStatus::Blocked,
        }
    }

    fn reply_prefix(self) -> &'static str {
        match self {
            CloseResolution::Done => "reply",
            CloseResolution::Rejected => "rejected",
            CloseResolution::Blocked => "blocked",
            CloseResolution::AskBack => "Clarification requested",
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressEvent {
    Start,
    Progress,
    Release,
}

impl ProgressEvent {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProgressEvent::Start => "start",
            ProgressEvent::Progress => "progress",
            ProgressEvent::Release => "release",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressEntry {
    pub at: String,
    pub event: ProgressEvent,
    pub by: Option<String>,
    pub anchor: Option<CodeAnchor>,
    pub note: Option<String>,
}

impl ProgressEntry {
    pub fn heading_meta(&self) -> String {
        match (self.by.as_deref(), self.event) {
            (Some(by), ProgressEvent::Start) => format!(" ({by}, started)"),
            (None, ProgressEvent::Start) => " (started)".to_string(),
            (Some(by), ProgressEvent::Release) => format!(" ({by}, released)"),
            (None, ProgressEvent::Release) => " (released)".to_string(),
            (Some(by), ProgressEvent::Progress) => format!(" ({by})"),
            (None, ProgressEvent::Progress) => String::new(),
        }
    }

    pub fn to_json(&self, since: Option<&AnchorSince>) -> JsonValue {
        let mut fields = vec![
            ("at", JsonValue::Str(self.at.clone())),
            ("event", JsonValue::Str(self.event.as_str().to_string())),
            ("by", JsonValue::opt_str(self.by.as_deref())),
            ("note", JsonValue::opt_str(self.note.as_deref())),
            (
                "anchor",
                self.anchor
                    .as_ref()
                    .map(CodeAnchor::to_json)
                    .unwrap_or(JsonValue::Null),
            ),
        ];
        if let Some(s) = since {
            fields.push(("since", s.to_json()));
        }
        JsonValue::obj(fields)
    }
}

#[derive(Debug, Clone)]
pub struct ProgressOutcome {
    pub task: TaskItem,
    pub entry: Option<ProgressEntry>,
    pub previous_update_at: Option<String>,
    pub started: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskItem {
    pub kind: TaskKind,
    pub id: String,
    pub thread: Option<String>,
    pub status: TaskStatus,
    pub date: String,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub project: String,
    pub owner: Option<String>,
    pub title: String,
    pub git_head: Option<String>,
    pub from: Option<String>,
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
    pub from: Option<String>,
    pub reply_to: Vec<String>,
    pub body: Option<String>,
    pub attachments: Vec<AttachmentRef>,
}

#[derive(Debug, Clone)]
pub struct ForwardTaskParams {
    pub id: String,
    pub targets: Vec<String>,
    pub from: Option<String>,
    pub inherit_reply: bool,
    pub extra_reply_to: Vec<String>,
    pub new_title: Option<String>,
    pub scope_project: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ForwardTaskOutcome {
    pub source_id: String,
    pub source_project: String,
    pub tasks: Vec<TaskItem>,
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

    /// Allowlist dispatch metadata. Recipient activity and reply routes stay private.
    pub fn to_sent_json(&self) -> JsonValue {
        JsonValue::obj(vec![
            ("id", JsonValue::Str(self.id.clone())),
            ("status", JsonValue::Str(self.status.as_str().into())),
            ("date", JsonValue::Str(self.date.clone())),
            ("created_at", JsonValue::opt_str(self.created_at.as_deref())),
            ("project", JsonValue::Str(self.project.clone())),
            ("title", JsonValue::Str(self.title.clone())),
        ])
    }

    /// Compact summary for `gtd tasks --json` / `gtd forward --json`: omits `body` and `result`.
    pub fn to_summary_json(&self, include_thread: bool) -> JsonValue {
        let mut fields = vec![("id", JsonValue::Str(self.id.clone()))];
        fields.push(("kind", JsonValue::Str(self.kind.as_str().into())));
        if include_thread {
            fields.push(("from", JsonValue::opt_str(self.from.as_deref())));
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
        let mut fields = vec![("id", JsonValue::Str(self.id.clone()))];
        fields.push(("kind", JsonValue::Str(self.kind.as_str().into())));
        if include_thread {
            fields.push(("from", JsonValue::opt_str(self.from.as_deref())));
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
        let owner_tag = match (&self.status, &self.owner) {
            (TaskStatus::InProgress, Some(o)) if !o.is_empty() => format!(" [by:{o}]"),
            _ => String::new(),
        };
        let mut out = format!(
            "{}`{}` `{}` `@{}`{} {}\n",
            self.status.marker(),
            self.id,
            self.date,
            self.project,
            owner_tag,
            self.title
        );
        out.push_str(&format!("  kind: `{}`\n", self.kind.as_str()));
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
        if let Some(head) = self.git_head.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!("  git: `{head}`\n"));
        }
        if let Some(from) = &self.from {
            out.push_str(&format!("  from: `{from}`\n"));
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

// The last reference may have been removed between staging a file and taking the lock.
fn check_stored_attachments(root: &Path, attachments: &[AttachmentRef]) -> Result<(), String> {
    if attachments
        .iter()
        .any(|a| !attachments_dir(root).join(&a.blob).is_file())
    {
        return Err("attachment no longer available; retry the operation".into());
    }
    Ok(())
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
        fs::copy(&src, &dst).map_err(|e| format!("failed to export '{}': {e}", att.name))?;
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

pub fn progress_dir(root: &Path) -> PathBuf {
    root.join("progress")
}

pub fn progress_path(root: &Path, id: &str) -> PathBuf {
    progress_dir(root).join(format!("{}.md", id.to_ascii_lowercase()))
}

/// Delete only records belonging to the named registration. Never resolve its target path.
pub(crate) fn remove_project(root: &Path, name: &str, with_tasks: bool) -> Result<usize, String> {
    let _lock = TaskLock::acquire(root)?;
    let mut projects = crate::registry::load_registry(root)?;
    let pos = projects
        .iter()
        .position(|p| p.name == name)
        .ok_or_else(|| format!("project '{name}' is not registered"))?;
    let (removed, mut kept): (Vec<_>, Vec<_>) = load_tasks(root)?
        .into_iter()
        .partition(|t| t.project == name);
    let mut pending = 0;
    for task in &mut kept {
        if task.from.as_deref() == Some(name) {
            task.from = None;
            pending += 1;
        }
        task.reply_to.retain(|alias| {
            if alias == name {
                pending += 1;
                false
            } else {
                true
            }
        });
    }
    if !removed.is_empty() || pending != 0 {
        if !with_tasks {
            return Err(format!("project '{name}' has {} task(s) and {pending} return or reply route(s); use --with-tasks to delete them", removed.len()));
        }
        let mut files = HashSet::new();
        let mut blobs = HashSet::new();
        for item in &removed {
            if item.id.len() != 6 || !item.id.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("invalid stored task ID".into());
            }
            files.insert(progress_path(root, &item.id));
            for att in item.attachments.iter().chain(&item.result_attachments) {
                if att.blob.len() != 16 || !att.blob.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err("invalid stored attachment ID".into());
                }
                blobs.insert(&att.blob);
            }
        }
        for item in &kept {
            for att in item.attachments.iter().chain(&item.result_attachments) {
                blobs.remove(&att.blob);
            }
        }
        files.extend(
            blobs
                .into_iter()
                .map(|blob| attachments_dir(root).join(blob)),
        );
        if files
            .iter()
            .any(|p| p.parent().is_some_and(Path::is_symlink))
        {
            return Err("cannot remove task data through a symlink".into());
        }
        // Commit the index first so interruption never leaves tasks without a registered owner.
        save_tasks_unlocked(root, &kept)?;
        for file in files {
            match fs::remove_file(file) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("task index updated but project still registered: failed to remove task data: {e}")),
            }
        }
    }
    projects.remove(pos);
    crate::registry::save_registry(root, &projects)?;
    Ok(removed.len())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TaskCounts {
    pub open: usize,
    pub in_progress: usize,
}

fn tasks_path(root: &Path) -> PathBuf {
    root.join("TASKS.md")
}

pub(crate) struct TaskLock {
    path: PathBuf,
}

impl TaskLock {
    pub(crate) fn acquire(root: &Path) -> Result<Self, String> {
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
    let items = parse_tasks_md(&content)?;
    let owners: HashSet<_> = items.iter().map(|item| &item.project).collect();
    require_registered(root, owners)?;
    Ok(items)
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

fn generate_task_id(root: &Path, items: &[TaskItem], project: &str, title: &str) -> String {
    loop {
        let seq = ID_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let mut hasher = Sha256::new();
        hasher.update(
            format!(
                "{}:{}:{}:{}:{}",
                std::process::id(),
                nanos,
                seq,
                project,
                title
            )
            .as_bytes(),
        );
        let candidate: String = hasher.finalize_hex().chars().take(6).collect();
        if !items.iter().any(|it| ids_match(&it.id, &candidate))
            && !progress_path(root, &candidate).exists()
        {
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
            return Err(LOCAL_REPLY.into());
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
    if let Some(ref text) = body {
        if text.len() > TASK_TEXT_SOFT_LIMIT_BYTES {
            eprintln!(
                "warning: task body is {} bytes (recommended <= {} bytes); keep TASKS.md lightweight and use `--attach` for large payloads",
                text.len(),
                TASK_TEXT_SOFT_LIMIT_BYTES
            );
        }
    }

    let _lock = TaskLock::acquire(root)?;
    check_stored_attachments(root, &params.attachments)?;
    require_registered(
        root,
        std::iter::once(&params.project)
            .chain(&params.from)
            .chain(&reply_to),
    )?;
    let mut items = load_tasks(root)?;
    let id = generate_task_id(root, &items, &params.project, &trimmed);
    let now_ts = now_rfc3339_utc();
    let date: String = now_ts.chars().take(10).collect();
    let item = TaskItem {
        kind: TaskKind::Request,
        id,
        thread,
        status: TaskStatus::Open,
        date,
        created_at: Some(now_ts.clone()),
        updated_at: Some(now_ts),
        from: params.from,
        project: params.project,
        owner: None,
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

fn format_progress_marker(entry: &ProgressEntry) -> String {
    let mut s = format!(
        "{}at={} event={}",
        PROGRESS_MARK,
        entry.at,
        entry.event.as_str()
    );
    if let Some(ref by) = entry.by {
        let safe = sanitize_owner(by);
        s.push_str(" by=");
        s.push_str(&safe);
    }
    if let Some(ref anchor) = entry.anchor {
        s.push_str(&anchor.format_attrs());
    }
    s.push_str(" -->");
    s
}

fn parse_progress_marker(
    meta_line: &str,
) -> Option<(String, ProgressEvent, Option<String>, Option<CodeAnchor>)> {
    let inner = meta_line.trim().strip_suffix("-->")?.trim();
    let mut at = None;
    let mut event = ProgressEvent::Progress;
    let mut by = None;
    let tokens: Vec<&str> = inner.split_ascii_whitespace().collect();
    for &tok in &tokens {
        if let Some((k, v)) = tok.split_once('=') {
            match k {
                "at" if !v.is_empty() => at = Some(v.to_string()),
                "event" => match v {
                    "start" => event = ProgressEvent::Start,
                    "release" => event = ProgressEvent::Release,
                    _ => event = ProgressEvent::Progress,
                },
                "by" if !v.is_empty() => by = Some(v.to_string()),
                _ => {}
            }
        }
    }
    let at = at?;
    let anchor = CodeAnchor::parse_attrs(tokens.into_iter());
    Some((at, event, by, anchor))
}

/// Loads append-only progress entries from `progress/<id>.md`.
pub fn load_progress(root: &Path, id: &str) -> Result<Vec<ProgressEntry>, String> {
    let path = progress_path(root, id);
    let content = match fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("failed to read progress log: {e}")),
    };
    let mut out = Vec::new();
    let mut parts = content.split(PROGRESS_MARK);
    let _preamble = parts.next();
    for part in parts {
        let Some((meta, rest)) = part.split_once('\n') else {
            continue;
        };
        let Some((at, event, by, anchor)) = parse_progress_marker(meta) else {
            continue;
        };
        let rest_trimmed = rest.trim_end();
        let body = if rest_trimmed.starts_with("## ") {
            rest_trimmed
                .split_once('\n')
                .map(|(_, b)| b.trim_start_matches('\n'))
                .unwrap_or("")
        } else {
            rest_trimmed
        };
        let note = if body.trim().is_empty() {
            None
        } else {
            Some(body.to_string())
        };
        out.push(ProgressEntry {
            at,
            event,
            by,
            anchor,
            note,
        });
    }
    Ok(out)
}

fn append_progress_entry(root: &Path, id: &str, entry: &ProgressEntry) -> Result<(), String> {
    let dir = progress_dir(root);
    fs::create_dir_all(&dir).map_err(|e| format!("failed to create progress dir: {e}"))?;
    let path = progress_path(root, id);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("failed to open progress log: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match file.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(15));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err("timed out waiting for progress log lock".to_string());
            }
            Err(e) => return Err(format!("failed to lock progress log: {e}")),
        }
    }
    let marker = format_progress_marker(entry);
    let heading_meta = entry.heading_meta();
    let mut chunk = format!("\n{marker}\n## {}{heading_meta}\n", entry.at);
    if let Some(ref note) = entry.note {
        chunk.push('\n');
        chunk.push_str(note);
        chunk.push('\n');
    }
    file.write_all(chunk.as_bytes())
        .and_then(|_| file.sync_data())
        .map_err(|e| format!("failed to append progress log: {e}"))?;
    Ok(())
}

/// Append notes and real transitions under the task lock. A retry alone is read-only.
pub fn record_progress(
    root: &Path,
    id: &str,
    owner: Option<&str>,
    note: Option<String>,
    anchor: Option<CodeAnchor>,
    action: ProgressEvent,
    scope_project: Option<&str>,
) -> Result<ProgressOutcome, String> {
    let cleaned_note = normalize_optional_text(note);
    if cleaned_note
        .as_deref()
        .is_some_and(|s| s.contains(PROGRESS_MARK) || s.contains('\0'))
    {
        return Err("invalid progress note: contains NUL or reserved entry marker".to_string());
    }

    // Serialize the append with removal, close and forwarding, even without an index rewrite.
    let _lock = TaskLock::acquire(root)?;
    let mut items = load_tasks(root)?;
    let current = items
        .iter_mut()
        .find(|it| ids_match(&it.id, id) && scope_project.is_none_or(|p| p == it.project))
        .ok_or_else(|| format!("task '{id}' not found"))?;
    if current.status.is_closed() {
        return Err(format!(
            "task '{}' is already {}",
            current.id,
            current.status.as_str()
        ));
    }
    let event = match (current.status, action) {
        (TaskStatus::Open, ProgressEvent::Start) => ProgressEvent::Start,
        (TaskStatus::InProgress, ProgressEvent::Release) => ProgressEvent::Release,
        _ => ProgressEvent::Progress,
    };

    if action == ProgressEvent::Progress && cleaned_note.is_none() {
        return Err("update note cannot be empty. Provide a note, --start or --release".into());
    }
    // Snapshot the last update before an optional retry note advances the log.
    let previous_update_at = if action != event {
        let last = load_progress(root, &current.id)?
            .pop()
            .map(|e| e.at)
            .or_else(|| current.updated_at.clone())
            .or_else(|| current.created_at.clone());
        if cleaned_note.is_none() {
            return Ok(ProgressOutcome {
                task: current.clone(),
                entry: None,
                started: false,
                previous_update_at: last,
            });
        }
        last
    } else {
        None
    };

    let sanitized_owner = owner.map(sanitize_owner);
    let now_ts = now_rfc3339_utc();
    let entry = ProgressEntry {
        at: now_ts.clone(),
        event,
        by: sanitized_owner.clone(),
        anchor,
        note: cleaned_note,
    };

    // Always append to progress/<id>.md first so progress history is preserved even on failure.
    append_progress_entry(root, &current.id, &entry)?;

    match event {
        ProgressEvent::Start => {
            current.status = TaskStatus::InProgress;
            current.owner = sanitized_owner;
        }
        ProgressEvent::Release => {
            current.status = TaskStatus::Open;
            current.owner = None;
        }
        ProgressEvent::Progress => {}
    }
    if event != ProgressEvent::Progress {
        current.updated_at = Some(now_ts);
    }
    let task = current.clone();
    if event != ProgressEvent::Progress {
        save_tasks_unlocked(root, &items)?;
    }
    Ok(ProgressOutcome {
        task,
        entry: Some(entry),
        previous_update_at,
        started: event == ProgressEvent::Start,
    })
}

/// Close and dispatch in one index write. AskBack sends a question to the direct
/// sender. Other resolutions send results to subscribers.
pub fn close_task(
    root: &Path,
    id: &str,
    resolution: CloseResolution,
    result: Option<String>,
    result_attachments: Vec<AttachmentRef>,
    scope_project: Option<&str>,
) -> Result<CloseTaskOutcome, String> {
    let cleaned_result = normalize_optional_text(result);
    if let Some(ref text) = cleaned_result {
        if text.len() > TASK_TEXT_SOFT_LIMIT_BYTES {
            eprintln!(
                "warning: task result is {} bytes (recommended <= {} bytes); keep TASKS.md lightweight and use `--attach` for large payloads",
                text.len(),
                TASK_TEXT_SOFT_LIMIT_BYTES
            );
        }
    }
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

    if items[pos].status.is_closed() {
        return Err(format!(
            "task '{id}' is already {}",
            items[pos].status.as_str()
        ));
    }
    // A clarification goes only to the direct sender, even with multiple result subscribers.
    let recipients = if resolution == CloseResolution::AskBack {
        if items[pos].kind == TaskKind::Response {
            return Err(RESPONSE_CANNOT_ASK_BACK.into());
        }
        if cleaned_result.is_none() {
            return Err("question cannot be empty".into());
        }
        let sender = items[pos]
            .from
            .as_ref()
            .filter(|alias| **alias != items[pos].project)
            .ok_or(NO_EXTERNAL_REQUESTER)?;
        check_stored_attachments(root, &items[pos].attachments)?;
        vec![sender.clone()]
    } else {
        items[pos].reply_to.clone()
    };
    if !recipients.is_empty() {
        require_registered(root, &recipients)?;
    }
    check_stored_attachments(root, &result_attachments)?;
    let now_ts = now_rfc3339_utc();
    items[pos].status = resolution.to_status();
    items[pos].owner = None;
    items[pos].updated_at = Some(now_ts.clone());
    if cleaned_result.is_some() {
        items[pos].result = cleaned_result.clone();
    }
    if !result_attachments.is_empty() {
        items[pos].result_attachments.extend(result_attachments);
    }
    let updated = items[pos].clone();

    let mut reply_tasks = Vec::new();
    if !recipients.is_empty() {
        let date: String = now_ts.chars().take(10).collect();
        let prefix = resolution.reply_prefix();
        let reply_title: String = format!("[{prefix}] {}", updated.title)
            .chars()
            .take(MAX_TITLE_CHARS)
            .collect();
        let (reply_body, attachments) = if resolution == CloseResolution::AskBack {
            // Include the full title here because the prefixed display title may be truncated.
            let question = updated.result.as_deref().expect("validated question");
            let mut body = format!(
                "Question\n{question}\n\nOriginal request\n{}",
                updated.title
            );
            if let Some(details) = &updated.body {
                body.push_str("\n\n");
                body.push_str(details);
            }
            (body, &updated.attachments)
        } else {
            let body = updated
                .result
                .clone()
                .unwrap_or_else(|| format!("Task closed as {}.", updated.status.as_str()));
            (body, &updated.result_attachments)
        };
        let thread_id = updated.effective_thread().to_string();
        for target_proj in &recipients {
            if target_proj.is_empty() || target_proj == &updated.project {
                continue;
            }
            let reply_id = generate_task_id(root, &items, target_proj, &reply_title);
            let reply = TaskItem {
                kind: TaskKind::Response,
                id: reply_id,
                thread: Some(thread_id.clone()),
                status: TaskStatus::Open,
                date: date.clone(),
                created_at: Some(now_ts.clone()),
                updated_at: Some(now_ts.clone()),
                project: target_proj.clone(),
                owner: None,
                title: reply_title.clone(),
                git_head: None,
                from: Some(updated.project.clone()),
                reply_to: Vec::new(),
                body: Some(reply_body.clone()),
                result: None,
                attachments: attachments.clone(),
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

/// Copy the request to fresh tasks, leaving the source and its progress intact.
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

    let source_id = items[pos].id.clone();
    let source_project = items[pos].project.clone();

    if targets.len() == 1
        && targets[0] == source_project
        && cleaned_title.is_none()
        && params.inherit_reply
        && params.extra_reply_to.is_empty()
    {
        return Err(format!(
            "task '{source_id}' is already in project '{source_project}'"
        ));
    }
    let mut merged_reply_to = if params.inherit_reply {
        items[pos].reply_to.clone()
    } else {
        Vec::new()
    };
    for raw in &params.extra_reply_to {
        let t = raw.trim();
        if !t.is_empty() && !merged_reply_to.iter().any(|r| r == t) {
            merged_reply_to.push(t.to_string());
        }
    }

    require_registered(
        root,
        targets.iter().chain(&merged_reply_to).chain(&params.from),
    )?;
    let now_ts = now_rfc3339_utc();
    let src = items[pos].clone();
    let inherited_thread = src.effective_thread().to_string();
    let effective_title = cleaned_title.unwrap_or(src.title);
    let mut created = Vec::with_capacity(targets.len());
    for target in targets {
        let new_id = generate_task_id(root, &items, &target, &effective_title);
        let target_reply_to: Vec<String> = merged_reply_to
            .iter()
            .filter(|r| *r != &target)
            .cloned()
            .collect();
        let cloned = TaskItem {
            kind: TaskKind::Request,
            id: new_id,
            thread: Some(inherited_thread.clone()),
            status: TaskStatus::Open,
            date: now_ts[..10].to_string(),
            created_at: Some(now_ts.clone()),
            updated_at: Some(now_ts.clone()),
            from: params.from.clone().filter(|sender| sender != &target),
            project: target,
            owner: None,
            title: effective_title.clone(),
            git_head: None,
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
    let mut map: BTreeMap<String, TaskCounts> = BTreeMap::new();
    for item in items {
        let entry = map.entry(item.project.clone()).or_default();
        match item.status {
            TaskStatus::Open => entry.open += 1,
            TaskStatus::InProgress => entry.in_progress += 1,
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

fn parse_tasks_md(content: &str) -> Result<Vec<TaskItem>, String> {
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
                if let Some(val) = indented.strip_prefix("kind:") {
                    current.kind = match val.trim().trim_matches('`') {
                        "request" => TaskKind::Request,
                        "response" => TaskKind::Response,
                        _ => return Err(format!("invalid task kind for '{}'", current.id)),
                    };
                    continue;
                } else if let Some(val) = indented.strip_prefix("thread:") {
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
                } else if let Some(val) = indented.strip_prefix("git:") {
                    let v = val.trim();
                    let parsed = parse_backtick_token(v)
                        .map(|(tok, _)| tok.to_string())
                        .unwrap_or_else(|| v.to_string());
                    if !parsed.is_empty() {
                        current.git_head = Some(parsed);
                    }
                    continue;
                } else if let Some(val) = indented.strip_prefix("from:") {
                    current.from =
                        parse_backtick_token(val.trim()).map(|(alias, _)| alias.to_string());
                    continue;
                } else if let Some(val) = indented.strip_prefix("reply_to:") {
                    for part in val.split(',') {
                        let v = part.trim();
                        let raw = parse_backtick_token(v).map(|(tok, _)| tok).unwrap_or(v);
                        let cleaned = raw.strip_prefix('@').unwrap_or(raw).trim();
                        if !cleaned.is_empty() && !current.reply_to.iter().any(|r| r == cleaned) {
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
            (TaskStatus::InProgress, r.trim())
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

        let (project, after_proj) = parse_backtick_token(after_date)
            .and_then(|(token, rest)| token.strip_prefix('@').map(|p| (p, rest.trim())))
            .filter(|(p, _)| !p.is_empty())
            .ok_or_else(|| format!("invalid task '{id}': missing project"))?;
        let project = project.to_string();

        let (owner, title) = if let Some(rest_by) = after_proj.strip_prefix("[by:") {
            if let Some(end) = rest_by.find(']') {
                let who = rest_by[..end].trim().to_string();
                let title = rest_by[end + 1..].trim().to_string();
                (if who.is_empty() { None } else { Some(who) }, title)
            } else {
                (None, after_proj.to_string())
            }
        } else {
            (None, after_proj.to_string())
        };

        items.push(TaskItem {
            kind: TaskKind::Request,
            id,
            thread: None,
            status,
            date,
            created_at: None,
            updated_at: None,
            project,
            owner,
            title,
            git_head: None,
            from: None,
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
    Ok(items)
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

    fn register(root: &Path, names: &[&str]) {
        fs::create_dir_all(root).unwrap();
        let entries: Vec<_> = names
            .iter()
            .map(|name| crate::registry::ProjectEntry {
                name: name.to_string(),
                path: root.join(name),
                explicit_dir: true,
                tags: vec![],
            })
            .collect();
        crate::registry::save_registry(root, &entries).unwrap();
    }

    #[test]
    fn project_is_required_on_disk() {
        for line in [
            "- [ ] `abc123` no project",
            "- [ ] `abc123` `2026-01-01` `@` empty",
        ] {
            assert!(parse_tasks_md(line)
                .unwrap_err()
                .contains("missing project"));
        }
    }

    #[test]
    fn reject_unregistered_task_owner_without_rewriting() {
        let root = env::temp_dir().join(format!("gtd_unknown_owner_{}", std::process::id()));
        register(&root, &["present"]);
        let line = "- [ ] `abc123` `2026-01-01` `@missing` example";
        fs::write(tasks_path(&root), line).unwrap();
        assert!(load_tasks(&root).unwrap_err().contains("is not registered"));
        assert_eq!(fs::read_to_string(tasks_path(&root)).unwrap(), line);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn test_task_lifecycle_and_atomic_claim() {
        let dir = env::temp_dir().join(format!("gtd_task_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        register(&dir, &["sam", "notes", "host"]);
        let t1 = add_task(
            &dir,
            AddTaskParams {
                from: None,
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
                from: None,
                project: "notes".into(),
                title: "notes task".into(),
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
                from: None,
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
                from: None,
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
                from: None,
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

        // Progress on t1: open -> in_progress, appends to progress/<id>.md
        let anchor1 = CodeAnchor {
            head: Some("11111112222222".into()),
            branch: Some("main".into()),
            dirty: Some(false),
        };
        let p1 = record_progress(
            &dir,
            &t1.id,
            Some("codex"),
            Some("start auth refactor".into()),
            Some(anchor1.clone()),
            ProgressEvent::Start,
            Some("sam"),
        )
        .unwrap();
        assert_eq!(p1.task.status, TaskStatus::InProgress);
        assert_eq!(p1.task.owner.as_deref(), Some("codex"));
        assert!(p1.started);
        assert_eq!(p1.entry.as_ref().unwrap().event, ProgressEvent::Start);
        assert_eq!(p1.entry.as_ref().unwrap().anchor, Some(anchor1.clone()));
        // Cross-project progress is rejected
        assert!(record_progress(
            &dir,
            &t1.id,
            Some("codex"),
            None,
            None,
            ProgressEvent::Start,
            Some("other")
        )
        .is_err());

        // Second progress entry on in_progress task appends to progress/<id>.md without rewriting TASKS.md
        let tasks_before = fs::read_to_string(tasks_path(&dir)).unwrap();
        let p2 = record_progress(
            &dir,
            &t1.id,
            Some("codex"),
            Some("migrated middleware\nleft unit tests".into()),
            None,
            ProgressEvent::Progress,
            Some("sam"),
        )
        .unwrap();
        assert!(!p2.started);
        assert_eq!(fs::read_to_string(tasks_path(&dir)).unwrap(), tasks_before);

        // Release transitions in_progress -> open AND preserves progress/<id>.md by appending release entry
        let r1 = record_progress(
            &dir,
            &t1.id,
            Some("codex"),
            Some("pausing for hotfix".into()),
            None,
            ProgressEvent::Release,
            Some("sam"),
        )
        .unwrap();
        assert_eq!(r1.task.status, TaskStatus::Open);
        assert_eq!(r1.task.owner, None);
        assert_eq!(r1.entry.as_ref().unwrap().event, ProgressEvent::Release);

        // Progress log kept all 3 entries intact
        let entries = load_progress(&dir, &t1.id).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].event, ProgressEvent::Start);
        assert_eq!(entries[0].note.as_deref(), Some("start auth refactor"));
        assert_eq!(entries[0].anchor, Some(anchor1));
        assert_eq!(
            entries[1].note.as_deref(),
            Some("migrated middleware\nleft unit tests")
        );
        assert_eq!(entries[2].event, ProgressEvent::Release);
        assert_eq!(entries[2].note.as_deref(), Some("pausing for hotfix"));

        // Resume progress and close -> no token required, records result & attachments, auto-replies to @host
        let src_att = dir.join("preview.png");
        fs::write(&src_att, b"\x89PNGfake-image-bytes").unwrap();
        let stored_att = store_attachment(&dir, &src_att, 1024 * 1024).unwrap();
        assert_eq!(stored_att.name, "preview.png");

        let p3 = record_progress(
            &dir,
            &t1.id,
            Some("codex"),
            None,
            None,
            ProgressEvent::Start,
            Some("sam"),
        )
        .unwrap();
        assert!(p3.started);
        assert_eq!(p3.task.status, TaskStatus::InProgress);

        let outcome = close_task(
            &dir,
            &t1.id,
            CloseResolution::Done,
            Some("exported staticIcon(id:)".into()),
            vec![stored_att],
            Some("sam"),
        )
        .unwrap();
        assert_eq!(outcome.task.status, TaskStatus::Done);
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
        assert_eq!(reply.from.as_deref(), Some("sam"));
        assert_eq!(reply.body.as_deref(), Some("exported staticIcon(id:)"));
        assert_eq!(reply.attachments.len(), 1);
        assert_eq!(reply.attachments[0].name, "preview.png");

        // Export attachments to a temp dir
        let export_dir = dir.join("exported");
        let exported = export_task_attachments(&dir, reply, &export_dir).unwrap();
        assert_eq!(exported.len(), 1);
        assert_eq!(fs::read(&exported[0]).unwrap(), b"\x89PNGfake-image-bytes");

        // Closed task rejects new progress
        assert!(record_progress(
            &dir,
            &t1.id,
            Some("codex"),
            None,
            None,
            ProgressEvent::Start,
            Some("sam")
        )
        .is_err());

        // Closing an already-closed task does not duplicate the auto-reply
        let before = load_tasks(&dir).unwrap().len();
        assert!(close_task(
            &dir,
            &t1.id,
            CloseResolution::Done,
            None,
            Vec::new(),
            Some("sam")
        )
        .is_err());
        assert_eq!(load_tasks(&dir).unwrap().len(), before);

        // Counts only include open & in_progress
        let counts = counts_by_project(&load_tasks(&dir).unwrap());
        assert_eq!(
            counts.get("sam"),
            Some(&TaskCounts {
                open: 1,
                in_progress: 0
            })
        );
        assert_eq!(
            counts.get("notes"),
            Some(&TaskCounts {
                open: 1,
                in_progress: 0
            })
        );
        assert_eq!(
            counts.get("host"),
            Some(&TaskCounts {
                open: 1,
                in_progress: 0
            })
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_forward_passthrough_fanout_and_multi_reply() {
        let dir = env::temp_dir().join(format!("gtd_forward_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        register(&dir, &["a", "b", "c", "d", "hq", "web", "ios"]);
        let att_src = dir.join("spec.txt");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&att_src, b"openapi-spec-content").unwrap();
        let att = store_attachment(&dir, &att_src, 1024 * 1024).unwrap();

        // 1. A adds task to B with --reply (reply_to = [A]). B starts progress, then forwards to C without token (transparent: reply_to stays [A]).
        let t = add_task(
            &dir,
            AddTaskParams {
                from: Some("a".into()),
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

        record_progress(
            &dir,
            &t.id,
            Some("worker-b"),
            Some("checking".into()),
            None,
            ProgressEvent::Start,
            Some("b"),
        )
        .unwrap();

        let fwd = forward_task(
            &dir,
            ForwardTaskParams {
                from: Some("b".into()),
                inherit_reply: true,
                id: t.id.clone(),
                targets: vec!["c".into()],
                extra_reply_to: Vec::new(),
                new_title: None,
                scope_project: Some("b".into()),
            },
        )
        .unwrap();
        assert_eq!(fwd.tasks.len(), 1);
        assert_ne!(fwd.tasks[0].id, t.id);
        assert_eq!(
            get_task(&dir, &t.id, None).unwrap().status,
            TaskStatus::InProgress
        );
        assert_eq!(fwd.tasks[0].project, "c");
        assert_eq!(fwd.tasks[0].from.as_deref(), Some("b"));
        assert!(fwd.tasks[0].git_head.is_none());
        assert!(fwd.tasks[0].owner.is_none());
        assert_eq!(fwd.tasks[0].status, TaskStatus::Open);
        assert_eq!(fwd.tasks[0].body.as_deref(), Some("secret payload from A"));
        assert_eq!(fwd.tasks[0].attachments.len(), 1);
        assert_eq!(fwd.tasks[0].reply_to, vec!["a".to_string()]);

        // 2. Now admin forwards from C to D and appends itself ("hq") to reply_to -> [a, hq]
        let fwd2 = forward_task(
            &dir,
            ForwardTaskParams {
                from: Some("hq".into()),
                inherit_reply: true,
                id: fwd.tasks[0].id.clone(),
                targets: vec!["d".into()],
                extra_reply_to: vec!["hq".into()],
                new_title: Some("fix login timeout (routed to d)".into()),
                scope_project: None,
            },
        )
        .unwrap();
        assert_eq!(fwd2.tasks[0].project, "d");
        assert_eq!(
            fwd2.tasks[0].reply_to,
            vec!["a".to_string(), "hq".to_string()]
        );

        // D closes as blocked -> notifies BOTH a and hq with [blocked @d#...] and inherits thread_id
        let closed = close_task(
            &dir,
            &fwd2.tasks[0].id,
            CloseResolution::Blocked,
            Some("missing webhook secret spec".into()),
            vec![att.clone()],
            Some("d"),
        )
        .unwrap();
        assert_eq!(closed.task.status, TaskStatus::Blocked);
        assert_eq!(closed.reply_tasks.len(), 2);
        let reply_projects: Vec<&str> = closed
            .reply_tasks
            .iter()
            .map(|r| r.project.as_str())
            .collect();
        assert_eq!(reply_projects, vec!["a", "hq"]);
        assert!(closed.reply_tasks[0].title.starts_with("[blocked]"));
        assert_eq!(closed.reply_tasks[0].effective_thread(), t.id);
        assert_eq!(closed.reply_tasks[1].effective_thread(), t.id);
        assert_eq!(
            closed.reply_tasks[0].body.as_deref(),
            Some("missing webhook secret spec")
        );
        assert_eq!(
            closed.reply_tasks[1].body.as_deref(),
            Some("missing webhook secret spec")
        );
        assert_eq!(closed.reply_tasks[0].attachments.len(), 1);
        assert_eq!(closed.reply_tasks[1].attachments.len(), 1);

        // Closed task cannot be forwarded
        assert!(forward_task(
            &dir,
            ForwardTaskParams {
                from: Some("hq".into()),
                inherit_reply: true,
                id: fwd2.tasks[0].id.clone(),
                targets: vec!["e".into()],
                extra_reply_to: Vec::new(),
                new_title: None,
                scope_project: None,
            }
        )
        .is_err());

        // 3. Fan-out forward to multiple targets keeps source and clones payload + thread_id
        let hq_reply_id = closed.reply_tasks[1].id.clone();
        let fanout = forward_task(
            &dir,
            ForwardTaskParams {
                from: Some("hq".into()),
                inherit_reply: true,
                id: hq_reply_id.clone(),
                targets: vec!["web".into(), "ios".into()],
                extra_reply_to: vec!["hq".into()],
                new_title: None,
                scope_project: None,
            },
        )
        .unwrap();
        assert_eq!(fanout.tasks.len(), 2);
        assert_eq!(fanout.tasks[0].project, "web");
        assert_eq!(fanout.tasks[1].project, "ios");
        assert_ne!(fanout.tasks[0].id, fanout.tasks[1].id);
        assert_eq!(fanout.tasks[0].effective_thread(), t.id);
        assert_eq!(fanout.tasks[1].effective_thread(), t.id);
        assert_eq!(
            fanout.tasks[0].body.as_deref(),
            Some("missing webhook secret spec")
        );
        assert_eq!(
            fanout.tasks[1].body.as_deref(),
            Some("missing webhook secret spec")
        );
        assert_eq!(fanout.tasks[0].attachments.len(), 1);
        assert_eq!(fanout.tasks[1].attachments.len(), 1);
        assert_eq!(fanout.tasks[0].reply_to, vec!["hq".to_string()]);
        assert_eq!(fanout.tasks[1].reply_to, vec!["hq".to_string()]);
        // Original hq reply task is retained
        assert!(get_task(&dir, &hq_reply_id, None).is_ok());

        // 4. Reject resolution emits [rejected @web#...] with [~] marker and inherits thread_id
        let rej = close_task(
            &dir,
            &fanout.tasks[0].id,
            CloseResolution::Rejected,
            Some("out of scope for web".into()),
            Vec::new(),
            Some("web"),
        )
        .unwrap();
        assert_eq!(rej.task.status, TaskStatus::Rejected);
        assert_eq!(rej.reply_tasks.len(), 1);
        assert!(rej.reply_tasks[0].title.starts_with("[rejected]"));
        assert_eq!(rej.reply_tasks[0].effective_thread(), t.id);

        // Verify thread visibility toggle in JSON
        let with_thread = rej.reply_tasks[0].to_summary_json(true).to_pretty_string();
        let without_thread = rej.reply_tasks[0].to_summary_json(false).to_pretty_string();
        assert!(with_thread.contains("\"thread\""));
        assert!(!without_thread.contains("\"thread\""));

        let _ = fs::remove_dir_all(&dir);
    }
}
