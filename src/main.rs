mod code_ro;
mod config;
mod git_ro;
mod hash;
mod json;
mod registry;
mod task;
mod time;
mod view;

use std::collections::{BTreeMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::thread;

use crate::code_ro::inspect_code;
use crate::config::{write_default_config_if_missing, Config, ScanConfig};
use crate::git_ro::{detect_git_toplevel, inspect_changes, inspect_git};
use crate::json::JsonValue;
use crate::registry::{
    load_registry, registry_path, save_registry, validate_project_name, ProjectEntry,
};
use crate::task::{
    add_task, claim_task, complete_task, counts_by_project, load_tasks, release_task, TaskCounts,
    TaskStatus,
};
use crate::time::now_rfc3339_utc;
use crate::view::{
    compute_freshness, default_agent_body, load_view, render_auto_block, view_path, write_view,
    Freshness, ProjectCheckResult, ViewMeta,
};

struct GlobalOpts {
    root: PathBuf,
    json: bool,
    all: bool,
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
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

fn run(raw_args: Vec<String>) -> Result<(), String> {
    let mut opts = GlobalOpts {
        root: default_gtd_root(),
        json: false,
        all: false,
    };

    let mut positional = Vec::new();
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
            "-h" | "--help" => {
                print_help();
                return Ok(());
            }
            "-V" | "--version" => {
                println!("gtd {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            other => positional.push(other.to_string()),
        }
        i += 1;
    }

    if positional.is_empty() {
        print_help();
        return Ok(());
    }

    if positional[0] == "init" {
        return cmd_init(&opts);
    }

    let cfg = Config::load(&opts.root)?;

    match positional[0].as_str() {
        "scan" => cmd_scan(&opts, &cfg.scan, &positional[1..]),
        "check" => cmd_check(&opts, &cfg, positional.get(1).map(|s| s.as_str())),
        "record" => cmd_record(&opts, &cfg, &positional[1..]),
        "add" => cmd_add(&opts, &positional[1..]),
        "tasks" => cmd_tasks(&opts, &positional[1..]),
        "claim" => cmd_claim(&opts, &positional[1..]),
        "done" => cmd_done(&opts, &positional[1..]),
        other => Err(format!("unknown command '{other}'. Run `gtd --help`.")),
    }
}

fn print_help() {
    println!(
        "gtd {} — Local-first project & task CLI for humans and AI agents\n\
         Share work, not context.\n\n\
         USAGE:\n\
           gtd [--json] [--root <dir>] <command> [args]\n\n\
         COMMANDS:\n\
           init                                    Initialize ~/.gtd (git + config.toml, idempotent)\n\
           scan <dir...>                           Discover & register git repos (single repo or parent dir)\n\
           check [project|.] [--all]               Check repo changes & active tasks (default: needs_attention only)\n\
           record [project] [--if <snapshot>]      Mark current repo state observed (defaults to CWD repo)\n\
           add [-p <project>] <title...>           Add a task (auto-detects/registers CWD repo; else global)\n\
           tasks [project|.] [--all]               List tasks (default: open + claimed; --all includes done)\n\
           claim <id> [--by <who>] [--force|--release]  Atomically claim, take over, or release a task\n\
           done <id>                               Mark a task done\n\n\
         GLOBAL FLAGS:\n\
           --json            Machine-readable JSON output (preferred for AI agents)\n\
           --root <dir>      Override GTD workspace dir (default: $GTD_ROOT or ~/.gtd)\n\n\
         AGENT WORKFLOW:\n\
           1. Run `gtd check --json` and `gtd tasks --json`.\n\
           2. Skip re-reading code when `needs_code_read` is false (local Git state unchanged).\n\
           3. Claim work with `gtd claim <id> --by <agent>` before editing.\n\
           4. Update `views/<project>.md` below `<!-- gtd:auto:end -->`, run `gtd record --if <snapshot_id>`,\n\
              then `gtd done <id>`.\n\
           Target repos are strictly read-only (`--no-optional-locks`, zero target writes).",
        env!("CARGO_PKG_VERSION")
    );
}

fn cmd_init(opts: &GlobalOpts) -> Result<(), String> {
    let existed = opts.root.exists();
    fs::create_dir_all(&opts.root)
        .map_err(|e| format!("failed to create {}: {e}", opts.root.display()))?;

    let mut git_initialized = false;
    if !opts.root.join(".git").exists() {
        let status = Command::new("git")
            .arg("-C")
            .arg(&opts.root)
            .args(["init", "-b", "main"])
            .output()
            .map_err(|e| format!("failed to run git init: {e}"))?;
        if !status.status.success() {
            let stderr = String::from_utf8_lossy(&status.stderr).trim().to_string();
            return Err(format!("git init failed: {stderr}"));
        }
        git_initialized = true;
    }

    let gitignore_path = opts.root.join(".gitignore");
    let mut created_gitignore = false;
    if !gitignore_path.exists() {
        fs::write(&gitignore_path, ".DS_Store\n.tasks.lock\n.tasks.tmp.*\n")
            .map_err(|e| format!("failed to write {}: {e}", gitignore_path.display()))?;
        created_gitignore = true;
    }

    let created_config = write_default_config_if_missing(&opts.root)?;

    let reg_path = registry_path(&opts.root);
    let mut created_registry = false;
    if !reg_path.exists() {
        save_registry(&opts.root, &[])?;
        created_registry = true;
    }

    let views_dir = opts.root.join("views");
    fs::create_dir_all(&views_dir)
        .map_err(|e| format!("failed to create {}: {e}", views_dir.display()))?;

    if opts.json {
        println!(
            "{}",
            JsonValue::obj(vec![
                (
                    "root",
                    JsonValue::Str(opts.root.to_string_lossy().to_string())
                ),
                ("dir_existed", JsonValue::Bool(existed)),
                ("git_initialized", JsonValue::Bool(git_initialized)),
                ("created_gitignore", JsonValue::Bool(created_gitignore)),
                ("created_config", JsonValue::Bool(created_config)),
                ("created_registry", JsonValue::Bool(created_registry)),
            ])
            .to_pretty_string()
        );
    } else {
        println!(
            "Initialized GTD workspace at `{}` (git_initialized: {}, created_config: {}, created_registry: {}).",
            opts.root.display(),
            git_initialized,
            created_config,
            created_registry
        );
    }
    Ok(())
}

fn sanitize_discovered_name(raw_name: &str) -> String {
    raw_name
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c.is_whitespace() || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect::<String>()
        .replace("..", "-")
}

/// Resolves the Git repo containing `dir`, auto-registering it into `projects.toml` if not yet listed.
fn ensure_project_for_dir(root: &Path, dir: &Path) -> Result<Option<ProjectEntry>, String> {
    let Some(repo_top) = detect_git_toplevel(dir) else {
        return Ok(None);
    };
    if let Ok(gtd_root_canon) = root.canonicalize() {
        if repo_top == gtd_root_canon {
            return Ok(None);
        }
    }

    let mut entries = load_registry(root)?;
    if let Some(existing) = entries.iter().find(|e| e.path == repo_top) {
        return Ok(Some(existing.clone()));
    }

    let raw_name = repo_top
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| {
            format!(
                "cannot derive project name from directory '{}'",
                repo_top.display()
            )
        })?;
    let sanitized = sanitize_discovered_name(raw_name);
    validate_project_name(&sanitized)?;
    if entries.iter().any(|e| e.name == sanitized) {
        return Err(format!(
            "auto-register conflict: project name '{sanitized}' is already registered for another path; edit projects.toml to set a unique alias for {}",
            repo_top.display()
        ));
    }

    let entry = ProjectEntry {
        name: sanitized,
        path: repo_top,
        tags: Vec::new(),
    };
    entries.push(entry.clone());
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    save_registry(root, &entries)?;
    Ok(Some(entry))
}

fn resolve_project_from_cwd(root: &Path) -> Result<ProjectEntry, String> {
    let cwd = env::current_dir().map_err(|e| format!("failed to get current directory: {e}"))?;
    ensure_project_for_dir(root, &cwd)?.ok_or_else(|| {
        "not inside a target git repository; specify <project> explicitly".to_string()
    })
}

fn resolve_project_or_cwd(root: &Path, name: Option<&str>) -> Result<ProjectEntry, String> {
    match name {
        None | Some(".") => resolve_project_from_cwd(root),
        Some(n) => find_project(root, n),
    }
}

fn cmd_scan(opts: &GlobalOpts, scan_cfg: &ScanConfig, args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        return Err("usage: gtd scan <dir...>".to_string());
    }

    let gtd_root_canon = opts.root.canonicalize().ok();
    let mut discovered = Vec::new();
    let mut visited = HashSet::new();
    for raw in args {
        let dir = Path::new(raw);
        let abs = dir
            .canonicalize()
            .map_err(|e| format!("invalid scan directory '{}': {e}", dir.display()))?;
        if !abs.is_dir() {
            return Err(format!("not a directory: {}", abs.display()));
        }
        discover_git_repos(
            &abs,
            0,
            scan_cfg.max_depth,
            gtd_root_canon.as_deref(),
            scan_cfg,
            &mut visited,
            &mut discovered,
        );
    }
    discovered.sort();
    discovered.dedup();

    let mut entries = load_registry(&opts.root)?;
    let mut added = Vec::new();
    let mut skipped_existing = Vec::new();
    let mut skipped_conflict = Vec::new();

    for repo_path in discovered {
        if entries.iter().any(|e| e.path == repo_path) {
            skipped_existing.push(repo_path);
            continue;
        }
        let Some(raw_name) = repo_path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let sanitized = sanitize_discovered_name(raw_name);
        if validate_project_name(&sanitized).is_err() {
            continue;
        }
        if entries.iter().any(|e| e.name == sanitized) {
            skipped_conflict.push((sanitized, repo_path));
            continue;
        }
        let entry = ProjectEntry {
            name: sanitized,
            path: repo_path,
            tags: Vec::new(),
        };
        entries.push(entry.clone());
        added.push(entry);
    }

    if !added.is_empty() {
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        save_registry(&opts.root, &entries)?;
    }

    if opts.json {
        println!(
            "{}",
            JsonValue::obj(vec![
                (
                    "added",
                    JsonValue::Array(added.iter().map(|e| e.to_json()).collect()),
                ),
                (
                    "skipped_existing",
                    JsonValue::Array(
                        skipped_existing
                            .iter()
                            .map(|p| JsonValue::Str(p.to_string_lossy().to_string()))
                            .collect(),
                    ),
                ),
                (
                    "skipped_conflict",
                    JsonValue::Array(
                        skipped_conflict
                            .iter()
                            .map(|(n, p)| {
                                JsonValue::obj(vec![
                                    ("name", JsonValue::Str(n.clone())),
                                    ("path", JsonValue::Str(p.to_string_lossy().to_string())),
                                ])
                            })
                            .collect(),
                    ),
                ),
            ])
            .to_pretty_string()
        );
    } else {
        println!(
            "Registered {} repo(s) (skipped {} already registered, {} name conflicts).",
            added.len(),
            skipped_existing.len(),
            skipped_conflict.len()
        );
        for e in &added {
            println!("- `{}` -> `{}`", e.name, e.path.display());
        }
        for (n, p) in &skipped_conflict {
            println!("- [conflict] `{n}` at `{}`", p.display());
        }
    }
    Ok(())
}

