use crate::AccessMode;

const RESUME_OPTIONS: &str = r#"RESUME OPTIONS:
  --limit N            Read the last N handoff entries across days (positive integer).
  --since YYYY-MM-DD   Include handoff entries on or after this date.
  Together, --limit caps the total within the selected date range.
  With neither option, read the latest five entries. Bare gtd means gtd resume.
  --handoffs-only skips tasks, including for cross-project comparisons.
  Git-backed projects record a read-only code anchor (HEAD, branch, dirty);
  resume reports commits and changed files since that anchor (or unknown if missing)."#;

struct Command {
    usage: &'static str,
    summary: &'static str,
    details: &'static str,
    example: &'static str,
}

fn commands(mode: AccessMode) -> Vec<Command> {
    let worker = mode == AccessMode::Worker;
    let mut list = Vec::new();
    let mut add = |usage, summary, details, example| {
        list.push(Command {
            usage,
            summary,
            details,
            example,
        });
    };
    add(
        "install-skill codex [--force]",
        "Install the bundled Codex skill.",
        "Use --force to replace differing skill files.",
        "install-skill codex",
    );
    add(
        "resume [-p <repo>] [--limit N] [--since YYYY-MM-DD] [--handoffs-only]",
        "Read recent handoffs and outstanding tasks (default command).",
        RESUME_OPTIONS,
        "resume --handoffs-only --limit 5",
    );
    add(
        "fresh <text>|--stdin",
        "Save a current-project handoff and print manual session steps.",
        "Supply one quoted entry or read it from stdin. Only the host opens a session.",
        "fresh \"Use the existing parser to keep the build dependency-free.\"",
    );
    add("handoff [-p <repo>] <text>|--stdin", "Append a daily handoff.",
        "Use -p for a registered alias. Compare recent entries first. Same-day duplicates are skipped.\nGit-backed workspaces commit the daily file automatically.",
        "handoff \"Keep ordered steps together so agents can work independently.\"");
    add(
        "init [--dir] [--name <alias>] [dir]",
        "Register a Git project or an exact directory.",
        "Defaults to the current directory and discovers the logical Git root.\nUse --dir to register the exact existing directory, even without Git. Symlinks resolve to their targets.\nUse --name to resolve an alias conflict.",
        "init --dir --name notes ./notes",
    );
    add(
        "repos",
        "List registered repos and active task counts.",
        "Use the registered alias with -p.",
        "repos --json",
    );
    if !worker {
        add(
            "prune [--dry-run]",
            "Remove missing repos, unused attachments and orphan progress logs.",
            "Preview changes with --dry-run before removing anything.",
            "prune --dry-run",
        );
    }
    let add_usage = if worker {
        "add [-p <repo>] <title...> [--body <text>|--stdin] [--attach <file>]... [--reply] [--reply-to <r>]..."
    } else {
        "add [-p <repo>] <title...> [--body <text>|--stdin] [--attach <file>]... [--reply] [--reply-to <r>]... [--thread <id>]"
    };
    add(add_usage, "Create one open task.",
        "  <title...>       Up to 256 characters. Keep ordered steps in one task.\n  -p, --project    Target a registered alias or global. Defaults to the current repo.\n  --body <text>    Supply details inline, or use --stdin for multiline input.\n  --attach <file>  Attach a file. Repeat for more files.\n  --reply          Request a reply task in the current repo on close.\n  --reply-to <r>   Request a reply in a named repo. Repeat for more recipients.",
        "add \"Simplify the guard\" --body \"Cover the edge case first, then remove the redundant check.\"");
    add("forward <id> <repo>... [--reply] [--reply-to <r>]... [--title <text>]",
        "Forward a task to one or more repositories.",
        "Preserve the body, attachments and reply recipients. Add the current repo with --reply\nor named recipients with --reply-to. Use --title to replace the forwarded title.",
        "forward a3f9c2 client --reply");
    add(if worker { "tasks [--all|--open] [--limit <n>] [--offset <n>]" } else {
        "tasks [repo|.] [-A] [--all|--open] [--thread <id>] [--limit <n>] [--offset <n>]"
    }, "List task titles and metadata for the current repo by default.",
        "Includes open and in-progress tasks. Use --open for open only or --all to include closed tasks.\nSkip --offset entries and return up to --limit entries.",
        "tasks --open --limit 10 --json");
    if mode != AccessMode::AdminNonTty {
        add(
            "show <id> [--export [dir]]",
            "Show task details, progress and results.",
            "Use --export to copy attachments to disk. Optionally specify a destination.",
            "show a3f9c2",
        );
        add("progress <id> [note...|--stdin] [--by <label>] [--release]",
            "Append progress and mark an open task in progress.",
            "Use a positional note or --stdin. Label the author with --by.\nUse --release to reopen the task and keep its history.",
            "progress a3f9c2 \"Added regression coverage\"");
        add("close <id> [--done|--reject|--blocked] [--result <text>|--stdin] [--attach <file>]...",
            "Close a task and send any requested replies.",
            "Defaults to done. Choose one status. Rejected and blocked also close the task.\nUse --result or --stdin for the outcome. Repeat --attach for additional files.",
            "close a3f9c2 --result \"Removed redundant check and verified edge case.\"");
    }
    list
}

