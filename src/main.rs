mod config;
mod git_ro;
mod hash;
mod help;
mod json;
mod registry;
mod rename;
mod search;
mod task;
mod time;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Crash- and power-loss-safe atomic file write:
/// writes to a sibling temp file, `sync_all()`s the file, atomically `rename`s it into place,
/// and `sync_all()`s the parent directory.
pub(crate) fn atomic_write(path: &Path, content: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("invalid target path: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{fname}.tmp.{}.{seq}", std::process::id()));

    let write_res = (|| -> io::Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "failed to write temp file {}: {e}",
            tmp_path.display()
        ));
    }

    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("failed to replace {}: {e}", path.display()));
    }

    if let Ok(dir) = File::open(parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}

use crate::config::{write_default_config_if_missing, Config};
use crate::git_ro::{capture_anchor, detect_git_worktree, format_anchor_desc, AnchorCache};
use crate::json::JsonValue;
use crate::registry::{
    load_registry, registry_path, save_registry, validate_project_name, ProjectEntry, ProjectIndex,
};
use crate::search::{build_searchable_body, search_tasks, SearchMode};
use crate::task::{
    add_task, close_task, counts_by_project, export_task_attachments, forward_task, get_task,
    load_progress, project_current_view, record_progress, render_current_content, store_attachment,
    update_task_content, AddTaskParams, CloseResolution, ContentUpdateMode, ForwardTaskParams,
    ProgressEvent, TaskEdit, TaskStatus,
};
use crate::time::{format_duration_short, now_unix_secs, parse_rfc3339_utc};

struct GlobalOpts {
    root: PathBuf,
    json: bool,
    all: bool,
    all_projects: bool,
}

fn classify_error_code(msg: &str) -> &'static str {
    match msg {
        task::LOCAL_REPLY => return "local_reply_not_allowed",
        task::RESPONSE_CANNOT_ASK_BACK => return "response_cannot_ask_back",
        task::NO_EXTERNAL_REQUESTER => return "no_external_requester",
        git_ro::UNAVAILABLE => return "git_unavailable",
        git_ro::NOT_REPO => return "not_git_repository",
        git_ro::DENIED => return "git_access_denied",
        git_ro::FAILED => return "git_detection_failed",
        _ => {}
    }
    if msg.contains("cannot forward closed task")
        || msg.contains("is already done")
        || msg.contains("is already rejected")
        || msg.contains("is already blocked")
    {
        "already_closed"
    } else if msg.contains("is already in progress") {
        "already_in_progress"
    } else if msg.contains("was renamed to") {
        "project_renamed"
    } else if msg.contains("not found") || msg.contains("is not registered") {
        "not_found"
    } else if msg.contains("timed out waiting for task lock")
        || msg.contains("timed out waiting for progress log lock")
    {
        "lock_timeout"
    } else if msg.contains("is disabled in")
        || msg.contains("cannot access repo")
        || msg.contains("is not allowed on")
    {
        "policy_denied"
    } else if msg.contains("usage:")
        || msg.contains("missing value")
        || msg.contains("unexpected argument")
        || msg.contains("cannot combine")
        || msg.contains("--if-open requires --start")
        || msg.contains("exceeds")
        || msg.contains("cannot be empty")
        || msg.contains("invalid ")
        || msg.contains("minimum ")
    {
        "invalid_argument"
    } else {
        "error"
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let json_mode = args.iter().any(|a| a == "--json");
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            if json_mode {
                let err_json = JsonValue::obj(vec![
                    (
                        "code",
                        JsonValue::Str(classify_error_code(&msg).to_string()),
                    ),
                    ("error", JsonValue::Str(msg)),
                ]);
                eprintln!("{}", err_json.to_pretty_string());
            } else {
                eprintln!("error: {msg}");
            }
            ExitCode::FAILURE
        }
    }
}

fn default_gtd_root() -> PathBuf {
    if let Ok(root) = env::var("GTD_ROOT") {
        if !root.trim().is_empty() {
            return PathBuf::from(root);
        }
    }
    if let Ok(home) = env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home).join(".gtd");
        }
    }
    if let Ok(profile) = env::var("USERPROFILE") {
        if !profile.trim().is_empty() {
            return PathBuf::from(profile).join(".gtd");
        }
    }
    PathBuf::from(".gtd")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccessMode {
    Admin,
    Worker,
}

fn detect_access_mode(cfg: &Config, root: &Path) -> AccessMode {
    if !cfg.policy.admin_repos.is_empty() {
        if let Ok(cwd) = env::current_dir() {
            if let Ok(CwdProject::Registered(entry)) = resolve_project_for_dir(root, &cwd) {
                if cfg.policy.admin_repos.contains(&entry.name) && !entry.redirected() {
                    return AccessMode::Admin;
                }
            }
        }
    }
    AccessMode::Worker
}

fn run(raw_args: Vec<String>) -> Result<(), String> {
    let mut opts = GlobalOpts {
        root: default_gtd_root(),
        json: false,
        all: false,
        all_projects: false,
    };

    let mut positional = Vec::new();
    let mut show_help = false;
    let mut i = 0;
    while i < raw_args.len() {
        match raw_args[i].as_str() {
            "--root" => {
                i += 1;
                let val = raw_args
                    .get(i)
                    .ok_or_else(|| "missing value for --root".to_string())?;
                opts.root = PathBuf::from(val);
            }
            "--json" => opts.json = true,
            "--all" => opts.all = true,
            "-A" | "--all-projects" => opts.all_projects = true,
            "-h" | "--help" => show_help = true,
            "-V" | "--version" => {
                println!("gtd {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            other => positional.push(other.to_string()),
        }
        i += 1;
    }

    let renaming = positional.first().is_some_and(|s| s == "repos")
        && positional.get(1).is_some_and(|s| s == "--rename");
    // Exclude commands staging attachments before they acquire the task lock.
    let cleaning = positional.first().is_some_and(|s| s == "remove")
        && positional.iter().any(|s| s == "--orphan-attachments");
    let _workspace = rename::enter(&opts.root, renaming || cleaning)?;
    let explicit_help = positional.first().is_some_and(|s| s == "help");
    if show_help || explicit_help {
        let cfg = Config::load(&opts.root).unwrap_or_default();
        let mode = detect_access_mode(&cfg, &opts.root);
        let topic = positional.get(usize::from(explicit_help));
        return help::print_help(mode, topic.map(String::as_str));
    }
    if positional.is_empty() || positional[0].starts_with('-') {
        positional.insert(0, "tasks".into());
    }

    if positional[0] == "init" {
        return cmd_init(&opts, &positional[1..]);
    }

    let cfg = Config::load(&opts.root)?;
    let mode = detect_access_mode(&cfg, &opts.root);
    let restricted = mode == AccessMode::Worker;
    if restricted && opts.all_projects {
        return Err("'-A/--all-projects' is disabled in worker mode".to_string());
    }

    match positional[0].as_str() {
        "repos" => cmd_repos(&opts, &cfg, &positional[1..], mode),
        "remove" => cmd_remove(&opts, &positional[1..], mode),
        "ask" => cmd_ask(&opts, &cfg, &positional[1..], mode),
        "forward" => cmd_forward(&opts, &positional[1..], mode),
        "show" => cmd_show(&opts, &positional[1..], mode),
        "search" => cmd_search(&opts, &positional[1..]),
        "tasks" => cmd_tasks(&opts, &positional[1..], mode),
        "update" => cmd_update(&opts, &positional[1..], mode),
        "close" => cmd_close(&opts, &cfg, &positional[1..], mode),
        other => Err(format!("unknown command '{other}'. Run `gtd --help`.")),
    }
}

fn ensure_workspace_initialized(root: &Path) -> Result<(), String> {
    fs::create_dir_all(root).map_err(|e| format!("failed to create {}: {e}", root.display()))?;

    let gitignore_path = root.join(".gitignore");
    if !gitignore_path.exists() {
        fs::write(
            &gitignore_path,
            ".DS_Store\n.tasks.lock\n.tasks.tmp.*\nrename.pending\n.rename.pending.tmp.*\nattachments/\n",
        )
        .map_err(|e| format!("failed to write {}: {e}", gitignore_path.display()))?;
    }

    write_default_config_if_missing(root)?;

    let reg_path = registry_path(root);
    if !reg_path.exists() {
        save_registry(root, &[])?;
    }

    Ok(())
}

fn cmd_init(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let mut explicit_dir = false;
    let mut custom_name: Option<String> = None;
    let mut raw_dir: Option<String> = None;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--dir" => explicit_dir = true,
            "--name" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --name".to_string())?;
                validate_project_name(val)?;
                custom_name = Some(val.clone());
            }
            other if raw_dir.is_none() && !other.starts_with('-') => {
                raw_dir = Some(other.to_string())
            }
            other => return Err(format!("unexpected argument '{other}'")),
        }
        idx += 1;
    }

    let target = match raw_dir {
        Some(d) => PathBuf::from(d),
        None => env::current_dir().map_err(|e| format!("failed to get current directory: {e}"))?,
    };
    let workspace_only = target == opts.root
        || target
            .canonicalize()
            .is_ok_and(|dir| opts.root.canonicalize().ok().as_ref() == Some(&dir));
    let main_repo_root = if workspace_only {
        None
    } else {
        let dir = target.canonicalize().map_err(|e| {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                git_ro::DENIED.to_string()
            } else {
                format!("invalid directory '{}': {e}", target.display())
            }
        })?;
        if !dir.metadata().map_err(git_ro::path_error)?.is_dir() {
            return Err("target path is not a directory".to_string());
        }
        if explicit_dir {
            Some(dir)
        } else {
            Some(git_ro::resolve_git_worktree(&dir)?.main_repo_root)
        }
    };

    let ws_existed = opts.root.exists();
    let _lock = task::TaskLock::acquire(&opts.root)?;
    ensure_workspace_initialized(&opts.root)?;
    let Some(main_repo_root) =
        main_repo_root.filter(|path| opts.root.canonicalize().ok().as_ref() != Some(path))
    else {
        if opts.json {
            println!(
                "{}",
                JsonValue::obj(vec![
                    ("initialized", JsonValue::Bool(true)),
                    ("already_existed", JsonValue::Bool(ws_existed)),
                    ("repo", JsonValue::Null),
                ])
                .to_pretty_string()
            );
        } else if ws_existed {
            println!("GTD workspace already initialized.");
        } else {
            println!("Initialized GTD workspace.");
        }
        return Ok(());
    };

    let mut entries = load_registry(&opts.root)?;
    if let Some(existing) = entries.iter_mut().find(|e| e.path == main_repo_root) {
        if let Some(ref alias) = custom_name {
            if existing.name != *alias {
                return Err(format!(
                    "this repo is already registered as '{}'",
                    existing.name
                ));
            }
        }
        let name = existing.name.clone();
        if explicit_dir && !existing.explicit_dir {
            existing.explicit_dir = true;
            save_registry(&opts.root, &entries)?;
        }
        if opts.json {
            println!(
                "{}",
                JsonValue::obj(vec![
                    ("initialized", JsonValue::Bool(true)),
                    ("repo", JsonValue::Str(name)),
                    ("registered", JsonValue::Bool(false)),
                    ("already_registered", JsonValue::Bool(true)),
                    ("git_initialized", JsonValue::Bool(false)),
                ])
                .to_pretty_string()
            );
        } else {
            println!("Repo `{name}` is already registered.");
        }
        return Ok(());
    }

    let name = if let Some(alias) = custom_name {
        alias
    } else {
        let raw_name = main_repo_root
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| "cannot derive repo name from directory".to_string())?;
        let sanitized = sanitize_discovered_name(raw_name);
        validate_project_name(&sanitized)?;
        sanitized
    };

    if entries.iter().any(|e| e.name == name) {
        return Err(format!(
            "repo name '{name}' is already registered for another repo; choose a different alias"
        ));
    }

    registry::check_previous_name(&entries, &name)?;
    entries.push(ProjectEntry {
        previous_names: vec![],
        name: name.clone(),
        path: main_repo_root,
        explicit_dir,
        tags: Vec::new(),
    });
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    save_registry(&opts.root, &entries)?;

    if opts.json {
        println!(
            "{}",
            JsonValue::obj(vec![
                ("initialized", JsonValue::Bool(true)),
                ("repo", JsonValue::Str(name)),
                ("registered", JsonValue::Bool(true)),
                ("already_registered", JsonValue::Bool(false)),
                ("git_initialized", JsonValue::Bool(false)),
            ])
            .to_pretty_string()
        );
    } else {
        println!("Registered repo `{name}`.");
    }
    Ok(())
}