/// Recursively discovers git repositories according to `[scan]` config rules.
fn discover_git_repos(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    skip_root: Option<&Path>,
    scan_cfg: &ScanConfig,
    visited: &mut HashSet<PathBuf>,
    out: &mut Vec<PathBuf>,
) {
    let canon = if scan_cfg.follow_symlinks {
        match dir.canonicalize() {
            Ok(c) => c,
            Err(_) => return,
        }
    } else {
        dir.to_path_buf()
    };

    if let Some(skip) = skip_root {
        if canon == skip {
            return;
        }
    }
    if scan_cfg.follow_symlinks && !visited.insert(canon.clone()) {
        return;
    }

    if dir.join(".git").exists() {
        out.push(if scan_cfg.follow_symlinks {
            canon
        } else {
            dir.to_path_buf()
        });
        if scan_cfg.prune_at_git {
            return;
        }
    }
    if depth >= max_depth {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let is_symlink = ft.is_symlink();
        let entry_path = entry.path();
        if is_symlink {
            if !scan_cfg.follow_symlinks || !entry_path.is_dir() {
                continue;
            }
        } else if !ft.is_dir() {
            continue;
        }

        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == ".git" {
            continue;
        }
        if scan_cfg.skip_hidden && name_str.starts_with('.') {
            continue;
        }
        if scan_cfg.skip_dirs.iter().any(|s| s == name_str.as_ref()) {
            continue;
        }
        discover_git_repos(
            &entry_path,
            depth + 1,
            max_depth,
            skip_root,
            scan_cfg,
            visited,
            out,
        );
    }
}

