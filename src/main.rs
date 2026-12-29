mod config;
mod git_ro;
mod handoff;
mod hash;
mod json;
mod registry;
mod skill;
mod task;
mod time;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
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
use crate::git_ro::{detect_git_toplevel, detect_git_worktree};
use crate::json::JsonValue;
use crate::registry::{
    load_registry, registry_path, save_registry, validate_project_name, ProjectEntry,
};
use crate::task::{
    add_task, claim_task, close_task, counts_by_project, export_task_attachments, forward_task,
    get_task, load_tasks, prune_orphan_attachments, release_task, store_attachment, AddTaskParams,
    CloseResolution, ForwardTaskParams, TaskStatus, DEFAULT_CLAIM_TTL_SECS,
};
use crate::time::{format_duration_short, now_unix_secs, parse_duration_secs, parse_rfc3339_utc};

struct GlobalOpts {
    root: PathBuf,
    json: bool,
    all: bool,
    all_projects: bool,
}

fn classify_error_code(msg: &str) -> &'static str {
    match msg {
        handoff::SETUP => return "handoff_git_required",
        "timed out waiting for handoff lock" => return "lock_timeout",
        git_ro::UNAVAILABLE => return "git_unavailable",
        git_ro::NOT_REPO => return "not_git_repository",
        git_ro::DENIED => return "git_access_denied",
        git_ro::FAILED => return "git_detection_failed",
        _ => {}
    }
    if msg.contains("already claimed") || msg.contains("is claimed; pass --token") {
        "claim_conflict"
    } else if msg.contains("invalid or stale claim token") {
        "invalid_token"
    } else if msg.contains("cannot forward closed task")
        || msg.contains("is already done")
        || msg.contains("is already rejected")
        || msg.contains("is already blocked")
    {
        "already_closed"
    } else if msg.contains("not found") || msg.contains("is not registered") {
        "not_found"
    } else if msg.contains("timed out waiting for task lock") {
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
    Full,
    AdminNonTty,
    Worker,
}