fn sanitize_discovered_name(raw_name: &str) -> String {
    raw_name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | '`' | ',') || c.is_whitespace() || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect::<String>()
        .replace("..", "-")
}

enum CwdProject {
    Registered(ProjectEntry),
    UnregisteredGit,
    Outside,
}

impl CwdProject {
    fn into_entry(self) -> Option<ProjectEntry> {
        match self {
            Self::Registered(entry) => Some(entry),
            Self::UnregisteredGit | Self::Outside => None,
        }
    }

    fn missing_error(&self, extra: Option<&str>) -> String {
        let base = match self {
            Self::UnregisteredGit => {
                "current Git repository is not registered. Ask the user for authorization before running 'gtd init' (linked worktrees of a registered repo resolve automatically; separate clones register as distinct projects)"
            }
            Self::Outside | Self::Registered(_) => {
                "outside a registered project. Ask the user for authorization before running 'gtd init' (or 'gtd init --dir' for a non-Git directory)"
            }
        };
        match extra {
            Some(suffix) => format!("{base}; {suffix}"),
            None => base.to_string(),
        }
    }
}

fn resolve_project_for_dir(root: &Path, dir: &Path) -> Result<CwdProject, String> {
    let dir = dir
        .canonicalize()
        .map_err(|e| format!("cannot resolve current directory: {e}"))?;
    let workspace = root.canonicalize().ok();
    if workspace.as_ref().is_some_and(|w| dir.starts_with(w)) {
        return Ok(CwdProject::Outside);
    }
    let entries = load_registry(root)?;
    let nearest = entries
        .iter()
        .filter(|e| e.explicit_dir && dir.starts_with(&e.path))
        .max_by_key(|e| e.path.components().count());

    // Never let a broken nested Git checkout fall through to an enclosing project.
    let wt = match git_ro::resolve_git_worktree(&dir) {
        Ok(wt) => wt,
        Err(err) => {
            if let Some(entry) = nearest {
                for path in dir.ancestors().take_while(|p| *p != entry.path) {
                    if !path
                        .join(".git")
                        .symlink_metadata()
                        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
                    {
                        return Err(err.into());
                    }
                }
                return Ok(CwdProject::Registered(entry.clone()));
            }
            return Ok(CwdProject::Outside);
        }
    };
    if workspace
        .as_ref()
        .is_some_and(|w| wt.main_repo_root == *w || wt.worktree_root == *w)
    {
        return Ok(CwdProject::Outside);
    }
    if let Some(entry) = nearest {
        if entry.path.starts_with(&wt.worktree_root) {
            return Ok(CwdProject::Registered(entry.clone()));
        }
    }
    if let Some(existing) = entries.iter().find(|e| e.path == wt.main_repo_root) {
        return Ok(CwdProject::Registered(existing.clone()));
    }

    Ok(CwdProject::UnregisteredGit)
}

fn resolve_project_from_cwd(root: &Path) -> Result<CwdProject, String> {
    let cwd = env::current_dir().map_err(|e| format!("failed to get current directory: {e}"))?;
    resolve_project_for_dir(root, &cwd)
}

impl ProjectEntry {
    // A stored canonical root must never follow a replacement symlink.
    fn redirected(&self) -> bool {
        match self.path.canonicalize() {
            Ok(path) => path != self.path,
            Err(_) => self.path.ancestors().any(|p| p.is_symlink()),
        }
    }

    fn valid(&self) -> bool {
        self.path
            .canonicalize()
            .is_ok_and(|p| p == self.path && p.is_dir())
            && (self.explicit_dir || self.git_dir(&self.path).is_some())
    }

    fn git_dir(&self, dir: &Path) -> Option<PathBuf> {
        if self.redirected() || (self.explicit_dir && !self.path.join(".git").exists()) {
            return None;
        }
        let wt = detect_git_worktree(dir)?;
        (wt.main_repo_root == self.path || (self.explicit_dir && wt.worktree_root == self.path))
            .then(|| dir.to_path_buf())
    }
}

fn rename_repo(opts: &GlobalOpts, old: &str, new: &str) -> Result<(), String> {
    rename::apply(&opts.root, old, new)?;
    if opts.json {
        println!(
            "{}",
            JsonValue::obj(vec![
                ("old_name", JsonValue::Str(old.into())),
                ("name", JsonValue::Str(new.into())),
                ("changed", JsonValue::Bool(old != new)),
            ])
            .to_pretty_string()
        );
    } else {
        println!("Project `{old}` is now registered as `{new}`.");
    }
    Ok(())
}

fn cmd_repos(
    opts: &GlobalOpts,
    cfg: &Config,
    args: &[String],
    mode: AccessMode,
) -> Result<(), String> {
    if !args.is_empty() {
        if let [flag, old, new] = args {
            if flag == "--rename" {
                return rename_repo(opts, old, new);
            }
        }
        let [flag, name] = args else {
            return Err(help::usage_error(mode, "repos"));
        };
        let grant = match flag.as_str() {
            "--grant-admin" => true,
            "--revoke-admin" => false,
            _ => return Err(format!("unexpected argument '{flag}'")),
        };
        let _lock = task::TaskLock::acquire(&opts.root)?;
        let entries = load_registry(&opts.root)?;
        registry::check_previous_name(&entries, name)?;
        let entry = entries
            .iter()
            .find(|p| p.name == *name)
            .ok_or_else(|| format!("project '{name}' is not registered"))?;
        if grant && entry.redirected() {
            return Err(format!(
                "registered root for '{name}' was redirected by a symlink"
            ));
        }
        let changed = config::set_admin(&opts.root, &entry.name, grant)?;
        if opts.json {
            let result = JsonValue::obj(vec![
                ("name", JsonValue::Str(name.clone())),
                ("admin", JsonValue::Bool(grant)),
                ("changed", JsonValue::Bool(changed)),
            ]);
            println!("{}", result.to_pretty_string());
        } else {
            let state = if grant { "enabled" } else { "disabled" };
            println!("Coordinator access for '{name}' is {state}.");
        }
        return Ok(());
    }
    let projects = ProjectIndex::load(&opts.root)?;
    let entries = projects.entries();
    let task_items = task::load_tasks_with_index(&opts.root, &projects)?;
    let task_counts = counts_by_project(&task_items);

    let mut rows = Vec::with_capacity(entries.len());
    for entry in entries {
        let valid = entry.valid();
        let admin = cfg.policy.admin_repos.contains(&entry.name);
        let counts = task_counts
            .get(entry.name.as_str())
            .copied()
            .unwrap_or_default();
        rows.push((entry, valid, admin, counts));
    }

    if opts.json {
        let arr = JsonValue::Array(
            rows.iter()
                .map(|(entry, valid, admin, counts)| {
                    JsonValue::obj(vec![
                        ("name", JsonValue::Str(entry.name.clone())),
                        (
                            "tags",
                            JsonValue::Array(
                                entry
                                    .tags
                                    .iter()
                                    .map(|t| JsonValue::Str(t.clone()))
                                    .collect(),
                            ),
                        ),
                        ("valid", JsonValue::Bool(*valid)),
                        ("admin", JsonValue::Bool(*admin)),
                        ("open_tasks", JsonValue::Uint(counts.open as u64)),
                        (
                            "in_progress_tasks",
                            JsonValue::Uint(counts.in_progress as u64),
                        ),
                    ])
                })
                .collect(),
        );
        println!("{}", arr.to_pretty_string());
    } else if rows.is_empty() {
        println!("No repos registered. Run `gtd init` inside a repo.");
    } else {
        for (entry, valid, admin, counts) in &rows {
            let tasks_part = if counts.open > 0 || counts.in_progress > 0 {
                format!(", {} open, {} in progress", counts.open, counts.in_progress)
            } else {
                String::new()
            };
            let status = if *valid { "valid" } else { "missing" };
            let marker = if *admin { " [admin]" } else { "" };
            println!("- `{}`{marker} (`{status}`{tasks_part})", entry.name);
        }
    }
    Ok(())
}