fn default_agent_owner() -> String {
    env::var("GTD_AGENT")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "agent".to_string())
}

fn cmd_add(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let mut explicit_project: Option<String> = None;
    let mut title_parts: Vec<String> = Vec::new();
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "-p" | "--project" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for -p".to_string())?;
                validate_project_name(val)?;
                explicit_project = Some(val.clone());
            }
            other => title_parts.push(other.to_string()),
        }
        idx += 1;
    }

    if title_parts.is_empty() {
        return Err("usage: gtd add [-p <project>] <title...>".to_string());
    }

    let project = if let Some(p) = explicit_project {
        p
    } else {
        let cwd =
            env::current_dir().map_err(|e| format!("failed to get current directory: {e}"))?;
        if let Some(entry) = ensure_project_for_dir(&opts.root, &cwd)? {
            entry.name
        } else {
            let entries = load_registry(&opts.root)?;
            let first = title_parts[0].as_str();
            if title_parts.len() >= 2
                && (first == "global" || entries.iter().any(|e| e.name == first))
            {
                title_parts.remove(0)
            } else {
                "global".to_string()
            }
        }
    };

    let title = title_parts.join(" ");
    let item = add_task(&opts.root, project, title)?;
    if opts.json {
        println!("{}", item.to_json().to_pretty_string());
    } else {
        println!(
            "Added task `{}` (`@{}`): {}",
            item.id, item.project, item.title
        );
    }
    Ok(())
}