fn detect_access_mode(cfg: &Config, root: &Path) -> AccessMode {
    let is_tty = io::stdout().is_terminal();
    let has_human_env = env::var("GTD_HUMAN").ok().as_deref() == Some("1");
    let is_human = if cfg.policy.require_human_env {
        is_tty && has_human_env
    } else if cfg.policy.restrict_non_tty {
        is_tty
    } else {
        true
    };
    if is_human {
        return AccessMode::Full;
    }
    if !cfg.policy.admin_repos.is_empty() {
        if let Ok(cwd) = env::current_dir() {
            if let Some(wt) = detect_git_worktree(&cwd) {
                if let Ok(entries) = load_registry(root) {
                    if let Some(entry) = entries.iter().find(|e| e.path == wt.main_repo_root) {
                        if cfg.policy.admin_repos.iter().any(|r| r == &entry.name) {
                            return AccessMode::AdminNonTty;
                        }
                    }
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

    if positional.is_empty() {
        positional.push("resume".into());
    }
    if show_help {
        let cfg = Config::load(&opts.root).unwrap_or_default();
        let mode = detect_access_mode(&cfg, &opts.root);
        print_help(mode);
        return Ok(());
    }

    if positional[0] == "install-skill" {
        return skill::install(&positional[1..], opts.json);
    }

    if positional[0] == "init" {
        return cmd_init(&opts, &positional[1..]);
    }

    let cfg = Config::load(&opts.root)?;
    let mode = detect_access_mode(&cfg, &opts.root);
    let restricted = mode == AccessMode::Worker;
    if restricted && opts.all_projects {
        return Err(
            "'-A/--all-projects' is disabled in non-interactive mode (policy.restrict_non_tty)"
                .to_string(),
        );
    }

    match positional[0].as_str() {
        cmd @ ("resume" | "handoff" | "fresh") => {
            handoff::run(&opts, cmd, &positional[1..], restricted)
        }
        "repos" => cmd_repos(&opts, &positional[1..]),
        "prune" => {
            if restricted {
                return Err(
                    "'prune' is disabled in non-interactive mode (policy.restrict_non_tty)"
                        .to_string(),
                );
            }
            cmd_prune(&opts, &positional[1..])
        }
        "add" => cmd_add(&opts, &cfg, &positional[1..], mode),
        "forward" => cmd_forward(&opts, &positional[1..], mode),
        "show" => cmd_show(&opts, &positional[1..], mode),
        "tasks" => cmd_tasks(&opts, &positional[1..], mode),
        "claim" => cmd_claim(&opts, &positional[1..], mode),
        "close" => cmd_close(&opts, &cfg, &positional[1..], mode),
        other => Err(format!("unknown command '{other}'. Run `gtd --help`.")),
    }
}

fn print_help(mode: AccessMode) {
    let ver = env!("CARGO_PKG_VERSION");
    match mode {
        AccessMode::Worker => {
            println!(
                "gtd {ver} — Local-first repo & task CLI\n\
                 Share work, not context.\n\n\
                 USAGE:\n\
                   gtd [--json] <command> [args]\n\n\
                 COMMANDS:\n\
                   install-skill codex [--force]               Install the user-level Codex skill $gtd\n\
                   resume [-p <repo>] [--days N] [--limit N]    Recent handoffs and outstanding tasks (default command)\n\
                   fresh <text>|--stdin                         Save handoff and print manual session steps\n\
                   handoff [-p <repo>] <text>|--stdin           Append and commit in Git-backed GTD workspace\n\
                   repos                                        List registered repos and active task counts\n\
                   init [--name <alias>] [dir]                  Register an existing Git working tree\n\
                   add [-p <repo>] <title...> [--body <text>|--stdin] [--attach <file>]... [--reply] [--reply-to <r>]...\n\
                                                                Add a task (title <= 256 chars; put details in --body/--stdin)\n\
                   forward <id> <repo>... [--reply] [--reply-to <r>]... [--title <text>] [--token <tok>]\n\
                                                                Forward a current repo task (envelope + attachments) to target repo(s)\n\
                   show <id> [--export [dir]]                   Show current repo task details & optionally export attachments\n\
                   tasks [--all|--open] [--limit <n>] [--offset <n>]\n\
                                                                List current repo tasks (titles & metadata)\n\
                   claim <id> [--ttl <dur>] [--token <tok>] [--by <label>] [--release]\n\
                                                                Claim (default TTL 30m, min 1m; issues lease token), renew, or release\n\
                   close <id> [--reject|--blocked] [--token <tok>] [--result <text>|--stdin] [--attach <file>]...\n\
                                                                Close a task as done [x] (default), rejected [~], or blocked [?]\n\n\
                 GLOBAL FLAGS:\n\
                   --json    Machine-readable JSON output\n\
                   --all     Include closed tasks\n\n\
                 WORKFLOW:\n\
                   1. Run `gtd tasks --open --json` in the current repo.\n\
                   2. Inspect a task with `gtd show <id>`.\n\
                   3. Claim with `gtd claim <id> --ttl 30m --json` (save `claim_token`).\n\
                   4. Renew with `--token <tok>`, finish with `gtd close <id> --token <tok>`."
            );
        }
        AccessMode::AdminNonTty => {
            println!(
                "gtd {ver} — Local-first repo & task CLI (Coordinator Mode)\n\
                 Share work, not context.\n\n\
                 USAGE:\n\
                   gtd [--json] <command> [args]\n\n\
                 COMMANDS:\n\
                   install-skill codex [--force]               Install the user-level Codex skill $gtd\n\
                   resume [-p <repo>] [--days N] [--limit N]    Recent handoffs and outstanding tasks (default command)\n\
                   fresh <text>|--stdin                         Save handoff and print manual session steps\n\
                   handoff [-p <repo>] <text>|--stdin           Append and commit in Git-backed GTD workspace\n\
                   init [--name <alias>] [dir]                  Register an existing Git working tree\n\
                   repos                                        List registered repos and active task counts\n\
                   prune [--dry-run]                            Remove missing repos and unused attachments\n\
                   add [-p <repo>] <title...> [--body <text>|--stdin] [--attach <file>]... [--reply] [--reply-to <r>]... [--thread <id>]\n\
                                                                Dispatch a task (title <= 256 chars; use --reply for auto-reply)\n\
                   forward <id> <repo>... [--reply] [--reply-to <r>]... [--title <text>]\n\
                                                                Transparently forward/re-route an open task (without opening body/attachments)\n\
                   tasks [repo|.] [-A] [--all|--open] [--thread <id>] [--limit <n>] [--offset <n>]\n\
                                                                List tasks across repos (titles, status, thread & metadata only)\n\n\
                 GLOBAL FLAGS:\n\
                   --json                Machine-readable JSON output\n\
                   -A, --all-projects    Operate across all repos (task metadata only)\n\
                   --all                 Include closed tasks\n\n\
                 COORDINATOR WORKFLOW:\n\
                   1. Inspect the global board with `gtd repos --json` and `gtd tasks -A --json` (titles & thread only).\n\
                   2. Forward incoming or misrouted tasks with `gtd forward <id> <repo>... [--reply]` without opening their contents.\n\
                   3. Trace cross-repo chains with `gtd tasks -A --all --thread <id>` and dispatch new work via `gtd add -p <repo> <title> --reply`."
            );
        }
        AccessMode::Full => {
            println!(
                "gtd {ver} — Local-first repo & task CLI for humans and AI agents\n\
                 Share work, not context.\n\n\
                 USAGE:\n\
                   gtd [--json] [--root <dir>] <command> [args]\n\n\
                 COMMANDS:\n\
                   install-skill codex [--force]               Install the user-level Codex skill $gtd\n\
                   resume [-p <repo>] [--days N] [--limit N]    Recent handoffs and outstanding tasks (default command)\n\
                   fresh <text>|--stdin                         Save handoff and print manual session steps\n\
                   handoff [-p <repo>] <text>|--stdin           Append and commit in Git-backed GTD workspace\n\
                   init [--name <alias>] [dir]                  Register an existing Git working tree\n\
                   repos                                        List registered repos and active task counts\n\
                   prune [--dry-run]                            Remove missing repos and unused attachments\n\
                   add [-p <repo>] <title...> [--body <text>|--stdin] [--attach <file>]... [--reply] [--reply-to <r>]... [--thread <id>]\n\
                                                                Add a task (title <= 256 chars; put details in --body/--stdin)\n\
                   forward <id> <repo>... [--reply] [--reply-to <r>]... [--title <text>] [--token <tok>] [--force]\n\
                                                                Forward/re-route a task envelope (body + attachments) to target repo(s)\n\
                   show <id> [--export [dir]]                   Show task details (and optionally export attachments to a dir)\n\
                   tasks [repo|.] [-A] [--all|--open] [--thread <id>] [--limit <n>] [--offset <n>]\n\
                                                                List tasks (CWD repo; requires <repo> or -A outside git)\n\
                   claim <id> [--ttl <dur>] [--token <tok>] [--by <label>] [--force|--release]\n\
                                                                Claim (default TTL 30m, min 1m; issues lease token), renew, or release\n\
                   close <id> [--reject|--blocked] [--token <tok>] [--force] [--result <text>|--stdin] [--attach <file>]...\n\
                                                                Close a task as done [x] (default), rejected [~], or blocked [?]\n\n\
                 GLOBAL FLAGS:\n\
                   --json                Machine-readable JSON output (preferred for AI agents)\n\
                   -A, --all-projects    Operate across all registered repos even inside a repo\n\
                   --all                 Include closed tasks\n\
                   --root <dir>          Override workspace directory\n\n\
                 AGENT WORKFLOW:\n\
                   1. Inside a repo, run `gtd tasks --json` for the current repo.\n\
                   2. Inspect a task with `gtd show <id>`.\n\
                   3. Claim work with `gtd claim <id> --ttl 30m --json` (save the returned `claim_token`).\n\
                   4. Renew with `gtd claim <id> --token <tok> --ttl 30m`, and finish with `gtd close <id> --token <tok>`.\n\
                   Target repos are strictly read-only during inspection (`--no-optional-locks`)."
            );
        }
    }
    println!(
        r#"
RESUME OPTIONS (N must be a positive integer):
  --limit N    Read the last N handoff entries across days.
  --days N     Search the N most recent days with entries.
  Together, --limit caps the total across the selected days.
  With neither option, read the latest five entries. Bare gtd means gtd resume.
  --handoffs-only skips tasks, including for cross-project comparisons.
  Legacy handoff reads with --days, --limit or -p are deprecated.
  Bare handoff requires text or --stdin and never waits for implicit input.

SESSION HANDOFF FOR AGENTS (no skill or task required):
  When the user requests a handoff, use the current repo by default.
  For a named repo, add -p <repo> to BOTH commands. Never fall back on error.
  1. Read recent entries with `gtd resume --handoffs-only --limit 5 --json`. Stop if the read fails.
  2. Compare this session with those entries. Skip writing if nothing material changed.
     Summarize only new decisions and reasons, corrections, verified results and
     remaining work with a concrete next step. Cite relevant commits or relative paths.
     Omit secrets, claim tokens, raw transcripts and bulk logs.
  3. Send the summary as literal text to `gtd handoff --stdin --json`.
     GTD commits new entries automatically. Report appended=true (saved) or
     appended=false (already recorded today). Never push the workspace.
  If handoff_git_required occurs, ask the user to initialize the GTD workspace
  themselves (default: git init ~/.gtd).

FRESH SESSION FOR AGENTS ($gtd fresh):
  gtd fresh <text> or --stdin saves in the current project and prints next steps.
  Only the host can create a session.
  1. Only on explicit request, perform the current project handoff above.
     Continue if saved, already recorded or no update was needed. Stop on errors.
  2. Open one independent session in the same project and working directory.
     Keep this session open. Never fork or copy chat history.
  3. Send only `$gtd` if the skill is installed. Otherwise send this prompt:
     Run `gtd resume --json`.
     Summarize decisions, reasons, open work and the next step without making changes.
  If the host cannot open a session, give the user the prompt to run manually."#
    );
}

fn ensure_workspace_initialized(root: &Path) -> Result<bool, String> {
    let existed = root.exists();
    fs::create_dir_all(root).map_err(|e| format!("failed to create {}: {e}", root.display()))?;

    let gitignore_path = root.join(".gitignore");
    if !gitignore_path.exists() {
        fs::write(
            &gitignore_path,
            ".DS_Store\n.tasks.lock\n.tasks.tmp.*\nattachments/\n",
        )
        .map_err(|e| format!("failed to write {}: {e}", gitignore_path.display()))?;
    }

    write_default_config_if_missing(root)?;

    let reg_path = registry_path(root);
    if !reg_path.exists() {
        save_registry(root, &[])?;
    }

    Ok(existed)
}

fn cmd_init(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let mut custom_name: Option<String> = None;
    let mut raw_dir: Option<String> = None;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--name" | "-n" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --name".to_string())?;
                validate_project_name(val)?;
                custom_name = Some(val.clone());
            }
            other if raw_dir.is_none() => raw_dir = Some(other.to_string()),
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
        let wt = git_ro::resolve_git_worktree(&dir)?;
        Some(wt.main_repo_root)
    };

    let ws_existed = ensure_workspace_initialized(&opts.root)?;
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
    if let Some(existing) = entries.iter().find(|e| e.path == main_repo_root) {
        if let Some(ref alias) = custom_name {
            if existing.name != *alias {
                return Err(format!(
                    "this repo is already registered as '{}'",
                    existing.name
                ));
            }
        }
        if opts.json {
            println!(
                "{}",
                JsonValue::obj(vec![
                    ("initialized", JsonValue::Bool(true)),
                    ("repo", JsonValue::Str(existing.name.clone())),
                    ("registered", JsonValue::Bool(false)),
                    ("already_registered", JsonValue::Bool(true)),
                    ("git_initialized", JsonValue::Bool(false)),
                ])
                .to_pretty_string()
            );
        } else {
            println!("Repo `{}` is already registered.", existing.name);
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
            "repo name '{name}' is already registered for another repo; pass --name <alias> (e.g. `gtd init --name <alias>`)"
        ));
    }

    entries.push(ProjectEntry {
        name: name.clone(),
        path: main_repo_root,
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
            if c == '/' || c == '\\' || c.is_whitespace() || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect::<String>()
        .replace("..", "-")
}

/// Resolves the Git repo/worktree containing `dir`, auto-registering the logical main repo if not yet listed.
fn ensure_project_for_dir(root: &Path, dir: &Path) -> Result<Option<ProjectEntry>, String> {
    project_for_dir(root, dir, true)
}

fn project_for_dir(
    root: &Path,
    dir: &Path,
    register: bool,
) -> Result<Option<ProjectEntry>, String> {
    let Some(wt) = detect_git_worktree(dir) else {
        return Ok(None);
    };
    if let Ok(gtd_root_canon) = root.canonicalize() {
        if wt.main_repo_root == gtd_root_canon || wt.worktree_root == gtd_root_canon {
            return Ok(None);
        }
    }

    let mut entries = load_registry(root)?;
    if let Some(existing) = entries.iter().find(|e| e.path == wt.main_repo_root) {
        return Ok(Some(existing.clone()));
    }

    let raw_name = wt
        .main_repo_root
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| {
            format!(
                "cannot derive project name from directory '{}'",
                wt.main_repo_root.display()
            )
        })?;
    let sanitized = sanitize_discovered_name(raw_name);
    validate_project_name(&sanitized)?;
    if entries.iter().any(|e| e.name == sanitized) {
        return Err(format!(
            "auto-register conflict: repo name '{sanitized}' is already registered; run `gtd init --name <alias>` to set a unique alias"
        ));
    }

    let entry = ProjectEntry {
        name: sanitized,
        path: wt.main_repo_root,
        tags: Vec::new(),
    };
    if !register {
        return Ok(Some(entry));
    }
    entries.push(entry.clone());
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    save_registry(root, &entries)?;
    Ok(Some(entry))
}

fn try_resolve_project_from_cwd(root: &Path) -> Result<Option<ProjectEntry>, String> {
    let cwd = env::current_dir().map_err(|e| format!("failed to get current directory: {e}"))?;
    ensure_project_for_dir(root, &cwd)
}

fn resolve_project_from_cwd(root: &Path) -> Result<ProjectEntry, String> {
    try_resolve_project_from_cwd(root)?.ok_or_else(|| {
        "not inside a target git repository; specify <project> explicitly".to_string()
    })
}

fn is_valid_git_target(path: &Path) -> bool {
    path.is_dir() && detect_git_toplevel(path).is_some()
}

fn cmd_repos(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    if !args.is_empty() {
        return Err(format!("unexpected argument '{}'", args[0]));
    }
    let entries = load_registry(&opts.root)?;
    let task_items = load_tasks(&opts.root)?;
    let task_counts = counts_by_project(&task_items);

    let mut rows = Vec::with_capacity(entries.len());
    for entry in entries {
        let valid = is_valid_git_target(&entry.path);
        let counts = task_counts.get(&entry.name).copied().unwrap_or_default();
        rows.push((entry, valid, counts));
    }

    if opts.json {
        let arr = JsonValue::Array(
            rows.iter()
                .map(|(entry, valid, counts)| {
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
                        ("open_tasks", JsonValue::Uint(counts.open as u64)),
                        ("claimed_tasks", JsonValue::Uint(counts.claimed as u64)),
                    ])
                })
                .collect(),
        );
        println!("{}", arr.to_pretty_string());
    } else if rows.is_empty() {
        println!("No repos registered. Run `gtd init` inside a repo.");
    } else {
        for (entry, valid, counts) in &rows {
            let tasks_part = if counts.open > 0 || counts.claimed > 0 {
                format!(", {} open, {} claimed", counts.open, counts.claimed)
            } else {
                String::new()
            };
            let status = if *valid { "valid" } else { "missing" };
            println!("- `{}` (`{status}`{tasks_part})", entry.name);
        }
    }
    Ok(())
}