fn cmd_remove(opts: &GlobalOpts, args: &[String], mode: AccessMode) -> Result<(), String> {
    if mode == AccessMode::Worker {
        return Err("'remove' is disabled in worker mode".into());
    }
    let usage =
        "usage: gtd remove <project> [--with-tasks] | gtd remove --orphan-attachments [--dry-run]";
    if opts.all || opts.all_projects {
        return Err(usage.into());
    }
    if args.iter().any(|arg| arg == "--orphan-attachments") {
        let dry_run = match args {
            [_] => false,
            [a, b] if a == "--dry-run" || b == "--dry-run" => true,
            _ => return Err(usage.into()),
        };
        let (count, bytes) = task::orphan_attachments(&opts.root, dry_run)?;
        if opts.json {
            println!(
                "{}",
                JsonValue::obj(vec![
                    ("dry_run", JsonValue::Bool(dry_run)),
                    ("orphan_attachments", JsonValue::Uint(count)),
                    ("bytes", JsonValue::Uint(bytes)),
                ])
                .to_pretty_string()
            );
        } else {
            let action = if dry_run { "Would remove" } else { "Removed" };
            println!("{action} {count} unreferenced attachment(s) ({bytes} bytes).");
        }
        return Ok(());
    }
    let (name, with_tasks) = match args {
        [name] => (name, false),
        [name, flag] if flag == "--with-tasks" => (name, true),
        [flag, name] if flag == "--with-tasks" => (name, true),
        _ => return Err(usage.into()),
    };
    if name.starts_with('-') {
        return Err(usage.into());
    }
    validate_project_name(name)?;
    let removed = task::remove_project(&opts.root, name, with_tasks)?;
    if opts.json {
        println!(
            "{}",
            JsonValue::obj(vec![
                ("project", JsonValue::Str(name.clone())),
                ("removed_tasks", JsonValue::Uint(removed as u64)),
            ])
            .to_pretty_string()
        );
    } else {
        println!("Unregistered `{name}`. Deleted {removed} task(s). Project files unchanged.");
    }
    Ok(())
}

fn default_agent_owner() -> String {
    env::var("GTD_AGENT")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "agent".to_string())
}

fn read_stdin_text() -> Result<String, String> {
    let mut buf = String::new();
    io::stdin()
        .read_to_string(&mut buf)
        .map_err(|e| format!("failed to read stdin: {e}"))?;
    Ok(buf)
}

fn format_bytes_human(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn cmd_ask(
    opts: &GlobalOpts,
    cfg: &Config,
    args: &[String],
    mode: AccessMode,
) -> Result<(), String> {
    if args.first().is_some_and(|arg| arg == "--back") {
        let [_, id, question @ ..] = args else {
            return Err("usage: gtd ask --back <id> <question...>".into());
        };
        if question.is_empty() || question.iter().any(|arg| arg.starts_with('-')) {
            return Err("usage: gtd ask --back <id> <question...>".into());
        }
        let scope = resolve_task_scope(opts, "ask")?;
        let outcome = close_task(
            TaskEdit::new(&opts.root, id, Some(&scope)),
            CloseResolution::AskBack,
            Some(question.join(" ")),
            Vec::new(),
        )?;
        if opts.json {
            println!(
                "{}",
                outcome
                    .task
                    .to_json(mode != AccessMode::Worker)
                    .to_pretty_string()
            );
        } else {
            println!("Question submitted.");
            println!("Task returned to the requester for reconsideration.");
            println!("No further action required.");
        }
        return Ok(());
    }
    let mut explicit_project: Option<String> = None;
    let mut body: Option<String> = None;
    let mut body_stdin = false;
    let mut auto_reply = false;
    let mut reply_to_explicit: Vec<String> = Vec::new();
    let mut thread: Option<String> = None;
    let mut attach_paths: Vec<PathBuf> = Vec::new();
    let mut title_parts: Vec<String> = Vec::new();
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "-p" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for -p".to_string())?;
                validate_project_name(val)?;
                explicit_project = Some(val.clone());
            }
            "--body" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --body".to_string())?;
                body = Some(val.clone());
            }
            "--stdin" => {
                body_stdin = true;
            }
            "--attach" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --attach".to_string())?;
                attach_paths.push(PathBuf::from(val));
            }
            "--reply" => {
                auto_reply = true;
            }
            "--reply-to" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --reply-to".to_string())?;
                validate_project_name(val)?;
                reply_to_explicit.push(val.clone());
            }
            "--thread" => {
                if mode == AccessMode::Worker {
                    return Err("'--thread' is disabled in worker mode".to_string());
                }
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --thread".to_string())?;
                thread = Some(val.clone());
            }
            other if other.starts_with("--") => {
                return Err(format!("unexpected argument '{other}'"))
            }
            other => title_parts.push(other.to_string()),
        }
        idx += 1;
    }

    if body.is_some() && body_stdin {
        return Err("cannot combine --body with --stdin".to_string());
    }
    if title_parts.is_empty() {
        return Err(help::usage_error(mode, "ask"));
    }

    let cwd = env::current_dir().map_err(|e| format!("failed to get current directory: {e}"))?;
    let cwd_project = resolve_project_for_dir(&opts.root, &cwd)?;

    let projects = ProjectIndex::load(&opts.root)?;
    let project = if let Some(p) = explicit_project {
        projects.require(&p)?;
        p
    } else if let CwdProject::Registered(entry) = &cwd_project {
        entry.name.clone()
    } else {
        return Err(cwd_project.missing_error(Some("pass -p <project>")));
    };
    let cwd_entry = cwd_project.into_entry();

    let git_head = cwd_entry
        .as_ref()
        .filter(|e| e.name == project)
        .and_then(|e| e.git_dir(&cwd))
        .and_then(|dir| git_ro::git_target_ro(&dir, &["rev-parse", "--short", "HEAD"]))
        .filter(|head| !head.is_empty());

    projects.require_all(&reply_to_explicit)?;
    let mut reply_to = reply_to_explicit;
    if auto_reply {
        let Some(entry) = &cwd_entry else {
            return Err("--reply requires a current project".into());
        };
        reply_to.push(entry.name.clone());
    }

    if body_stdin {
        body = Some(read_stdin_text()?);
    }

    let mut attachments = Vec::with_capacity(attach_paths.len());
    for p in &attach_paths {
        attachments.push(store_attachment(
            &opts.root,
            p,
            cfg.runtime.max_attachment_bytes,
        )?);
    }

    let title = title_parts.join(" ");
    let item = add_task(
        &opts.root,
        AddTaskParams {
            from: cwd_entry
                .map(|entry| entry.name)
                .filter(|name| name != &project),
            project,
            title,
            thread,
            git_head,
            reply_to,
            body,
            attachments,
        },
    )?;
    let show_thread = mode != AccessMode::Worker;
    if opts.json {
        println!("{}", item.to_json(show_thread).to_pretty_string());
    } else {
        let att_note = if item.attachments.is_empty() {
            String::new()
        } else {
            format!(" ({} attachment(s))", item.attachments.len())
        };
        println!(
            "Created task `{}` (`@{}`){att_note}: {}",
            item.id, item.project, item.title
        );
    }
    Ok(())
}