fn cmd_tasks(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let mut filter_proj: Option<String> = None;
    for arg in args {
        if filter_proj.is_none() {
            filter_proj = Some(arg.clone());
        } else {
            return Err(format!("unexpected argument '{arg}'"));
        }
    }

    if filter_proj.as_deref() == Some(".") {
        filter_proj = Some(resolve_project_from_cwd(&opts.root)?.name);
    }

    let items = load_tasks(&opts.root)?;
    let filtered: Vec<_> = items
        .into_iter()
        .filter(|it| {
            if let Some(p) = &filter_proj {
                if &it.project != p {
                    return false;
                }
            }
            opts.all || it.status != TaskStatus::Done
        })
        .collect();

    if opts.json {
        let arr = JsonValue::Array(filtered.iter().map(|i| i.to_json()).collect());
        println!("{}", arr.to_pretty_string());
    } else if filtered.is_empty() {
        println!("No tasks found.");
    } else {
        for it in &filtered {
            let mark = match it.status {
                TaskStatus::Open => "[ ]",
                TaskStatus::Claimed => "[~]",
                TaskStatus::Done => "[x]",
            };
            let owner = it
                .owner
                .as_deref()
                .map(|o| format!(" [claimed:{o}]"))
                .unwrap_or_default();
            println!(
                "- {mark} `{}` `[{}]` `@{}`{owner} {}",
                it.id, it.date, it.project, it.title
            );
        }
    }
    Ok(())
}

fn cmd_claim(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let id = args
        .first()
        .ok_or_else(|| "usage: gtd claim <id> [--by <who>] [--force|--release]".to_string())?;
    let mut owner = default_agent_owner();
    let mut force = false;
    let mut release = false;
    let mut idx = 1;
    while idx < args.len() {
        match args[idx].as_str() {
            "--by" => {
                idx += 1;
                owner = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --by".to_string())?
                    .clone();
            }
            "--force" => force = true,
            "--release" => release = true,
            other => return Err(format!("unexpected argument '{other}'")),
        }
        idx += 1;
    }

    if release {
        let released = release_task(&opts.root, id)?;
        if opts.json {
            println!("{}", released.to_json().to_pretty_string());
        } else {
            println!(
                "Released task `{}` (`@{}`) back to open: {}",
                released.id, released.project, released.title
            );
        }
    } else {
        let claimed = claim_task(&opts.root, id, &owner, force)?;
        if opts.json {
            println!("{}", claimed.to_json().to_pretty_string());
        } else {
            println!(
                "Claimed task `{}` (`@{}`) by `{}`: {}",
                claimed.id,
                claimed.project,
                claimed.owner.as_deref().unwrap_or("agent"),
                claimed.title
            );
        }
    }
    Ok(())
}

fn cmd_done(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let id = args
        .first()
        .ok_or_else(|| "usage: gtd done <id>".to_string())?;
    let done = complete_task(&opts.root, id)?;
    if opts.json {
        println!("{}", done.to_json().to_pretty_string());
    } else {
        println!(
            "Completed task `{}` (`@{}`): {}",
            done.id, done.project, done.title
        );
    }
    Ok(())
}