fn cmd_prune(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let mut dry_run = false;
    for arg in args {
        match arg.as_str() {
            "--dry-run" => dry_run = true,
            other => return Err(format!("unexpected argument '{other}'")),
        }
    }

    let entries = load_registry(&opts.root)?;
    let mut kept = Vec::with_capacity(entries.len());
    let mut pruned = Vec::new();
    for entry in entries {
        if is_valid_git_target(&entry.path) {
            kept.push(entry);
        } else {
            pruned.push(entry);
        }
    }

    if !dry_run && !pruned.is_empty() {
        save_registry(&opts.root, &kept)?;
    }
    let pruned_attachments = prune_orphan_attachments(&opts.root, dry_run)?;

    if opts.json {
        println!(
            "{}",
            JsonValue::obj(vec![
                ("dry_run", JsonValue::Bool(dry_run)),
                (
                    "pruned_attachments",
                    JsonValue::Uint(pruned_attachments as u64),
                ),
                (
                    "pruned",
                    JsonValue::Array(
                        pruned
                            .iter()
                            .map(|e| {
                                JsonValue::obj(vec![("name", JsonValue::Str(e.name.clone()))])
                            })
                            .collect(),
                    ),
                ),
            ])
            .to_pretty_string()
        );
    } else if pruned.is_empty() && pruned_attachments == 0 {
        println!("All registered repos are valid; nothing to prune.");
    } else {
        let verb = if dry_run { "Would prune" } else { "Pruned" };
        if !pruned.is_empty() {
            println!("{verb} {} invalid repo(s):", pruned.len());
            for e in &pruned {
                println!("- `{}`", e.name);
            }
        }
        if pruned_attachments > 0 {
            println!("{verb} {pruned_attachments} orphaned attachment blob(s).");
        }
    }
    Ok(())
}