fn cmd_forward(opts: &GlobalOpts, args: &[String], mode: AccessMode) -> Result<(), String> {
    let mut id: Option<String> = None;
    let mut targets: Vec<String> = Vec::new();
    let mut auto_reply = false;
    let mut inherit_reply = true;
    let mut extra_reply_to: Vec<String> = Vec::new();
    let mut new_title: Option<String> = None;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--no-inherit-reply" => inherit_reply = false,
            "--reply" => auto_reply = true,
            "--reply-to" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --reply-to".to_string())?;
                validate_project_name(val)?;
                extra_reply_to.push(val.clone());
            }
            "--title" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --title".to_string())?;
                new_title = Some(val.clone());
            }
            other if id.is_none() && !other.starts_with('-') => id = Some(other.to_string()),
            other => {
                validate_project_name(other)?;
                targets.push(other.to_string());
            }
        }
        idx += 1;
    }

    let id = id
        .filter(|_| !targets.is_empty())
        .ok_or_else(|| help::usage_error(mode, "forward"))?;

    let cwd_project = resolve_project_from_cwd(&opts.root)?;
    let projects = ProjectIndex::load(&opts.root)?;
    projects.require_all(targets.iter().chain(&extra_reply_to))?;
    let cwd_entry = match &cwd_project {
        CwdProject::Registered(entry) => Some(entry),
        CwdProject::UnregisteredGit | CwdProject::Outside => None,
    };
    if auto_reply {
        let Some(entry) = cwd_entry else {
            return Err("--reply requires a current project".into());
        };
        extra_reply_to.push(entry.name.clone());
    }

    let from = cwd_entry.map(|entry| entry.name.clone());
    let scope_project = match mode {
        AccessMode::Worker => {
            let Some(entry) = cwd_entry else {
                return Err(
                    cwd_project.missing_error(Some("workers can only forward current repo tasks"))
                );
            };
            Some(entry.name.clone())
        }
        AccessMode::Admin => {
            let entry = cwd_entry.ok_or("cannot access repo outside the coordinator project")?;
            // An incoming blind copy would become readable with local show.
            // Scope the source under the same lock that creates the copy.
            targets.contains(&entry.name).then(|| entry.name.clone())
        }
    };

    let outcome = forward_task(
        &opts.root,
        ForwardTaskParams {
            from,
            inherit_reply,
            id,
            targets,
            extra_reply_to,
            new_title,
            scope_project,
        },
    )?;

    let show_thread = mode != AccessMode::Worker;
    if opts.json {
        println!(
            "{}",
            JsonValue::obj(vec![
                ("source_id", JsonValue::Str(outcome.source_id)),
                ("source_project", JsonValue::Str(outcome.source_project)),
                (
                    "tasks",
                    JsonValue::Array(
                        outcome
                            .tasks
                            .iter()
                            .map(|t| t.to_summary_json(show_thread))
                            .collect(),
                    ),
                ),
            ])
            .to_pretty_string()
        );
    } else if outcome.tasks.len() == 1 {
        let t = &outcome.tasks[0];
        println!(
            "Copied task `{}` (`@{}`) to `{}` (`@{}`): {}",
            outcome.source_id, outcome.source_project, t.id, t.project, t.title
        );
    } else {
        println!(
            "Forwarded task `{}` (`@{}`) to {} repos:",
            outcome.source_id,
            outcome.source_project,
            outcome.tasks.len()
        );
        for t in &outcome.tasks {
            println!("- `{}` (`@{}`): {}", t.id, t.project, t.title);
        }
    }
    Ok(())
}

fn resolve_task_scope(opts: &GlobalOpts, cmd_name: &str) -> Result<String, String> {
    if opts.all_projects {
        return Err(format!(
            "'-A/--all-projects' is not allowed on '{cmd_name}' (admin can list summaries via `tasks -A` only)"
        ));
    }
    match resolve_project_from_cwd(&opts.root)? {
        CwdProject::Registered(entry) => Ok(entry.name),
        other => Err(other.missing_error(None)),
    }
}

fn cmd_show(opts: &GlobalOpts, args: &[String], mode: AccessMode) -> Result<(), String> {
    let mut id: Option<String> = None;
    let mut do_export = false;
    let mut export_dir: Option<PathBuf> = None;
    let mut content_only = false;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--content" => content_only = true,
            "--export" => {
                do_export = true;
                if let Some(next) = args.get(idx + 1) {
                    if !next.starts_with('-') {
                        export_dir = Some(PathBuf::from(next));
                        idx += 1;
                    }
                }
            }
            other if id.is_none() && !other.starts_with('-') => id = Some(other.to_string()),
            other => return Err(format!("unexpected argument '{other}'")),
        }
        idx += 1;
    }
    let show_all = opts.all;
    if content_only && show_all {
        return Err("cannot combine --content with --all".to_string());
    }
    if content_only && do_export {
        return Err("cannot combine --content with --export".to_string());
    }
    let id =
        id.ok_or_else(|| "usage: gtd show <id> [--content|--all] [--export [dir]]".to_string())?;
    let scope = resolve_task_scope(opts, "show")?;
    let item = get_task(&opts.root, &id, Some(&scope))?;
    let progress = load_progress(&opts.root, &item.id)?;
    let view = project_current_view(&item, &progress);
    let current_content = render_current_content(&item, &progress);

    if content_only {
        if opts.json {
            let obj = JsonValue::obj(vec![
                ("id", JsonValue::Str(item.id.clone())),
                ("revised", JsonValue::Bool(view.revised)),
                ("content", JsonValue::Str(current_content)),
            ]);
            println!("{}", obj.to_pretty_string());
        } else if !current_content.is_empty() {
            println!("{current_content}");
        }
        return Ok(());
    }

    let projects = ProjectIndex::load(&opts.root)?;
    let repo_dir = repo_dir_for_project(&opts.root, &projects, &item.project);
    let exported = if do_export {
        let dest =
            export_dir.unwrap_or_else(|| env::temp_dir().join(format!("gtd-export-{}", item.id)));
        export_task_attachments(&opts.root, &item, &dest)?
    } else {
        Vec::new()
    };

    let visible_progress = if show_all {
        &progress[..]
    } else {
        view.tail_progress
    };
    let mut anchors = AnchorCache::new(repo_dir.as_deref());
    let show_thread = mode != AccessMode::Worker;
    if opts.json {
        let mut obj = item.to_json(show_thread);
        let progress_json: Vec<JsonValue> = visible_progress
            .iter()
            .map(|e| {
                let s = e.anchor.as_ref().map(|a| anchors.evaluate(a));
                e.to_json(s)
            })
            .collect();
        if let JsonValue::Object(ref mut fields) = obj {
            fields.push((
                "content".to_string(),
                JsonValue::Str(current_content.clone()),
            ));
            fields.push(("revised".to_string(), JsonValue::Bool(view.revised)));
            if show_all {
                fields.push(("all".to_string(), JsonValue::Bool(true)));
            }
            fields.push(("progress".to_string(), JsonValue::Array(progress_json)));
            if do_export {
                fields.push((
                    "exported_files".to_string(),
                    JsonValue::Array(
                        exported
                            .iter()
                            .map(|p| JsonValue::Str(p.to_string_lossy().to_string()))
                            .collect(),
                    ),
                ));
            }
        }
        println!("{}", obj.to_pretty_string());
        return Ok(());
    }
    let mark = item.status.checkbox();
    println!(
        "{mark} `{}` `[{}]` `@{}` ({})",
        item.id,
        item.date,
        item.project,
        item.status.as_str()
    );
    if show_thread && item.effective_thread() != item.id {
        println!("Thread: `{}`", item.effective_thread());
    }
    if show_thread {
        if let Some(sender) = &item.from {
            println!("From: `@{}`", sender);
        }
    }
    println!("Kind: {}", item.kind.as_str());
    println!("Title: {}", item.title);
    if let Some(owner) = &item.owner {
        println!("By: `{owner}`");
    }
    if show_all {
        if let Some(body) = &item.body {
            println!("\nBody:\n{body}");
        }
    } else if let Some(base) = view.base_content {
        if view.revised {
            println!("\nContent (revised; use --all for history):\n{base}");
        } else {
            println!("\nBody:\n{base}");
        }
    }
    if !visible_progress.is_empty() {
        println!("\nProgress:");
        for e in visible_progress {
            let tag = e.heading_meta();
            println!("- `{}`{tag}", e.at);
            if let Some(ref a) = e.anchor {
                println!("  anchor: {}", format_anchor_desc(a, anchors.evaluate(a)));
            }
            if let Some(ref note) = e.note {
                for line in note.lines() {
                    println!("  {line}");
                }
            }
        }
    }
    if !item.attachments.is_empty() {
        println!("\nAttachments:");
        for a in &item.attachments {
            println!("- `{}` ({})", a.name, format_bytes_human(a.bytes));
        }
    }
    if let Some(result) = &item.result {
        println!("\nResult:\n{result}");
    }
    if !item.result_attachments.is_empty() {
        println!("\nResult attachments:");
        for a in &item.result_attachments {
            println!("- `{}` ({})", a.name, format_bytes_human(a.bytes));
        }
    }
    if do_export {
        if exported.is_empty() {
            println!("\nNo attachments to export.");
        } else {
            println!("\nExported:");
            for p in &exported {
                println!("- {}", p.display());
            }
        }
    }
    Ok(())
}

fn enforce_restricted_repo_target(root: &Path, req: &str, cmd_name: &str) -> Result<(), String> {
    let cwd_repo = resolve_project_from_cwd(root)?.into_entry().ok_or_else(|| {
        format!(
            "cannot access repo '{req}' via '{cmd_name}' outside its workspace; delegate via 'gtd ask -p {req} ...' or copy via 'gtd forward <id> {req}'"
        )
    })?;
    if cwd_repo.name != req {
        return Err(format!(
            "cannot access repo '{req}' via '{cmd_name}' from '@{}'; delegate via 'gtd ask -p {req} ...' or copy via 'gtd forward <id> {req}'",
            cwd_repo.name
        ));
    }
    Ok(())
}