fn find_project(root: &Path, name: &str) -> Result<ProjectEntry, String> {
    let entries = load_registry(root)?;
    entries
        .into_iter()
        .find(|e| e.name == name)
        .ok_or_else(|| format!("project '{name}' not registered in projects.toml"))
}

fn check_single_project(
    root: &Path,
    cfg: &Config,
    entry: &ProjectEntry,
    tasks: TaskCounts,
) -> ProjectCheckResult {
    let existing = load_view(root, entry);
    let mut meta = existing
        .as_ref()
        .map(|d| d.meta.clone())
        .unwrap_or_else(|| ViewMeta {
            project: entry.name.clone(),
            path: entry.path.to_string_lossy().to_string(),
            ..Default::default()
        });

    let git_res = inspect_git(&entry.path, &cfg.git);
    let (git, error) = match git_res {
        Ok(g) => (Some(g), None),
        Err(e) => (None, Some(e)),
    };

    let (freshness, stale_reason) =
        compute_freshness(existing.as_ref().map(|d| &d.meta), git.as_ref());
    let changes = if freshness == Freshness::Stale {
        inspect_changes(&entry.path, meta.observed_head.as_deref(), &cfg.git).ok()
    } else {
        None
    };

    meta.freshness = freshness.as_str().to_string();
    meta.last_scanned_at = Some(now_rfc3339_utc());

    ProjectCheckResult {
        entry: entry.clone(),
        freshness,
        stale_reason,
        view_path: view_path(root, &entry.name),
        meta,
        git,
        code: None,
        changes,
        open_tasks: tasks.open,
        claimed_tasks: tasks.claimed,
        error,
    }
}

fn check_projects_parallel(
    root: &Path,
    cfg: &Config,
    entries: &[ProjectEntry],
    task_counts: &BTreeMap<String, TaskCounts>,
) -> Vec<ProjectCheckResult> {
    let concurrency = cfg.runtime.max_concurrency.max(1);
    let mut results = Vec::with_capacity(entries.len());
    for chunk in entries.chunks(concurrency) {
        thread::scope(|s| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|entry| {
                    let counts = task_counts.get(&entry.name).copied().unwrap_or_default();
                    s.spawn(move || check_single_project(root, cfg, entry, counts))
                })
                .collect();
            for handle in handles {
                if let Ok(res) = handle.join() {
                    results.push(res);
                }
            }
        });
    }
    results
}