fn default_agent_owner() -> String {
    env::var("GTD_AGENT")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "agent".to_string())
}

fn detect_short_head(dir: &Path) -> Option<String> {
    let out = Command::new("git")
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let head = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if head.is_empty() {
        None
    } else {
        Some(head)
    }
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

fn cmd_add(
    opts: &GlobalOpts,
    cfg: &Config,
    args: &[String],
    mode: AccessMode,
) -> Result<(), String> {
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
            "-p" | "--project" => {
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
            "--stdin" | "--body-stdin" => {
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
                    return Err(
                        "'--thread' is disabled in worker mode (policy.restrict_non_tty)"
                            .to_string(),
                    );
                }
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --thread".to_string())?;
                thread = Some(val.clone());
            }
            other => title_parts.push(other.to_string()),
        }
        idx += 1;
    }

    if body.is_some() && body_stdin {
        return Err("cannot combine --body with --stdin".to_string());
    }
    if title_parts.is_empty() {
        return Err(
            "usage: gtd add [-p <repo>] <title...> [--body <text>|--stdin] [--attach <file>]... [--reply] [--reply-to <repo>]... (title max 256 chars)"
                .to_string(),
        );
    }

    let cwd = env::current_dir().map_err(|e| format!("failed to get current directory: {e}"))?;
    let cwd_entry = ensure_project_for_dir(&opts.root, &cwd)?;

    let project = if let Some(p) = explicit_project {
        p
    } else if let Some(entry) = &cwd_entry {
        entry.name.clone()
    } else {
        return Err(
            "not inside a target git repository; pass -p <project> (or -p global)".to_string(),
        );
    };

    let git_head = if cwd_entry.as_ref().map(|e| e.name.as_str()) == Some(project.as_str()) {
        detect_short_head(&cwd)
    } else {
        None
    };

    let mut reply_to = reply_to_explicit;
    if auto_reply {
        let Some(entry) = &cwd_entry else {
            return Err(
                "--reply requires running inside a Git repo (or pass --reply-to <project>)"
                    .to_string(),
            );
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
            "Added task `{}` (`@{}`){att_note}: {}",
            item.id, item.project, item.title
        );
    }
    Ok(())
}