fn cmd_search(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let mut query_parts: Vec<String> = Vec::new();
    let mut grep_mode = false;
    let mut case_sensitive = false;
    let mut include_history = false;
    let mut limit: usize = 10;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--grep" => grep_mode = true,
            "--case-sensitive" => case_sensitive = true,
            "--history" => include_history = true,
            "--limit" => {
                idx += 1;
                let raw = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --limit".to_string())?;
                limit = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --limit value '{raw}'"))?;
            }
            other if !other.starts_with('-') => query_parts.push(other.to_string()),
            other => return Err(format!("unexpected argument '{other}'")),
        }
        idx += 1;
    }
    if case_sensitive && !grep_mode {
        return Err("--case-sensitive requires --grep".to_string());
    }
    let query = query_parts.join(" ");
    if query.trim().is_empty() {
        return Err(
            "usage: gtd search <query...> [--grep] [--case-sensitive] [--all] [--history] [--limit <n>]"
                .to_string(),
        );
    }

    let scope = resolve_task_scope(opts, "search")?;
    let projects = ProjectIndex::load(&opts.root)?;
    let all_items = task::load_tasks_with_index(&opts.root, &projects)?;
    let filtered: Vec<_> = all_items
        .into_iter()
        .filter(|it| {
            let proj_ok = scope == it.project;
            let status_ok = opts.all || !it.status.is_closed();
            proj_ok && status_ok
        })
        .collect();

    let mut docs = Vec::with_capacity(filtered.len());
    for item in &filtered {
        let progress = load_progress(&opts.root, &item.id)?;
        let body = build_searchable_body(item, &progress, include_history);
        docs.push((item, body));
    }

    let search_mode = if grep_mode {
        SearchMode::Grep { case_sensitive }
    } else {
        SearchMode::Bm25
    };
    let hits = search_tasks(&docs, &query, search_mode, limit);

    if opts.json {
        let arr: Vec<JsonValue> = hits
            .iter()
            .map(|h| {
                let mut fields = vec![
                    ("id", JsonValue::Str(h.item.id.clone())),
                    ("status", JsonValue::Str(h.item.status.as_str().to_string())),
                    ("date", JsonValue::Str(h.item.date.clone())),
                    ("project", JsonValue::Str(h.item.project.clone())),
                    ("title", JsonValue::Str(h.item.title.clone())),
                    ("match_count", JsonValue::Uint(h.match_count as u64)),
                    (
                        "snippets",
                        JsonValue::Array(
                            h.snippets
                                .iter()
                                .map(|s| JsonValue::Str(s.clone()))
                                .collect(),
                        ),
                    ),
                ];
                if !grep_mode {
                    let rounded = (h.score * 1000.0).round() / 1000.0;
                    fields.push(("score", JsonValue::Str(format!("{rounded:.3}"))));
                }
                JsonValue::obj(fields)
            })
            .collect();
        println!("{}", JsonValue::Array(arr).to_pretty_string());
        return Ok(());
    }

    if hits.is_empty() {
        println!("No matching tasks found.");
        return Ok(());
    }
    for h in &hits {
        let mark = h.item.status.checkbox();
        if grep_mode {
            println!(
                "- {mark} `{}` `[{}]` `@{}` {} ({} match{})",
                h.item.id,
                h.item.date,
                h.item.project,
                h.item.title,
                h.match_count,
                if h.match_count == 1 { "" } else { "es" }
            );
        } else {
            println!(
                "- {mark} `{}` `[{}]` `@{}` {} (score {:.2})",
                h.item.id, h.item.date, h.item.project, h.item.title, h.score
            );
        }
        for s in &h.snippets {
            println!("  {s}");
        }
    }
    Ok(())
}

fn cmd_tasks(opts: &GlobalOpts, args: &[String], mode: AccessMode) -> Result<(), String> {
    let restricted = mode == AccessMode::Worker;
    let show_thread = mode != AccessMode::Worker;
    let mut filter_proj: Option<String> = None;
    let mut filter_thread: Option<String> = None;
    let mut sent = false;
    let mut open_only = false;
    let mut limit: Option<usize> = None;
    let mut offset: usize = 0;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--sent" => sent = true,
            "--open" => open_only = true,
            "--thread" => {
                if restricted {
                    return Err("'--thread' is disabled in worker mode".to_string());
                }
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --thread".to_string())?;
                filter_thread = Some(val.clone());
            }
            "--limit" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --limit".to_string())?;
                limit = Some(
                    val.parse::<usize>()
                        .map_err(|_| format!("invalid --limit '{val}'"))?,
                );
            }
            "--offset" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --offset".to_string())?;
                offset = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --offset '{val}'"))?;
            }
            other if filter_proj.is_none() && !other.starts_with('-') => {
                filter_proj = Some(other.to_string())
            }
            other => return Err(format!("unexpected argument '{other}'")),
        }
        idx += 1;
    }

    if open_only && opts.all {
        return Err("cannot combine --open and --all".into());
    }
    if sent && (filter_proj.is_some() || opts.all_projects || filter_thread.is_some()) {
        return Err("cannot combine --sent with a project, -A/--all-projects or --thread".into());
    }
    if filter_proj.is_some() && opts.all_projects {
        return Err("cannot combine <project> with -A/--all-projects".to_string());
    }

    let cwd = if sent
        || filter_proj.as_deref() == Some(".")
        || (filter_proj.is_none() && !opts.all_projects)
    {
        match resolve_project_from_cwd(&opts.root)? {
            CwdProject::Registered(entry) => Some(entry),
            other => {
                return Err(other.missing_error(
                    sent.then_some("--sent requires a registered current project"),
                ));
            }
        }
    } else {
        None
    };
    let projects = ProjectIndex::load(&opts.root)?;
    let filter_proj = match (cwd, filter_proj) {
        (Some(entry), _) => Some(entry.name),
        (_, Some(alias)) => {
            projects.require(&alias)?;
            if restricted {
                enforce_restricted_repo_target(&opts.root, &alias, "tasks")?;
            }
            Some(alias)
        }
        _ => None,
    };
    let items = task::load_tasks_with_index(&opts.root, &projects)?;
    let filtered = items.into_iter().filter(|it| {
        if let Some(p) = &filter_proj {
            if sent {
                if it.kind != task::TaskKind::Request
                    || it.from.as_ref() != Some(p)
                    || &it.project == p
                {
                    return false;
                }
            } else if &it.project != p {
                return false;
            }
        }
        if let Some(th) = &filter_thread {
            if !it.effective_thread().eq_ignore_ascii_case(th) {
                return false;
            }
        }
        if open_only {
            it.status == TaskStatus::Open
        } else {
            opts.all || !it.status.is_closed()
        }
    });
    let mut total = 0;
    let mut page = Vec::new();
    for item in filtered {
        if total >= offset && page.len() < limit.unwrap_or(usize::MAX) {
            page.push(item);
        }
        total += 1;
    }

    if opts.json {
        let arr = JsonValue::Array(
            page.iter()
                .map(|i| {
                    if sent {
                        i.to_sent_json()
                    } else {
                        i.to_summary_json(show_thread)
                    }
                })
                .collect(),
        );
        println!("{}", arr.to_pretty_string());
    } else if page.is_empty() {
        if total > 0 {
            println!("No tasks in this page (total {total}, offset {offset}).");
        } else if let Some(p) = &filter_proj {
            if sent {
                println!("No matching requests sent by `@{p}`.");
            } else {
                println!("No tasks found for `@{p}`.");
            }
        } else {
            println!("No tasks found.");
        }
    } else {
        for it in &page {
            let mark = it.status.checkbox();
            if sent {
                println!(
                    "- {mark} `{}` `[{}]` `@{}` {}",
                    it.id, it.date, it.project, it.title
                );
                continue;
            }
            let owner = if it.status == TaskStatus::InProgress {
                let who = it.owner.as_deref().unwrap_or("agent");
                let reported = fs::metadata(task::progress_path(&opts.root, &it.id))
                    .ok()
                    .filter(|meta| meta.is_file())
                    .and_then(|meta| meta.modified().ok())
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|age| age.as_secs() as i64);
                let timestamp =
                    reported.or_else(|| it.updated_at.as_deref().and_then(parse_rfc3339_utc));
                if let Some(ts) = timestamp {
                    let label = if reported.is_some() {
                        "last report"
                    } else {
                        "updated"
                    };
                    let elapsed = format_duration_short((now_unix_secs() - ts).max(1));
                    format!(" [by:{who}, {label} {elapsed} ago]")
                } else {
                    format!(" [by:{who}]")
                }
            } else {
                String::new()
            };
            let mut extras = Vec::new();
            if show_thread {
                if let Some(sender) = &it.from {
                    extras.push(format!("from:@{}", sender));
                }
            }
            if show_thread && it.effective_thread() != it.id {
                extras.push(format!("thread:{}", it.effective_thread()));
            }
            if it.body.is_some() {
                extras.push("+body".to_string());
            }
            let att_total = it.attachments.len() + it.result_attachments.len();
            if att_total == 1 {
                extras.push("+1 file".to_string());
            } else if att_total > 1 {
                extras.push(format!("+{att_total} files"));
            }
            let extra_str = if extras.is_empty() {
                String::new()
            } else {
                format!(" [{}]", extras.join(", "))
            };
            println!(
                "- {mark} `{}` `[{}]` `@{}`{owner} {}{extra_str}",
                it.id, it.date, it.project, it.title
            );
        }
        if offset > 0 || page.len() < total {
            let start = offset + 1;
            let end = offset + page.len();
            if end < total {
                let scope_hint = match (sent, open_only, opts.all) {
                    (true, true, _) => " --sent --open",
                    (true, _, true) => " --sent --all",
                    (true, _, _) => " --sent",
                    _ => "",
                };
                let lim_hint = limit.map(|l| format!(" --limit {l}")).unwrap_or_default();
                println!(
                    "_Showing {start}-{end} of {total} task(s) (next:{scope_hint} --offset {end}{lim_hint})._"
                );
            } else {
                println!("_Showing {start}-{end} of {total} task(s)._");
            }
        }
    }
    Ok(())
}

fn repo_dir_for_project(root: &Path, projects: &ProjectIndex, project: &str) -> Option<PathBuf> {
    if let Ok(CwdProject::Registered(cwd_entry)) = resolve_project_from_cwd(root) {
        if cwd_entry.name == project {
            if let Ok(cwd) = env::current_dir() {
                return cwd_entry.git_dir(&cwd);
            }
        }
    }
    projects
        .get(project)
        .filter(|e| !e.redirected())
        .and_then(|e| e.git_dir(&e.path))
}