fn cmd_check(opts: &GlobalOpts, cfg: &Config, project: Option<&str>) -> Result<(), String> {
    let single_mode = project.is_some();
    let entries = match project {
        Some(".") => vec![resolve_project_from_cwd(&opts.root)?],
        Some(name) => vec![find_project(&opts.root, name)?],
        None => load_registry(&opts.root)?,
    };
    let total_projects = entries.len();
    let task_items = load_tasks(&opts.root)?;
    let task_counts = counts_by_project(&task_items);

    let all_results = check_projects_parallel(&opts.root, cfg, &entries, &task_counts);
    let show_all = single_mode || opts.all;
    let fresh_skipped = if show_all {
        0
    } else {
        all_results.iter().filter(|r| !r.needs_attention()).count()
    };
    let displayed: Vec<ProjectCheckResult> = if show_all {
        all_results
    } else {
        all_results
            .into_iter()
            .filter(|r| r.needs_attention())
            .collect()
    };
    let global_tasks = task_counts.get("global").copied().unwrap_or_default();

    if opts.json {
        let obj = JsonValue::obj(vec![
            ("checked_at", JsonValue::Str(now_rfc3339_utc())),
            ("total_projects", JsonValue::Uint(total_projects as u64)),
            ("fresh_skipped", JsonValue::Uint(fresh_skipped as u64)),
            (
                "global_open_tasks",
                JsonValue::Uint(global_tasks.open as u64),
            ),
            (
                "global_claimed_tasks",
                JsonValue::Uint(global_tasks.claimed as u64),
            ),
            (
                "projects",
                JsonValue::Array(displayed.iter().map(|r| r.to_json()).collect()),
            ),
        ]);
        println!("{}", obj.to_pretty_string());
        return Ok(());
    }

    if total_projects == 0 {
        println!("No projects registered.");
        if global_tasks.open > 0 || global_tasks.claimed > 0 {
            println!(
                "Global tasks: {} open, {} claimed.",
                global_tasks.open, global_tasks.claimed
            );
        }
        return Ok(());
    }
    if displayed.is_empty() {
        println!(
            "All {total_projects} project(s) are fresh with no active tasks (use --all to list them)."
        );
        if global_tasks.open > 0 || global_tasks.claimed > 0 {
            println!(
                "Global tasks: {} open, {} claimed.",
                global_tasks.open, global_tasks.claimed
            );
        }
        return Ok(());
    }
    if fresh_skipped > 0 {
        println!(
            "_Showing {} project(s) needing attention ({fresh_skipped} fresh skipped; use --all for all)._\n",
            displayed.len()
        );
    }
    if global_tasks.open > 0 || global_tasks.claimed > 0 {
        println!(
            "_Global tasks: {} open, {} claimed._\n",
            global_tasks.open, global_tasks.claimed
        );
    }

    for r in &displayed {
        let reason_str = r
            .stale_reason
            .map(|rs| format!(" [{}]", rs.as_str()))
            .unwrap_or_default();
        let hint = if r.needs_code_read() {
            " (needs code read)"
        } else if r.open_tasks > 0 || r.claimed_tasks > 0 {
            " (skip code re-read; tasks active)"
        } else {
            " (skip code re-read)"
        };
        println!(
            "### `{}` — `{}`{reason_str}{hint}",
            r.entry.name,
            r.freshness.as_str()
        );
        if let Some(g) = &r.git {
            println!(
                "- Git: `{}` (`{}`), {} (snapshot `{}`)",
                g.branch,
                g.short_head(),
                if g.is_clean() {
                    "clean".to_string()
                } else {
                    format!("dirty ({} files)", g.dirty_files.len())
                },
                g.snapshot_id
            );
            if single_mode && !g.dirty_files.is_empty() {
                let limit = cfg.git.dirty_files_display_limit;
                for f in g.dirty_files.iter().take(limit) {
                    println!("  - `[{}]` `{}`", f.status, f.path);
                }
                if g.dirty_files.len() > limit {
                    println!("  - ... and {} more", g.dirty_files.len() - limit);
                }
            }
        } else if let Some(err) = &r.error {
            println!("- Error: {err}");
        }
        if r.open_tasks > 0 || r.claimed_tasks > 0 {
            println!(
                "- Tasks: {} open, {} claimed",
                r.open_tasks, r.claimed_tasks
            );
        }
        if let Some(ch) = &r.changes {
            println!(
                "- Changes: {} commits, {} committed files, {} dirty files",
                ch.commits_since.len(),
                ch.committed_files.len(),
                ch.dirty_files.len()
            );
            if single_mode {
                for c in &ch.commits_since {
                    println!(
                        "  - commit `{}` {}",
                        c.sha.chars().take(7).collect::<String>(),
                        c.subject
                    );
                }
            }
        }
        println!();
    }
    Ok(())
}