fn cmd_forward(opts: &GlobalOpts, args: &[String], mode: AccessMode) -> Result<(), String> {
    let mut id: Option<String> = None;
    let mut targets: Vec<String> = Vec::new();
    let mut auto_reply = false;
    let mut extra_reply_to: Vec<String> = Vec::new();
    let mut new_title: Option<String> = None;
    let mut token: Option<String> = None;
    let mut force = false;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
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
            "--token" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --token".to_string())?;
                token = Some(val.clone());
            }
            "--force" => force = true,
            other if id.is_none() => id = Some(other.to_string()),
            other => {
                validate_project_name(other)?;
                targets.push(other.to_string());
            }
        }
        idx += 1;
    }

    if mode != AccessMode::Full && force {
        return Err(
            "'--force' is disabled in non-interactive mode (policy.restrict_non_tty)".to_string(),
        );
    }
    let Some(id) = id else {
        return Err(
            "usage: gtd forward <id> <repo>... [--reply] [--reply-to <repo>]... [--title <text>] [--token <tok>]"
                .to_string(),
        );
    };
    if targets.is_empty() {
        return Err(
            "usage: gtd forward <id> <repo>... [--reply] [--reply-to <repo>]... [--title <text>] [--token <tok>]"
                .to_string(),
        );
    }

    let cwd_entry = try_resolve_project_from_cwd(&opts.root)?;
    if auto_reply {
        let Some(entry) = &cwd_entry else {
            return Err(
                "--reply requires running inside a Git repo (or pass --reply-to <project>)"
                    .to_string(),
            );
        };
        extra_reply_to.push(entry.name.clone());
    }

    let scope_project = match mode {
        AccessMode::Worker => {
            let Some(entry) = &cwd_entry else {
                return Err(
                    "not inside a target git repository; workers can only forward current repo tasks"
                        .to_string(),
                );
            };
            Some(entry.name.clone())
        }
        AccessMode::AdminNonTty | AccessMode::Full => None,
    };

    let outcome = forward_task(
        &opts.root,
        ForwardTaskParams {
            id,
            targets,
            extra_reply_to,
            new_title,
            token,
            force,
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
            "Forwarded task `{}` (`@{}` -> `@{}`): {}",
            t.id, outcome.source_project, t.project, t.title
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

fn resolve_task_scope(
    opts: &GlobalOpts,
    mode: AccessMode,
    cmd_name: &str,
) -> Result<Option<String>, String> {
    if opts.all_projects {
        if mode != AccessMode::Full {
            return Err(format!(
                "'-A/--all-projects' is not allowed on '{cmd_name}' in non-interactive mode (admin can list titles via `tasks -A` only)"
            ));
        }
        return Ok(None);
    }
    let entry = try_resolve_project_from_cwd(&opts.root)?
        .ok_or_else(|| "not inside a target git repository; pass -A/--all-projects".to_string())?;
    Ok(Some(entry.name))
}

fn cmd_show(opts: &GlobalOpts, args: &[String], mode: AccessMode) -> Result<(), String> {
    if mode == AccessMode::AdminNonTty {
        return Err(
            "'show' is disabled in coordinator mode (admin inspects titles via 'tasks -A' and forwards via 'forward')"
                .to_string(),
        );
    }
    let mut id: Option<String> = None;
    let mut do_export = false;
    let mut export_dir: Option<PathBuf> = None;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--export" => {
                do_export = true;
                if let Some(next) = args.get(idx + 1) {
                    if !next.starts_with('-') {
                        export_dir = Some(PathBuf::from(next));
                        idx += 1;
                    }
                }
            }
            other if id.is_none() => id = Some(other.to_string()),
            other => return Err(format!("unexpected argument '{other}'")),
        }
        idx += 1;
    }
    let id = id.ok_or_else(|| "usage: gtd show <id> [--export [dir]]".to_string())?;
    let scope = resolve_task_scope(opts, mode, "show")?;
    let item = get_task(&opts.root, &id, scope.as_deref())?;

    let exported = if do_export {
        let dest =
            export_dir.unwrap_or_else(|| env::temp_dir().join(format!("gtd-export-{}", item.id)));
        export_task_attachments(&opts.root, &item, &dest)?
    } else {
        Vec::new()
    };

    let show_thread = mode != AccessMode::Worker;
    if opts.json {
        if do_export {
            let expired = item.is_claim_expired();
            let mut fields = vec![("id", JsonValue::Str(item.id.clone()))];
            if show_thread {
                fields.push((
                    "thread",
                    JsonValue::Str(item.effective_thread().to_string()),
                ));
            }
            fields.extend([
                ("status", JsonValue::Str(item.status.as_str().to_string())),
                ("date", JsonValue::Str(item.date.clone())),
                ("created_at", JsonValue::opt_str(item.created_at.as_deref())),
                ("updated_at", JsonValue::opt_str(item.updated_at.as_deref())),
                ("project", JsonValue::Str(item.project.clone())),
                ("owner", JsonValue::opt_str(item.owner.as_deref())),
                (
                    "claim_expires_at",
                    JsonValue::opt_str(item.claim_expires_at.as_deref()),
                ),
                ("claim_expired", JsonValue::Bool(expired)),
                ("title", JsonValue::Str(item.title.clone())),
                ("body", JsonValue::opt_str(item.body.as_deref())),
                ("result", JsonValue::opt_str(item.result.as_deref())),
                (
                    "attachments",
                    JsonValue::Array(item.attachments.iter().map(|a| a.to_json()).collect()),
                ),
                (
                    "result_attachments",
                    JsonValue::Array(
                        item.result_attachments
                            .iter()
                            .map(|a| a.to_json())
                            .collect(),
                    ),
                ),
                (
                    "exported_files",
                    JsonValue::Array(
                        exported
                            .iter()
                            .map(|p| JsonValue::Str(p.to_string_lossy().to_string()))
                            .collect(),
                    ),
                ),
            ]);
            println!("{}", JsonValue::obj(fields).to_pretty_string());
        } else {
            println!("{}", item.to_json(show_thread).to_pretty_string());
        }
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
    println!("Title: {}", item.title);
    if let Some(owner) = &item.owner {
        let ttl_note = if let Some(exp) = &item.claim_expires_at {
            if item.is_claim_expired() {
                format!(" (EXPIRED at `{exp}` — available to claim)")
            } else if let Some(exp_secs) = parse_rfc3339_utc(exp) {
                let rem = format_duration_short((exp_secs - now_unix_secs()).max(1));
                format!(" (expires in {rem} at `{exp}`)")
            } else {
                format!(" (expires at `{exp}`)")
            }
        } else {
            String::new()
        };
        println!("Owner: `{owner}`{ttl_note}");
    }
    if let Some(body) = &item.body {
        println!("\nBody:\n{body}");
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

fn enforce_restricted_repo_target(
    root: &Path,
    requested: Option<&str>,
    cmd_name: &str,
) -> Result<(), String> {
    let Some(req) = requested else {
        return Ok(());
    };
    if req == "." {
        return Ok(());
    }
    let cwd_repo = try_resolve_project_from_cwd(root)?.ok_or_else(|| {
        format!(
            "cannot access repo '{req}' via '{cmd_name}' outside its workspace; delegate via 'gtd add -p {req} ...' or transfer via 'gtd forward <id> {req}'"
        )
    })?;
    if cwd_repo.name != req {
        return Err(format!(
            "cannot access repo '{req}' via '{cmd_name}' from '@{}'; delegate via 'gtd add -p {req} ...' or transfer via 'gtd forward <id> {req}'",
            cwd_repo.name
        ));
    }
    Ok(())
}

fn cmd_tasks(opts: &GlobalOpts, args: &[String], mode: AccessMode) -> Result<(), String> {
    let restricted = mode == AccessMode::Worker;
    let show_thread = mode != AccessMode::Worker;
    let mut filter_proj: Option<String> = None;
    let mut filter_thread: Option<String> = None;
    let mut open_only = false;
    let mut limit: Option<usize> = None;
    let mut offset: usize = 0;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--open" => open_only = true,
            "--thread" => {
                if restricted {
                    return Err(
                        "'--thread' is disabled in worker mode (policy.restrict_non_tty)"
                            .to_string(),
                    );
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
            other if filter_proj.is_none() => filter_proj = Some(other.to_string()),
            other => return Err(format!("unexpected argument '{other}'")),
        }
        idx += 1;
    }

    if filter_proj.is_some() && opts.all_projects {
        return Err("cannot combine <project> with -A/--all-projects".to_string());
    }
    if restricted {
        enforce_restricted_repo_target(&opts.root, filter_proj.as_deref(), "tasks")?;
    }

    if filter_proj.as_deref() == Some(".") {
        filter_proj = Some(resolve_project_from_cwd(&opts.root)?.name);
    } else if filter_proj.is_none() && !opts.all_projects {
        let entry = try_resolve_project_from_cwd(&opts.root)?.ok_or_else(|| {
            "not inside a target git repository; pass <project> or -A/--all-projects".to_string()
        })?;
        filter_proj = Some(entry.name);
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
            if let Some(th) = &filter_thread {
                if !it.effective_thread().eq_ignore_ascii_case(th) {
                    return false;
                }
            }
            if open_only {
                it.is_available_to_claim()
            } else {
                opts.all || !it.status.is_closed()
            }
        })
        .collect();

    let total = filtered.len();
    let page: Vec<_> = filtered
        .into_iter()
        .skip(offset)
        .take(limit.unwrap_or(usize::MAX))
        .collect();

    if opts.json {
        let arr = JsonValue::Array(
            page.iter()
                .map(|i| i.to_summary_json(show_thread))
                .collect(),
        );
        println!("{}", arr.to_pretty_string());
    } else if page.is_empty() {
        if total > 0 {
            println!("No tasks in this page (total {total}, offset {offset}).");
        } else if let Some(p) = &filter_proj {
            println!("No tasks found for `@{p}`.");
        } else {
            println!("No tasks found.");
        }
    } else {
        for it in &page {
            let mark = it.status.checkbox();
            let owner = if it.status == TaskStatus::Claimed {
                let who = it.owner.as_deref().unwrap_or("agent");
                if it.is_claim_expired() {
                    format!(" [claimed:{who}, expired]")
                } else if let Some(exp) = it.claim_expires_at.as_deref() {
                    if let Some(exp_secs) = parse_rfc3339_utc(exp) {
                        let rem = format_duration_short((exp_secs - now_unix_secs()).max(1));
                        format!(" [claimed:{who}, {rem} left]")
                    } else {
                        format!(" [claimed:{who}]")
                    }
                } else {
                    format!(" [claimed:{who}]")
                }
            } else {
                String::new()
            };
            let mut extras = Vec::new();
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
                let lim_hint = limit.map(|l| format!(" --limit {l}")).unwrap_or_default();
                println!(
                    "_Showing {start}-{end} of {total} task(s) (next: --offset {end}{lim_hint})._"
                );
            } else {
                println!("_Showing {start}-{end} of {total} task(s)._");
            }
        }
    }
    Ok(())
}