fn cmd_update(opts: &GlobalOpts, args: &[String], mode: AccessMode) -> Result<(), String> {
    let mut id: Option<String> = None;
    let mut note_parts: Vec<String> = Vec::new();
    let mut use_stdin = false;
    let mut owner: Option<String> = None;
    let mut action = ProgressEvent::Progress;
    let mut if_open = false;
    let mut content_mode: Option<ContentUpdateMode> = None;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--by" => {
                idx += 1;
                owner = Some(
                    args.get(idx)
                        .ok_or_else(|| "missing value for --by".to_string())?
                        .clone(),
                );
            }
            "--stdin" => use_stdin = true,
            "--if-open" => if_open = true,
            "--content" | "--patch" => {
                if content_mode.is_some() {
                    return Err("specify only one of --content or --patch".into());
                }
                content_mode = Some(if args[idx] == "--content" {
                    ContentUpdateMode::Replace
                } else {
                    ContentUpdateMode::Patch
                });
            }
            "--start" | "--release" => {
                if action != ProgressEvent::Progress {
                    return Err("specify only one of --start or --release".into());
                }
                action = if args[idx] == "--start" {
                    ProgressEvent::Start
                } else {
                    ProgressEvent::Release
                };
            }
            other if id.is_none() && !other.starts_with('-') => id = Some(other.to_string()),
            other if !other.starts_with('-') => note_parts.push(other.to_string()),
            other => return Err(format!("unexpected argument '{other}'")),
        }
        idx += 1;
    }

    let id = id.ok_or_else(|| help::usage_error(mode, "update"))?;
    if content_mode.is_some() && action != ProgressEvent::Progress {
        return Err("cannot combine --content or --patch with --start or --release".into());
    }
    if if_open && action != ProgressEvent::Start {
        return Err("--if-open requires --start".into());
    }
    if use_stdin && !note_parts.is_empty() {
        return Err("cannot combine positional note with --stdin".to_string());
    }
    let note = if use_stdin {
        Some(read_stdin_text()?)
    } else if !note_parts.is_empty() {
        Some(note_parts.join(" "))
    } else {
        None
    };

    let scope = resolve_task_scope(opts, "update")?;
    let mut edit = TaskEdit::new(&opts.root, &id, Some(&scope));
    let projects = ProjectIndex::load(&opts.root)?;
    let target_task = edit.preflight(&projects)?;
    let repo_dir = repo_dir_for_project(&opts.root, &projects, &target_task.project);
    let anchor = repo_dir.as_deref().and_then(capture_anchor);
    let effective_owner = owner.unwrap_or_else(default_agent_owner);

    if let Some(cmode) = content_mode {
        let payload = note.ok_or_else(|| match cmode {
            ContentUpdateMode::Replace => {
                "missing content text. Pass text or --stdin (run `gtd show <id> --content` first)"
                    .to_string()
            }
            ContentUpdateMode::Patch => {
                "missing patch text. Pass unified diff or --stdin (run `gtd show <id> --content` first)"
                    .to_string()
            }
        })?;
        let outcome = update_task_content(edit, Some(&effective_owner), payload, anchor, cmode)?;
        let show_thread = mode != AccessMode::Worker;
        if opts.json {
            let mut obj = outcome.task.to_json(show_thread);
            if let JsonValue::Object(ref mut fields) = obj {
                fields.push(("started".to_string(), JsonValue::Bool(false)));
                fields.push(("already_in_state".into(), JsonValue::Bool(false)));
                fields.push((
                    "content".to_string(),
                    JsonValue::opt_str(outcome.entry.as_ref().and_then(|e| e.note.as_deref())),
                ));
                fields.push((
                    "entry".to_string(),
                    outcome
                        .entry
                        .as_ref()
                        .map_or(JsonValue::Null, |e| e.to_json(None)),
                ));
            }
            println!("{}", obj.to_pretty_string());
        } else {
            let verb = if cmode == ContentUpdateMode::Patch {
                "Patched content"
            } else {
                "Updated content"
            };
            println!(
                "{verb} on task `{}` (`@{}`): {}",
                outcome.task.id, outcome.task.project, outcome.task.title
            );
        }
        return Ok(());
    }

    let outcome = record_progress(edit, Some(&effective_owner), note, anchor, action, if_open)?;

    let repeated = action != ProgressEvent::Progress
        && outcome
            .entry
            .as_ref()
            .is_none_or(|e| e.event == ProgressEvent::Progress);
    let show_thread = mode != AccessMode::Worker;
    if opts.json {
        let mut obj = outcome.task.to_json(show_thread);
        if let JsonValue::Object(ref mut fields) = obj {
            fields.push(("started".to_string(), JsonValue::Bool(outcome.started)));
            fields.push(("already_in_state".into(), JsonValue::Bool(repeated)));
            if repeated {
                fields.push((
                    "previous_update_at".into(),
                    JsonValue::opt_str(outcome.previous_update_at.as_deref()),
                ));
            }
            fields.push((
                "entry".to_string(),
                outcome
                    .entry
                    .as_ref()
                    .map_or(JsonValue::Null, |e| e.to_json(None)),
            ));
        }
        println!("{}", obj.to_pretty_string());
    } else if repeated {
        let state = if action == ProgressEvent::Start {
            "already started"
        } else {
            "already open"
        };
        let last = outcome.previous_update_at.as_deref().unwrap_or("unknown");
        let note = if outcome.entry.is_some() {
            ". Note appended"
        } else {
            ""
        };
        println!(
            "Task `{}` (`@{}`) {state}. Last update before this command: {last}{note}.",
            outcome.task.id, outcome.task.project
        );
    } else if action == ProgressEvent::Release {
        println!(
            "Released task `{}` (`@{}`) back to open: {}",
            outcome.task.id, outcome.task.project, outcome.task.title
        );
    } else if outcome.started {
        println!(
            "Started task `{}` (`@{}`): {}",
            outcome.task.id, outcome.task.project, outcome.task.title
        );
    } else {
        println!(
            "Logged progress on task `{}` (`@{}`): {}",
            outcome.task.id, outcome.task.project, outcome.task.title
        );
    }
    Ok(())
}

fn cmd_close(
    opts: &GlobalOpts,
    cfg: &Config,
    args: &[String],
    mode: AccessMode,
) -> Result<(), String> {
    let mut id: Option<String> = None;
    let mut resolution = None;
    let mut result: Option<String> = None;
    let mut result_stdin = false;
    let mut attach_paths: Vec<PathBuf> = Vec::new();
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--reject" | "--blocked" => {
                if resolution.is_some() {
                    return Err("cannot combine multiple close status flags".into());
                }
                resolution = Some(if args[idx] == "--reject" {
                    CloseResolution::Rejected
                } else {
                    CloseResolution::Blocked
                });
            }
            "--result" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --result".to_string())?;
                result = Some(val.clone());
            }
            "--stdin" => {
                result_stdin = true;
            }
            "--attach" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --attach".to_string())?;
                attach_paths.push(PathBuf::from(val));
            }
            other if id.is_none() && !other.starts_with('-') => id = Some(other.to_string()),
            other => return Err(format!("unexpected argument '{other}'")),
        }
        idx += 1;
    }
    if result.is_some() && result_stdin {
        return Err("cannot combine --result with --stdin".to_string());
    }
    let id = id.ok_or_else(|| {
        "usage: gtd close <id> [--reject|--blocked] [--result <text>|--stdin] [--attach <file>]..."
            .to_string()
    })?;
    let scope = resolve_task_scope(opts, "close")?;
    let mut edit = TaskEdit::new(&opts.root, &id, Some(&scope));
    if !attach_paths.is_empty() {
        edit.preflight(&ProjectIndex::load(&opts.root)?)?;
    }
    if result_stdin {
        result = Some(read_stdin_text()?);
    }

    let mut result_attachments = Vec::with_capacity(attach_paths.len());
    for p in &attach_paths {
        result_attachments.push(store_attachment(
            &opts.root,
            p,
            cfg.runtime.max_attachment_bytes,
        )?);
    }

    let outcome = close_task(
        edit,
        resolution.unwrap_or(CloseResolution::Done),
        result,
        result_attachments,
    )?;
    let show_thread = mode != AccessMode::Worker;
    if opts.json {
        println!("{}", outcome.task.to_json(show_thread).to_pretty_string());
    } else {
        println!(
            "Closed task `{}` (`@{}`) as `{}` ({}): {}",
            outcome.task.id,
            outcome.task.project,
            outcome.task.status.as_str(),
            outcome.task.status.checkbox(),
            outcome.task.title
        );
    }
    Ok(())
}

#[cfg(test)]
fn find_project(root: &Path, name: &str) -> Result<ProjectEntry, String> {
    let entries = load_registry(root)?;
    registry::check_previous_name(&entries, name)?;
    let entry = entries
        .into_iter()
        .find(|e| e.name == name)
        .ok_or_else(|| format!("project '{name}' is not registered"))?;
    if entry.redirected() {
        return Err(format!(
            "registered root for '{name}' was redirected by a symlink"
        ));
    }
    Ok(entry)
}