fn cmd_record(opts: &GlobalOpts, cfg: &Config, args: &[String]) -> Result<(), String> {
    let mut name: Option<String> = None;
    let mut expected_snapshot: Option<String> = None;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--if" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --if".to_string())?;
                expected_snapshot = Some(val.clone());
            }
            other => {
                if name.is_none() {
                    name = Some(other.to_string());
                } else {
                    return Err(format!("unexpected argument '{other}'"));
                }
            }
        }
        idx += 1;
    }

    let entry = resolve_project_or_cwd(&opts.root, name.as_deref())?;
    let git = inspect_git(&entry.path, &cfg.git)?;
    if let Some(expected) = &expected_snapshot {
        if git.snapshot_id != *expected {
            return Err(format!(
                "snapshot mismatch for '{}': expected '{}', current is '{}' (repository changed since check; re-run `gtd check {}`)",
                entry.name, expected, git.snapshot_id, entry.name
            ));
        }
    }
    let code = inspect_code(&entry.path, &cfg.code).ok();
    let existing = load_view(&opts.root, &entry);

    let now = now_rfc3339_utc();
    let mut meta = existing
        .as_ref()
        .map(|d| d.meta.clone())
        .unwrap_or_else(|| ViewMeta {
            project: entry.name.clone(),
            path: entry.path.to_string_lossy().to_string(),
            ..Default::default()
        });

    meta.project = entry.name.clone();
    meta.path = entry.path.to_string_lossy().to_string();
    meta.freshness = Freshness::Fresh.as_str().to_string();
    meta.observed_at = Some(now.clone());
    meta.observed_branch = Some(git.branch.clone());
    meta.observed_head = Some(git.head.clone());
    meta.observed_dirty_hash = Some(git.dirty_hash.clone());
    meta.last_scanned_at = Some(now.clone());

    let body = existing
        .map(|d| d.agent_body)
        .unwrap_or_else(default_agent_body);
    let auto_block = render_auto_block(Some(&git), code.as_ref(), None);
    let written = write_view(&opts.root, &entry, &meta, &auto_block, &body)?;

    if opts.json {
        println!(
            "{}",
            JsonValue::obj(vec![
                ("project", JsonValue::Str(entry.name)),
                ("freshness", JsonValue::Str("fresh".to_string())),
                ("snapshot_id", JsonValue::Str(git.snapshot_id)),
                ("observed_at", JsonValue::Str(now)),
                ("observed_head", JsonValue::Str(git.head)),
                ("observed_dirty_hash", JsonValue::Str(git.dirty_hash)),
                (
                    "view_path",
                    JsonValue::Str(written.to_string_lossy().to_string()),
                ),
            ])
            .to_pretty_string()
        );
    } else {
        println!(
            "Recorded observation for `{}` at `{}` (head `{}`, snapshot `{}`) -> `{}`",
            entry.name,
            now,
            git.short_head(),
            git.snapshot_id,
            written.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::view::StaleReason;
    use std::fs;
    use std::process::Command;

    #[test]
    fn test_end_to_end_freshness_and_tasks() {
        let base = env::temp_dir().join(format!("gtd_e2e_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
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

        // 1. Idempotent init
        run(vec!["--root".into(), root_str.clone(), "init".into()]).unwrap();
        assert!(gtd_root.join(".git").exists());
        assert!(gtd_root.join("config.toml").exists());
        assert!(gtd_root.join("projects.toml").exists());
        let cfg_file = gtd_root.join("config.toml");
        let custom_cfg = "# custom\n[runtime]\nmax_concurrency = 3\n";
        fs::write(&cfg_file, custom_cfg).unwrap();
        run(vec!["--root".into(), root_str.clone(), "init".into()]).unwrap();
        assert_eq!(fs::read_to_string(&cfg_file).unwrap(), custom_cfg);

        // 2. Recursive scan discovers both parent and nested repos
        run(vec![
            "--root".into(),
            root_str.clone(),
            "scan".into(),
            repos_parent.to_string_lossy().to_string(),
        ])
        .unwrap();

        let cfg = Config::load(&gtd_root).unwrap();
        assert_eq!(cfg.runtime.max_concurrency, 3);
        let entry = find_project(&gtd_root, "sample_repo").unwrap();
        assert!(find_project(&gtd_root, "sub_repo").is_ok());

        // 2b. Auto-discovery & auto-registration from a repo subdirectory (never registers gtd_root)
        let auto_entry = ensure_project_for_dir(&gtd_root, &auto_sub)
            .unwrap()
            .unwrap();
        assert_eq!(auto_entry.name, "auto_discovered_repo");
        assert!(find_project(&gtd_root, "auto_discovered_repo").is_ok());
        assert!(ensure_project_for_dir(&gtd_root, &gtd_root)
            .unwrap()
            .is_none());

        let res1 = check_single_project(&gtd_root, &cfg, &entry, TaskCounts::default());
        assert_eq!(res1.freshness, Freshness::Unobserved);
        assert_eq!(
            inspect_code(&repo_dir, &cfg.code)
                .unwrap()
                .marker_count("TODO"),
            1
        );

        // 3. Record observation -> fresh
        run(vec![
            "--root".into(),
            root_str.clone(),
            "record".into(),
            "sample_repo".into(),
        ])
        .unwrap();
        let res2 = check_single_project(&gtd_root, &cfg, &entry, TaskCounts::default());
        assert_eq!(res2.freshness, Freshness::Fresh);

        // 4. Dirty edit -> stale
        fs::write(repo_dir.join("README.md"), "# Sample\n// TODO: edited\n").unwrap();
        let res3 = check_single_project(&gtd_root, &cfg, &entry, TaskCounts::default());
        assert_eq!(res3.freshness, Freshness::Stale);
        assert_eq!(res3.stale_reason, Some(StaleReason::DirtyChanged));

        // 5. Partial staging change (index blob changes while worktree bytes & MM status stay identical) -> stale
        fs::write(repo_dir.join("README.md"), "# Sample\nline-a-v1\nline-b\n").unwrap();
        git_in(&repo_dir, &["add", "README.md"]);
        fs::write(
            repo_dir.join("README.md"),
            "# Sample\nline-a-v1\nline-b-worktree\n",
        )
        .unwrap();
        run(vec![
            "--root".into(),
            root_str.clone(),
            "record".into(),
            "sample_repo".into(),
        ])
        .unwrap();
        let res5a = check_single_project(&gtd_root, &cfg, &entry, TaskCounts::default());
        assert_eq!(res5a.freshness, Freshness::Fresh);

        fs::write(repo_dir.join("README.md"), "# Sample\nline-a-v2\nline-b\n").unwrap();
        git_in(&repo_dir, &["add", "README.md"]);
        fs::write(
            repo_dir.join("README.md"),
            "# Sample\nline-a-v1\nline-b-worktree\n",
        )
        .unwrap();
        let res5b = check_single_project(&gtd_root, &cfg, &entry, TaskCounts::default());
        assert_eq!(res5b.freshness, Freshness::Stale);
        assert_eq!(res5b.stale_reason, Some(StaleReason::DirtyChanged));

        // 6. Race-free record with --if <snapshot>
        let old_snap = res5a.git.as_ref().unwrap().snapshot_id.clone();
        let cur_snap = res5b.git.as_ref().unwrap().snapshot_id.clone();
        assert_ne!(old_snap, cur_snap);
        assert!(run(vec![
            "--root".into(),
            root_str.clone(),
            "record".into(),
            "sample_repo".into(),
            "--if".into(),
            old_snap,
        ])
        .is_err());
        assert_eq!(
            check_single_project(&gtd_root, &cfg, &entry, TaskCounts::default()).freshness,
            Freshness::Stale
        );
        run(vec![
            "--root".into(),
            root_str.clone(),
            "record".into(),
            "sample_repo".into(),
            "--if".into(),
            cur_snap,
        ])
        .unwrap();
        let res6 = check_single_project(&gtd_root, &cfg, &entry, TaskCounts::default());
        assert_eq!(res6.freshness, Freshness::Fresh);
        assert!(!res6.needs_code_read());
        assert!(!res6.needs_attention());

        // 7. Flat task coordination: add, tasks, claim, --release, --force, done
        run(vec![
            "--root".into(),
            root_str.clone(),
            "add".into(),
            "-p".into(),
            "sample_repo".into(),
            "implement".into(),
            "feature".into(),
        ])
        .unwrap();
        run(vec![
            "--root".into(),
            root_str.clone(),
            "add".into(),
            "-p".into(),
            "sample_repo".into(),
            "write".into(),
            "docs".into(),
        ])
        .unwrap();

        let res7 = check_single_project(
            &gtd_root,
            &cfg,
            &entry,
            TaskCounts {
                open: 2,
                claimed: 0,
            },
        );
        assert_eq!(res7.freshness, Freshness::Fresh);
        assert!(!res7.needs_code_read());
        assert!(res7.needs_attention());

        run(vec![
            "--root".into(),
            root_str.clone(),
            "claim".into(),
            "01".into(),
            "--by".into(),
            "codex".into(),
        ])
        .unwrap();
        assert!(run(vec![
            "--root".into(),
            root_str.clone(),
            "claim".into(),
            "01".into(),
            "--by".into(),
            "claude".into(),
        ])
        .is_err());
        run(vec![
            "--root".into(),
            root_str.clone(),
            "claim".into(),
            "01".into(),
            "--release".into(),
        ])
        .unwrap();
        run(vec![
            "--root".into(),
            root_str.clone(),
            "claim".into(),
            "01".into(),
            "--by".into(),
            "claude".into(),
        ])
        .unwrap();
        run(vec![
            "--root".into(),
            root_str.clone(),
            "done".into(),
            "01".into(),
        ])
        .unwrap();
        let all_tasks = load_tasks(&gtd_root).unwrap();
        assert_eq!(all_tasks[0].status, TaskStatus::Done);
        assert_eq!(all_tasks[1].status, TaskStatus::Open);

        run(vec![
            "--root".into(),
            root_str,
            "tasks".into(),
            "--json".into(),
        ])
        .unwrap();

        assert!(validate_project_name("\u{6d4b}\u{8bd5}-app").is_ok());
        assert!(validate_project_name("../escape").is_err());
        assert!(validate_project_name("a/b").is_err());

        let _ = fs::remove_dir_all(&base);
    }
}