fn cmd_claim(opts: &GlobalOpts, args: &[String], mode: AccessMode) -> Result<(), String> {
    if mode == AccessMode::AdminNonTty {
        return Err(
            "'claim' is disabled in coordinator mode (admin forwards tasks via 'forward')"
                .to_string(),
        );
    }
    let id = args.first().ok_or_else(|| {
        "usage: gtd claim <id> [--ttl <dur>] [--token <tok>] [--by <label>] [--force|--release]"
            .to_string()
    })?;
    let mut owner = default_agent_owner();
    let mut ttl_secs: Option<i64> = None;
    let mut token: Option<String> = None;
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
            "--ttl" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --ttl".to_string())?;
                let secs = parse_duration_secs(val)?;
                if secs < 60 {
                    return Err("minimum --ttl is 1m (60s)".to_string());
                }
                ttl_secs = Some(secs);
            }
            "--token" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --token".to_string())?;
                token = Some(val.clone());
            }
            "--force" => force = true,
            "--release" => release = true,
            other => return Err(format!("unexpected argument '{other}'")),
        }
        idx += 1;
    }

    if mode == AccessMode::Worker && force {
        return Err(
            "'--force' is disabled in non-interactive mode (policy.restrict_non_tty)".to_string(),
        );
    }
    if release && ttl_secs.is_some() {
        return Err("cannot combine --release with --ttl".to_string());
    }
    if token.is_some() && force && !release {
        return Err("cannot combine --token with --force".to_string());
    }

    let scope = resolve_task_scope(opts, mode, "claim")?;

    let show_thread = mode != AccessMode::Worker;
    if release {
        let released = release_task(&opts.root, id, token.as_deref(), force, scope.as_deref())?;
        if opts.json {
            println!("{}", released.to_json(show_thread).to_pretty_string());
        } else {
            println!(
                "Released task `{}` (`@{}`) back to open: {}",
                released.id, released.project, released.title
            );
        }
    } else {
        let effective_ttl = ttl_secs.unwrap_or(DEFAULT_CLAIM_TTL_SECS);
        let outcome = claim_task(
            &opts.root,
            id,
            &owner,
            force,
            Some(effective_ttl),
            token.as_deref(),
            scope.as_deref(),
        )?;
        let claimed = &outcome.task;
        if opts.json {
            let expired = claimed.is_claim_expired();
            println!(
                "{}",
                JsonValue::obj(vec![
                    ("id", JsonValue::Str(claimed.id.clone())),
                    (
                        "status",
                        JsonValue::Str(claimed.status.as_str().to_string()),
                    ),
                    ("date", JsonValue::Str(claimed.date.clone())),
                    (
                        "created_at",
                        JsonValue::opt_str(claimed.created_at.as_deref()),
                    ),
                    (
                        "updated_at",
                        JsonValue::opt_str(claimed.updated_at.as_deref()),
                    ),
                    ("project", JsonValue::Str(claimed.project.clone())),
                    ("owner", JsonValue::opt_str(claimed.owner.as_deref())),
                    (
                        "claim_expires_at",
                        JsonValue::opt_str(claimed.claim_expires_at.as_deref()),
                    ),
                    ("claim_expired", JsonValue::Bool(expired)),
                    ("claim_token", JsonValue::Str(outcome.claim_token.clone())),
                    ("renewed", JsonValue::Bool(outcome.renewed)),
                    ("title", JsonValue::Str(claimed.title.clone())),
                    ("body", JsonValue::opt_str(claimed.body.as_deref())),
                    ("result", JsonValue::opt_str(claimed.result.as_deref())),
                ])
                .to_pretty_string()
            );
        } else {
            let ttl_note = match claimed.claim_expires_at.as_deref() {
                Some(exp) => {
                    format!(
                        ", TTL {}, expires at `{exp}`",
                        format_duration_short(effective_ttl)
                    )
                }
                None => String::new(),
            };
            let tok = &outcome.claim_token;
            if outcome.renewed {
                println!(
                    "Renewed claim on task `{}` (`@{}`) (new token `{tok}`{ttl_note}): {}",
                    claimed.id, claimed.project, claimed.title
                );
            } else if let Some(prev) = &outcome.took_over_expired_from {
                println!(
                    "Took over expired claim on task `{}` (`@{}`) from `{prev}` (token `{tok}`{ttl_note}): {}",
                    claimed.id, claimed.project, claimed.title
                );
            } else {
                println!(
                    "Claimed task `{}` (`@{}`) (token `{tok}`{ttl_note}): {}",
                    claimed.id, claimed.project, claimed.title
                );
            }
        }
    }
    Ok(())
}