// Run cwd-sensitive unit tests in their own process to avoid changing the
// working directory of other tests in the same test binary.
#[cfg(test)]
fn isolated_test_cwd(test: &str, relative: &str) -> Option<std::path::PathBuf> {
    if let Some(base) = env::var_os("GTD_TEST_CWD_ROOT") {
        return Some(base.into());
    }
    let base = env::temp_dir().join(format!(
        "gtd-{}-{}",
        test.replace("::", "-"),
        std::process::id()
    ));
    fs::create_dir(&base).unwrap();
    let dir = base.join(relative);
    fs::create_dir_all(&dir).unwrap();
    let output = std::process::Command::new(env::current_exe().unwrap())
        .args(["--exact", test])
        .env("GTD_TEST_CWD_ROOT", &base)
        .current_dir(dir)
        .output()
        .unwrap();
    fs::remove_dir_all(base).unwrap();
    assert!(
        output.status.success(),
        "isolated test {test} failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    None
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    #[test]
    fn test_end_to_end_tasks() {
        let Some(base) = isolated_test_cwd(
            "integration_tests::test_end_to_end_tasks",
            "repos/nested/sample_repo",
        ) else {
            return;
        };
        let gtd_root = base.join("gtd_ws");
        let repos_parent = base.join("repos");
        let repo_dir = repos_parent.join("nested").join("sample_repo");
        let sub_repo_dir = repo_dir.join("sub_repo");
        let auto_repo_dir = base.join("auto_discovered_repo");
        fs::create_dir_all(&sub_repo_dir).unwrap();
        fs::create_dir_all(&auto_repo_dir).unwrap();

        let git_in = |dir: &Path, args: &[&str]| {
            let st = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .status()
                .unwrap();
            assert!(st.success(), "git {:?} failed in {}", args, dir.display());
        };
        git_in(&repo_dir, &["init", "-b", "main"]);
        git_in(&repo_dir, &["config", "user.email", "test@example.com"]);
        git_in(&repo_dir, &["config", "user.name", "Test"]);
        fs::write(repo_dir.join("README.md"), "# Sample\n// TODO: init\n").unwrap();
        git_in(&repo_dir, &["add", "README.md"]);
        git_in(&repo_dir, &["commit", "-m", "initial commit"]);

        git_in(&sub_repo_dir, &["init", "-b", "main"]);
        git_in(&sub_repo_dir, &["config", "user.email", "test@example.com"]);
        git_in(&sub_repo_dir, &["config", "user.name", "Test"]);
        fs::write(sub_repo_dir.join("lib.rs"), "fn main() {}\n").unwrap();
        git_in(&sub_repo_dir, &["add", "lib.rs"]);
        git_in(&sub_repo_dir, &["commit", "-m", "nested init"]);

        git_in(&auto_repo_dir, &["init", "-b", "main"]);
        git_in(
            &auto_repo_dir,
            &["config", "user.email", "test@example.com"],
        );
        git_in(&auto_repo_dir, &["config", "user.name", "Test"]);
        let auto_sub = auto_repo_dir.join("src");
        fs::create_dir_all(&auto_sub).unwrap();
        fs::write(auto_sub.join("main.rs"), "fn main() {}\n").unwrap();
        git_in(&auto_repo_dir, &["add", "."]);
        git_in(&auto_repo_dir, &["commit", "-m", "auto repo init"]);

        let root_str = gtd_root.to_string_lossy().to_string();

        // 1. Idempotent workspace init (when invoked on gtd_root itself)
        run(vec![
            "--root".into(),
            root_str.clone(),
            "init".into(),
            root_str.clone(),
        ])
        .unwrap();
        assert!(!gtd_root.join(".git").exists());
        assert!(gtd_root.join("config.toml").exists());
        assert!(gtd_root.join("projects.toml").exists());
        let cfg_file = gtd_root.join("config.toml");
        let custom_cfg = "# custom\n[runtime]\nmax_attachment_bytes = 3000\n\n";
        fs::write(&cfg_file, custom_cfg).unwrap();
        run(vec![
            "--root".into(),
            root_str.clone(),
            "init".into(),
            root_str.clone(),
        ])
        .unwrap();
        assert_eq!(fs::read_to_string(&cfg_file).unwrap(), custom_cfg);

        // 2. `gtd init [dir]` registers existing repos
        run(vec![
            "--root".into(),
            root_str.clone(),
            "init".into(),
            repo_dir.to_string_lossy().to_string(),
        ])
        .unwrap();
        run(vec![
            "--root".into(),
            root_str.clone(),
            "init".into(),
            sub_repo_dir.to_string_lossy().to_string(),
        ])
        .unwrap();

        let cfg = Config::load(&gtd_root).unwrap();
        assert_eq!(cfg.runtime.max_attachment_bytes, 3000);
        assert!(find_project(&gtd_root, "sample_repo").is_ok());
        assert!(find_project(&gtd_root, "sub_repo").is_ok());

        // 2a. `gtd init` rejects a non-Git directory without modifying it
        let fresh_dir = base.join("fresh_non_git_repo");
        fs::create_dir_all(&fresh_dir).unwrap();
        let err = run(vec![
            "--root".into(),
            root_str.clone(),
            "init".into(),
            fresh_dir.to_string_lossy().to_string(),
        ])
        .unwrap_err();
        assert!(err.contains("git init"));
        assert!(!fresh_dir.join(".git").exists());
        assert!(find_project(&gtd_root, "fresh_non_git_repo").is_err());

        let dup_parent = base.join("dup_parent");
        let dup_dir = dup_parent.join("sample_repo");
        fs::create_dir_all(&dup_dir).unwrap();
        git_in(&dup_dir, &["init", "-b", "main"]);
        // Name conflict fails without --name
        assert!(run(vec![
            "--root".into(),
            root_str.clone(),
            "init".into(),
            dup_dir.to_string_lossy().to_string(),
        ])
        .is_err());
        // Succeeds with --name
        run(vec![
            "--root".into(),
            root_str.clone(),
            "init".into(),
            dup_dir.to_string_lossy().to_string(),
            "--name".into(),
            "my-alias".into(),
        ])
        .unwrap();
        assert!(find_project(&gtd_root, "my-alias").is_ok());

        // 2b. Unregistered Git repos are never auto-registered; explicit init from a subdirectory works (never registers gtd_root)
        assert!(matches!(
            resolve_project_for_dir(&gtd_root, &auto_sub).unwrap(),
            CwdProject::UnregisteredGit
        ));
        assert!(find_project(&gtd_root, "auto_discovered_repo").is_err());
        assert!(matches!(
            resolve_project_for_dir(&gtd_root, &gtd_root).unwrap(),
            CwdProject::Outside
        ));
        run(vec![
            "--root".into(),
            root_str.clone(),
            "init".into(),
            auto_sub.to_string_lossy().to_string(),
        ])
        .unwrap();
        let auto_entry = resolve_project_for_dir(&gtd_root, &auto_sub)
            .unwrap()
            .into_entry()
            .unwrap();
        assert_eq!(auto_entry.name, "auto_discovered_repo");
        assert!(find_project(&gtd_root, "auto_discovered_repo").is_ok());

        run(vec![
            "--root".into(),
            root_str.clone(),
            "repos".into(),
            "--grant-admin".into(),
            "sample_repo".into(),
        ])
        .unwrap();
        // 7. Flat task coordination: ask, tasks, update, release, close
        run(vec![
            "--root".into(),
            root_str.clone(),
            "ask".into(),
            "-p".into(),
            "sample_repo".into(),
            "implement".into(),
            "feature".into(),
            "--body".into(),
            "details line 1\ndetails line 2".into(),
            "--reply-to".into(),
            "sub_repo".into(),
        ])
        .unwrap();
        run(vec![
            "--root".into(),
            root_str.clone(),
            "ask".into(),
            "-p".into(),
            "sample_repo".into(),
            "write".into(),
            "docs".into(),
        ])
        .unwrap();

        let created = task::load_tasks(&gtd_root).unwrap();
        let tid1 = created[0].id.clone();
        assert_eq!(tid1.len(), 6);

        run(vec![
            "--root".into(),
            root_str.clone(),
            "show".into(),
            tid1.clone(),
            "--json".into(),
        ])
        .unwrap();

        // Progress: start, append without touching TASKS.md, release preserving log, resume, close
        run(vec![
            "--root".into(),
            root_str.clone(),
            "update".into(),
            tid1.clone(),
            "--start".into(),
            "starting".into(),
            "feature".into(),
            "--by".into(),
            "codex".into(),
        ])
        .unwrap();
        assert_eq!(
            get_task(&gtd_root, &tid1, None).unwrap().status,
            TaskStatus::InProgress
        );
        run(vec![
            "--root".into(),
            root_str.clone(),
            "update".into(),
            tid1.clone(),
            "halfway".into(),
            "--by".into(),
            "codex".into(),
        ])
        .unwrap();
        run(vec![
            "--root".into(),
            root_str.clone(),
            "update".into(),
            tid1.clone(),
            "--release".into(),
            "pausing".into(),
        ])
        .unwrap();
        assert_eq!(
            get_task(&gtd_root, &tid1, None).unwrap().status,
            TaskStatus::Open
        );
        // Progress log kept all 3 entries including release
        assert_eq!(load_progress(&gtd_root, &tid1).unwrap().len(), 3);

        run(vec![
            "--root".into(),
            root_str.clone(),
            "update".into(),
            tid1.clone(),
            "--start".into(),
            "--by".into(),
            "claude".into(),
        ])
        .unwrap();
        assert_eq!(
            get_task(&gtd_root, &tid1, None).unwrap().status,
            TaskStatus::InProgress
        );
        run(vec![
            "--root".into(),
            root_str.clone(),
            "close".into(),
            tid1.clone(),
            "--result".into(),
            "feature shipped".into(),
        ])
        .unwrap();
        let all_tasks = task::load_tasks(&gtd_root).unwrap();
        assert_eq!(all_tasks[0].status, TaskStatus::Done);
        assert_eq!(all_tasks[0].result.as_deref(), Some("feature shipped"));
        assert_eq!(all_tasks[1].status, TaskStatus::Open);
        assert_eq!(all_tasks.len(), 3);
        assert_eq!(all_tasks[2].project, "sub_repo".to_string());
        assert_eq!(all_tasks[2].status, TaskStatus::Open);
        assert_eq!(all_tasks[2].body.as_deref(), Some("feature shipped"));

        run(vec![
            "--root".into(),
            root_str.clone(),
            "tasks".into(),
            "-A".into(),
            "--open".into(),
            "--limit".into(),
            "1".into(),
            "--offset".into(),
            "0".into(),
            "--json".into(),
        ])
        .unwrap();

        // 8. Project listing and explicit removal
        run(vec![
            "--root".into(),
            root_str.clone(),
            "repos".into(),
            "--json".into(),
        ])
        .unwrap();

        // Redirected directories remain reserved until explicitly removed.
        run(vec![
            "--root".into(),
            root_str.clone(),
            "init".into(),
            "--dir".into(),
            fresh_dir.to_string_lossy().into_owned(),
        ])
        .unwrap();
        assert!(
            find_project(&gtd_root, "fresh_non_git_repo")
                .unwrap()
                .explicit_dir
        );
        #[cfg(unix)]
        {
            fs::remove_dir(&fresh_dir).unwrap();
            std::os::unix::fs::symlink(&repo_dir, &fresh_dir).unwrap();
            assert!(load_registry(&gtd_root)
                .unwrap()
                .iter()
                .any(|e| e.name == "fresh_non_git_repo" && !e.valid()));
        }

        // Removing one missing project never unregisters other unavailable projects.
        fs::remove_dir_all(&auto_repo_dir).unwrap();
        run(vec![
            "--root".into(),
            root_str.clone(),
            "remove".into(),
            "auto_discovered_repo".into(),
        ])
        .unwrap();
        assert!(find_project(&gtd_root, "auto_discovered_repo").is_err());
        assert!(load_registry(&gtd_root)
            .unwrap()
            .iter()
            .any(|e| e.name == "fresh_non_git_repo"));
        run(vec![
            "--root".into(),
            root_str.clone(),
            "remove".into(),
            "fresh_non_git_repo".into(),
        ])
        .unwrap();
        assert!(repo_dir.join("README.md").exists());

        assert!(validate_project_name("\u{6d4b}\u{8bd5}-app").is_ok());
        assert!(validate_project_name("../escape").is_err());
        assert!(validate_project_name("a/b").is_err());

        // Revoking the current project immediately restores Worker restrictions.
        run(vec![
            "--root".into(),
            root_str.clone(),
            "repos".into(),
            "--revoke-admin".into(),
            "sample_repo".into(),
        ])
        .unwrap();
        {
            assert!(run(vec!["--root".into(), root_str.clone(), "repos".into()]).is_ok());
            assert!(run(vec![
                "--root".into(),
                root_str.clone(),
                "remove".into(),
                "sample_repo".into()
            ])
            .is_err());
            assert!(run(vec![
                "--root".into(),
                root_str.clone(),
                "tasks".into(),
                "-A".into(),
            ])
            .is_err());
            assert!(run(vec![
                "--root".into(),
                root_str.clone(),
                "tasks".into(),
                "--thread".into(),
                tid1.clone(),
            ])
            .is_err());
            assert!(run(vec![
                "--root".into(),
                root_str.clone(),
                "tasks".into(),
                "sub_repo".into(),
            ])
            .is_err());
        }
    }

    #[test]
    fn test_git_worktree_shared_project() {
        let base = env::temp_dir().join(format!("gtd_wt_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let gtd_root = base.join("gtd_ws");
        let main_repo = base.join("my_app");
        let wt_repo = base.join("my_app_feat");
        fs::create_dir_all(&main_repo).unwrap();

        let git_in = |dir: &Path, args: &[&str]| {
            let st = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .status()
                .unwrap();
            assert!(st.success(), "git {:?} failed in {}", args, dir.display());
        };
        git_in(&main_repo, &["init", "-b", "main"]);
        git_in(&main_repo, &["config", "user.email", "test@example.com"]);
        git_in(&main_repo, &["config", "user.name", "Test"]);
        fs::write(main_repo.join("README.md"), "# Main\n").unwrap();
        git_in(&main_repo, &["add", "."]);
        git_in(&main_repo, &["commit", "-m", "init"]);

        let root_str = gtd_root.to_string_lossy().to_string();
        run(vec![
            "--root".into(),
            root_str.clone(),
            "init".into(),
            root_str.clone(),
        ])
        .unwrap();

        assert!(matches!(
            resolve_project_for_dir(&gtd_root, &main_repo).unwrap(),
            CwdProject::UnregisteredGit
        ));
        assert!(load_registry(&gtd_root).unwrap().is_empty());
        run(vec![
            "--root".into(),
            root_str.clone(),
            "init".into(),
            main_repo.to_string_lossy().to_string(),
        ])
        .unwrap();
        let main_target = resolve_project_for_dir(&gtd_root, &main_repo)
            .unwrap()
            .into_entry()
            .unwrap();
        assert_eq!(main_target.name, "my_app");
        // Create linked worktree from main
        git_in(
            &main_repo,
            &[
                "worktree",
                "add",
                "-b",
                "feat/login",
                wt_repo.to_str().unwrap(),
            ],
        );

        // Linked worktree resolves to the SAME logical project `my_app`, without registering a second project
        let wt_target = resolve_project_for_dir(&gtd_root, &wt_repo)
            .unwrap()
            .into_entry()
            .unwrap();
        assert_eq!(wt_target.name, "my_app");
        assert_eq!(load_registry(&gtd_root).unwrap().len(), 1);

        // Separate clone has its own .git and is NOT auto-registered or treated as `my_app`
        let clone_repo = base.join("my_app_clone");
        let st = Command::new("git")
            .args([
                "clone",
                "-q",
                main_repo.to_str().unwrap(),
                clone_repo.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(st.success());
        assert!(matches!(
            resolve_project_for_dir(&gtd_root, &clone_repo).unwrap(),
            CwdProject::UnregisteredGit
        ));
        assert_eq!(load_registry(&gtd_root).unwrap().len(), 1);

        git_in(
            &main_repo,
            &["worktree", "remove", "--force", wt_repo.to_str().unwrap()],
        );
        assert!(find_project(&gtd_root, "my_app").is_ok());

        // Git submodule inside `my_app` automatically attributes to `my_app` without registering a second project
        let sub_origin = base.join("sub_origin");
        fs::create_dir_all(&sub_origin).unwrap();
        git_in(&sub_origin, &["init", "-b", "main"]);
        git_in(&sub_origin, &["config", "user.email", "test@example.com"]);
        git_in(&sub_origin, &["config", "user.name", "Test"]);
        fs::write(sub_origin.join("mod.txt"), "hello\n").unwrap();
        git_in(&sub_origin, &["add", "."]);
        git_in(&sub_origin, &["commit", "-m", "sub init"]);

        git_in(
            &main_repo,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                sub_origin.to_str().unwrap(),
                "libs/submod",
            ],
        );
        let sub_dir = main_repo.join("libs").join("submod");
        let sub_target = resolve_project_for_dir(&gtd_root, &sub_dir)
            .unwrap()
            .into_entry()
            .unwrap();
        assert_eq!(sub_target.name, "my_app");
        assert_eq!(load_registry(&gtd_root).unwrap().len(), 1);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_admin_board_and_routing() {
        let base = env::temp_dir().join(format!("gtd_admin_proxy_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let gtd_root = base.join("gtd_ws");
        let hq_repo = base.join("hq");
        let svc_a = base.join("svc_a");
        let svc_b = base.join("svc_b");
        for d in [&hq_repo, &svc_a, &svc_b] {
            fs::create_dir_all(d).unwrap();
            let st = Command::new("git")
                .arg("-C")
                .arg(d)
                .args(["init", "-b", "main"])
                .status()
                .unwrap();
            assert!(st.success());
        }

        let root_str = gtd_root.to_string_lossy().to_string();
        run(vec![
            "--root".into(),
            root_str.clone(),
            "init".into(),
            hq_repo.to_string_lossy().to_string(),
        ])
        .unwrap();
        run(vec![
            "--root".into(),
            root_str.clone(),
            "init".into(),
            svc_a.to_string_lossy().to_string(),
        ])
        .unwrap();
        run(vec![
            "--root".into(),
            root_str.clone(),
            "init".into(),
            svc_b.to_string_lossy().to_string(),
        ])
        .unwrap();

        let t = add_task(
            &gtd_root,
            AddTaskParams {
                from: None,
                project: "hq".to_string(),
                title: "route auth refresh to owner".into(),
                thread: None,
                git_head: None,
                reply_to: vec!["svc_a".to_string()],
                body: Some("confidential payload".into()),
                attachments: Vec::new(),
            },
        )
        .unwrap();

        let opts = GlobalOpts {
            root: gtd_root.clone(),
            json: false,
            all: false,
            all_projects: false,
        };
        // Admin can filter global board by --thread, while Worker cannot
        let admin_all_opts = GlobalOpts {
            root: gtd_root.clone(),
            json: true,
            all: true,
            all_projects: true,
        };
        cmd_tasks(
            &admin_all_opts,
            &["--thread".into(), t.id.clone()],
            AccessMode::Admin,
        )
        .unwrap();
        assert!(cmd_tasks(
            &opts,
            &["--thread".into(), t.id.clone()],
            AccessMode::Worker,
        )
        .is_err());

        // Verify machine-readable error code classification
        assert_eq!(
            classify_error_code("task 'abc123' is already blocked"),
            "already_closed"
        );
        assert_eq!(
            classify_error_code("task 'abc123' is already in progress (owner: worker)"),
            "already_in_progress"
        );
        assert_eq!(
            classify_error_code("--if-open requires --start"),
            "invalid_argument"
        );
        assert_eq!(
            classify_error_code("cannot access repo 'b' via 'tasks' from '@a'"),
            "policy_denied"
        );
        assert_eq!(classify_error_code("task 'abc123' not found"), "not_found");

        let _ = fs::remove_dir_all(&base);
    }
}