pub(super) fn print_help(mode: AccessMode, topic: Option<&str>) -> Result<(), String> {
    let list = commands(mode);
    if let Some(name) = topic {
        let cmd = list
            .iter()
            .find(|c| c.usage.split_whitespace().next() == Some(name))
            .ok_or_else(|| format!("unknown or unavailable command '{name}'. Run `gtd --help`."))?;
        println!(
            "{}\n\nUSAGE:\n  gtd {}\n\n{}",
            cmd.summary, cmd.usage, cmd.details
        );
        if mode != AccessMode::Worker {
            match name {
                "add" => println!("  --thread <id>    Associate the task with an existing communication thread."),
                "tasks" => println!("Use a repo alias or . for the current repo, -A/--all-projects for all repos, and --thread to filter by thread."),
                _ => {}
            }
        }
        println!(
            "\nEXAMPLE:\n  gtd {}\n\nUse --json for machine-readable command output.",
            cmd.example
        );
        return Ok(());
    }
    let label = if mode == AccessMode::AdminNonTty {
        " (Coordinator Mode)"
    } else {
        ""
    };
    println!("gtd {} — Local-first repo & task CLI{label}\nShare work, not context.\n\nUSAGE:\n  gtd [--json] <command> [args]\n  gtd help <command>  or  gtd <command> --help\n\nCOMMANDS:", env!("CARGO_PKG_VERSION"));
    for cmd in list {
        println!("  {}\n      {}", cmd.usage, cmd.summary);
    }
    println!("\nGLOBAL FLAGS:\n  --json    Machine-readable output\n  --all     Include closed tasks in listings\n  -h, --help    Show help\n  -V, --version Show version");
    if mode != AccessMode::Worker {
        println!("  -A, --all-projects    List tasks across registered repos");
    }
    if mode == AccessMode::Full {
        println!("  --root <dir>          Override workspace directory");
    }
    if mode == AccessMode::AdminNonTty {
        println!("\nCOORDINATOR WORKFLOW:\n  Inspect metadata with `gtd repos --json` and `gtd tasks -A --json`.\n  Forward without opening contents using `gtd forward <id> <repo>... [--reply]`.\n  Trace chains with `gtd tasks -A --all --thread <id>` and dispatch with `gtd add -p <repo> <title> --reply`.");
    } else {
        println!("\nAGENT WORKFLOW:\n  1. List work with `gtd tasks --json` in the current project.\n  2. Inspect a task with `gtd show <id>`.\n  3. Log progress with `gtd progress <id> [note|--stdin]`.\n  4. Finish with `gtd close <id> [--reject|--blocked] [--result <text>|--stdin]`.\n  Target repos are strictly read-only during inspection (`--no-optional-locks`).");
    }
    println!(
        r#"
{RESUME_OPTIONS}

SESSION HANDOFF FOR AGENTS (no skill or task required):
  When the user requests a handoff, use the current repo by default.
  For a named repo, add -p <repo> to BOTH commands. Never fall back on error.
  1. Read recent entries with `gtd resume --handoffs-only --limit 5 --json`. Stop if the read fails.
  2. Compare this session with those entries. Skip writing if nothing material changed.
     Body-hash dedup only prevents identical retries; semantic dedup is your job.
     Record ONLY decisions, reasons, evidence (relative paths/symbols/commits), and corrections.
     Put follow-up actions and remaining work into tasks with `gtd add` instead of handoff.
     Do NOT record facts git already knows (push status, commit lists, test counts, branch/HEAD).
     Keep entries concise (<= 2KB soft limit; larger entries warn on stderr).
     Omit secrets, raw transcripts and bulk logs.
  3. Send the summary as literal text to `gtd handoff --stdin --json`.
     If the GTD workspace is a Git repo, GTD auto-commits the entry; otherwise it appends
     atomically without Git. Report appended=true (saved) or appended=false (already recorded today).
     Never initialize or push the workspace Git repo.

FRESH SESSION FOR AGENTS ($gtd fresh):
  gtd fresh <text> or --stdin saves in the current project and prints next steps.
  Only the host can create a session.
  1. Only on explicit request, perform the current project handoff above.
     Continue if saved, already recorded or no update was needed. Stop on errors.
  2. Open one independent session in the same project and working directory.
     Keep this session open. Never fork or copy chat history.
  3. Send only `$gtd` if the skill is installed. Otherwise send this prompt:
     Run `gtd resume --json`.
     Summarize decisions, reasons, anchor drift and open tasks without making changes.
  If the host cannot open a session, give the user the prompt to run manually."#
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_respects_access_modes() {
        for mode in [
            AccessMode::Worker,
            AccessMode::AdminNonTty,
            AccessMode::Full,
        ] {
            let list = commands(mode);
            let has = |name| {
                list.iter()
                    .any(|c| c.usage.split_whitespace().next() == Some(name))
            };
            assert_eq!(has("prune"), mode != AccessMode::Worker);
            for name in ["show", "close", "progress"] {
                assert_eq!(has(name), mode != AccessMode::AdminNonTty);
            }
            for cmd in list {
                if cmd.usage.starts_with("add ") || cmd.usage.starts_with("tasks ") {
                    assert_eq!(cmd.usage.contains("--thread"), mode != AccessMode::Worker);
                }
                if cmd.usage.starts_with("resume ") {
                    assert!(cmd.usage.contains("--handoffs-only"));
                }
            }
        }
    }
}