fn cmd_close(
    opts: &GlobalOpts,
    cfg: &Config,
    args: &[String],
    mode: AccessMode,
) -> Result<(), String> {
    if mode == AccessMode::AdminNonTty {
        return Err(
            "'close' is disabled in coordinator mode (admin forwards tasks via 'forward'; final replies are closed by a human)"
                .to_string(),
        );
    }
    let mut id: Option<String> = None;
    let mut resolution = CloseResolution::Done;
    let mut resolution_set = false;
    let mut result: Option<String> = None;
    let mut result_stdin = false;
    let mut token: Option<String> = None;
    let mut attach_paths: Vec<PathBuf> = Vec::new();
    let mut force = false;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--done" => {
                if resolution_set {
                    return Err(
                        "cannot combine multiple close status flags (--done, --reject, --blocked)"
                            .to_string(),
                    );
                }
                resolution = CloseResolution::Done;
                resolution_set = true;
            }
            "--reject" | "--rejected" => {
                if resolution_set {
                    return Err(
                        "cannot combine multiple close status flags (--done, --reject, --blocked)"
                            .to_string(),
                    );
                }
                resolution = CloseResolution::Rejected;
                resolution_set = true;
            }
            "--blocked" | "--block" => {
                if resolution_set {
                    return Err(
                        "cannot combine multiple close status flags (--done, --reject, --blocked)"
                            .to_string(),
                    );
                }
                resolution = CloseResolution::Blocked;
                resolution_set = true;
            }
            "--result" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --result".to_string())?;
                result = Some(val.clone());
            }
            "--stdin" | "--result-stdin" => {
                result_stdin = true;
            }
            "--attach" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --attach".to_string())?;
                attach_paths.push(PathBuf::from(val));
            }
            "--token" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --token".to_string())?;
                token = Some(val.clone());
            }
            "--force" => force = true,
            other if id.is_none() => id = Some(other.to_string()),
            other => return Err(format!("unexpected argument '{other}'")),
        }
        idx += 1;
    }
    if mode == AccessMode::Worker && force {
        return Err(
            "'--force' is disabled in non-interactive mode (policy.restrict_non_tty)".to_string(),
        );
    }
    if result.is_some() && result_stdin {
        return Err("cannot combine --result with --stdin".to_string());
    }
    let id = id.ok_or_else(|| {
        "usage: gtd close <id> [--reject|--blocked] [--token <tok>] [--force] [--result <text>|--stdin] [--attach <file>]..."
            .to_string()
    })?;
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

    let scope = resolve_task_scope(opts, mode, "close")?;
    let outcome = close_task(
        &opts.root,
        &id,
        resolution,
        result,
        result_attachments,
        token.as_deref(),
        force,
        scope.as_deref(),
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

fn find_project(root: &Path, name: &str) -> Result<ProjectEntry, String> {
    let entries = load_registry(root)?;
    entries
        .into_iter()
        .find(|e| e.name == name)
        .ok_or_else(|| format!("project '{name}' is not registered"))
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    #[test]
    fn test_end_to_end_tasks() {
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
        let custom_cfg =
            "# custom\n[runtime]\nmax_attachment_bytes = 3000\n\n[policy]\nrestrict_non_tty = false\n";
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

        // 2b. Auto-discovery & auto-registration from a repo subdirectory (never registers gtd_root)
        let auto_entry = ensure_project_for_dir(&gtd_root, &auto_sub)
            .unwrap()
            .unwrap();
        assert_eq!(auto_entry.name, "auto_discovered_repo");
        assert!(find_project(&gtd_root, "auto_discovered_repo").is_ok());
        assert!(ensure_project_for_dir(&gtd_root, &gtd_root)
            .unwrap()
            .is_none());

        // 7. Flat task coordination: add, tasks, claim, --release, --force, done
        run(vec![
            "--root".into(),
            root_str.clone(),
            "add".into(),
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
            "add".into(),
            "-p".into(),
            "sample_repo".into(),
            "write".into(),
            "docs".into(),
        ])
        .unwrap();

        let created = load_tasks(&gtd_root).unwrap();
        let tid1 = created[0].id.clone();
        assert_eq!(tid1.len(), 6);

        run(vec![
            "--root".into(),
            root_str.clone(),
            "-A".into(),
            "show".into(),
            tid1.clone(),
            "--json".into(),
        ])
        .unwrap();

        // Minimum TTL < 1m is rejected
        assert!(run(vec![
            "--root".into(),
            root_str.clone(),
            "-A".into(),
            "claim".into(),
            tid1.clone(),
            "--ttl".into(),
            "10s".into(),
        ])
        .is_err());

        run(vec![
            "--root".into(),
            root_str.clone(),
            "-A".into(),
            "claim".into(),
            tid1.clone(),
            "--by".into(),
            "codex".into(),
        ])
        .unwrap();
        let tok1 = get_task(&gtd_root, &tid1, None)
            .unwrap()
            .claim_token
            .unwrap();
        assert!(run(vec![
            "--root".into(),
            root_str.clone(),
            "-A".into(),
            "claim".into(),
            tid1.clone(),
            "--by".into(),
            "claude".into(),
        ])
        .is_err());
        // Renew with token rotates to a new token
        run(vec![
            "--root".into(),
            root_str.clone(),
            "-A".into(),
            "claim".into(),
            tid1.clone(),
            "--token".into(),
            tok1.clone(),
            "--ttl".into(),
            "30m".into(),
        ])
        .unwrap();
        let tok2 = get_task(&gtd_root, &tid1, None)
            .unwrap()
            .claim_token
            .unwrap();
        assert_ne!(tok1, tok2);
        // Release requires current token
        assert!(run(vec![
            "--root".into(),
            root_str.clone(),
            "-A".into(),
            "claim".into(),
            tid1.clone(),
            "--release".into(),
        ])
        .is_err());
        run(vec![
            "--root".into(),
            root_str.clone(),
            "-A".into(),
            "claim".into(),
            tid1.clone(),
            "--release".into(),
            "--token".into(),
            tok2,
        ])
        .unwrap();
        run(vec![
            "--root".into(),
            root_str.clone(),
            "-A".into(),
            "claim".into(),
            tid1.clone(),
            "--by".into(),
            "claude".into(),
        ])
        .unwrap();
        let tok3 = get_task(&gtd_root, &tid1, None)
            .unwrap()
            .claim_token
            .unwrap();
        // Close requires current token when actively claimed
        assert!(run(vec![
            "--root".into(),
            root_str.clone(),
            "-A".into(),
            "close".into(),
            tid1.clone(),
            "--result".into(),
            "feature shipped".into(),
        ])
        .is_err());
        run(vec![
            "--root".into(),
            root_str.clone(),
            "-A".into(),
            "close".into(),
            tid1.clone(),
            "--token".into(),
            tok3,
            "--result".into(),
            "feature shipped".into(),
        ])
        .unwrap();
        let all_tasks = load_tasks(&gtd_root).unwrap();
        assert_eq!(all_tasks[0].status, TaskStatus::Done);
        assert_eq!(all_tasks[0].result.as_deref(), Some("feature shipped"));
        assert_eq!(all_tasks[1].status, TaskStatus::Open);
        assert_eq!(all_tasks.len(), 3);
        assert_eq!(all_tasks[2].project, "sub_repo");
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

        // 8. Repo listing & pruning: `repos`, `prune`
        run(vec![
            "--root".into(),
            root_str.clone(),
            "repos".into(),
            "--json".into(),
        ])
        .unwrap();

        // prune removes invalid entries after target path disappears
        fs::remove_dir_all(&auto_repo_dir).unwrap();
        run(vec![
            "--root".into(),
            root_str.clone(),
            "prune".into(),
            "--dry-run".into(),
        ])
        .unwrap();
        assert!(find_project(&gtd_root, "auto_discovered_repo").is_ok());
        run(vec!["--root".into(), root_str.clone(), "prune".into()]).unwrap();
        assert!(find_project(&gtd_root, "auto_discovered_repo").is_err());

        assert!(validate_project_name("\u{6d4b}\u{8bd5}-app").is_ok());
        assert!(validate_project_name("../escape").is_err());
        assert!(validate_project_name("a/b").is_err());

        // 9. Policy: restrict_non_tty / require_human_env allows repos but blocks -A, prune, --force, and cross-repo task reads
        fs::write(
            &cfg_file,
            "[policy]\nrequire_human_env = true\nadmin_repos = [\"hq\"]\n",
        )
        .unwrap();
        if env::var("GTD_HUMAN").ok().as_deref() != Some("1") {
            assert!(run(vec!["--root".into(), root_str.clone(), "repos".into()]).is_ok());
            assert!(run(vec!["--root".into(), root_str.clone(), "prune".into()]).is_err());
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
                "close".into(),
                tid1.clone(),
                "--force".into(),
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

        let _ = fs::remove_dir_all(&base);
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

        let main_target = ensure_project_for_dir(&gtd_root, &main_repo)
            .unwrap()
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
        let wt_target = ensure_project_for_dir(&gtd_root, &wt_repo)
            .unwrap()
            .unwrap();
        assert_eq!(wt_target.name, "my_app");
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
        let sub_target = ensure_project_for_dir(&gtd_root, &sub_dir)
            .unwrap()
            .unwrap();
        assert_eq!(sub_target.name, "my_app");
        assert_eq!(load_registry(&gtd_root).unwrap().len(), 1);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_admin_transparent_proxy_policy() {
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
                project: "hq".into(),
                title: "route auth refresh to owner".into(),
                thread: None,
                git_head: None,
                reply_to: vec!["svc_a".into()],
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
        let cfg = Config::default();

        // AdminNonTty cannot open, claim, or close even its own repo's tasks
        assert!(cmd_show(&opts, &[t.id.clone()], AccessMode::AdminNonTty).is_err());
        assert!(cmd_claim(&opts, &[t.id.clone()], AccessMode::AdminNonTty).is_err());
        assert!(cmd_close(&opts, &cfg, &[t.id.clone()], AccessMode::AdminNonTty).is_err());
        // AdminNonTty can filter global board by --thread, while Worker cannot
        let admin_all_opts = GlobalOpts {
            root: gtd_root.clone(),
            json: true,
            all: true,
            all_projects: true,
        };
        cmd_tasks(
            &admin_all_opts,
            &["--thread".into(), t.id.clone()],
            AccessMode::AdminNonTty,
        )
        .unwrap();
        assert!(cmd_tasks(
            &opts,
            &["--thread".into(), t.id.clone()],
            AccessMode::Worker,
        )
        .is_err());

        // AdminNonTty can transparently forward without opening body, preserving reply_to=[svc_a]
        cmd_forward(
            &opts,
            &[t.id.clone(), "svc_b".into()],
            AccessMode::AdminNonTty,
        )
        .unwrap();
        let moved = get_task(&gtd_root, &t.id, Some("svc_b")).unwrap();
        assert_eq!(moved.body.as_deref(), Some("confidential payload"));
        assert_eq!(moved.reply_to, vec!["svc_a".to_string()]);

        // AdminNonTty can also re-route an unclaimed task already in svc_b to svc_a
        cmd_forward(
            &opts,
            &[t.id.clone(), "svc_a".into()],
            AccessMode::AdminNonTty,
        )
        .unwrap();
        let rerouted = get_task(&gtd_root, &t.id, Some("svc_a")).unwrap();
        assert_eq!(rerouted.body.as_deref(), Some("confidential payload"));
        assert!(rerouted.reply_to.is_empty());
        assert!(rerouted.created_at.is_some());
        assert!(rerouted.updated_at.is_some());

        // Verify machine-readable error code classification
        assert_eq!(
            classify_error_code("task 'abc123' is already claimed by 'codex'"),
            "claim_conflict"
        );
        assert_eq!(
            classify_error_code("invalid or stale claim token for task 'abc123'"),
            "invalid_token"
        );
        assert_eq!(
            classify_error_code("task 'abc123' is already blocked"),
            "already_closed"
        );
        assert_eq!(
            classify_error_code("cannot access repo 'b' via 'tasks' from '@a'"),
            "policy_denied"
        );
        assert_eq!(classify_error_code("task 'abc123' not found"), "not_found");

        let _ = fs::remove_dir_all(&base);
    }
}
