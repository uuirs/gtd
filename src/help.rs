use crate::AccessMode;

struct Command {
    usage: &'static str,
    summary: &'static str,
    details: &'static str,
    example: &'static str,
}

impl Command {
    fn name(&self) -> &str {
        self.usage.split_whitespace().next().unwrap()
    }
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
        "  <title...>       Up to 256 characters. Keep ordered steps in one task.\n  -p <repo>        Target a registered alias or global. Defaults to the current repo.\n  --body <text>    Supply details inline, or use --stdin for multiline input.\n  --attach <file>  Attach a file. Repeat for more files.\n  --reply          Request a reply task in the current repo on close.\n  --reply-to <r>   Request a reply in a named repo. Repeat for more recipients.",
        "add \"Simplify the guard\" --body \"Cover the edge case first, then remove the redundant check.\"");
    add("forward <id> <repo>... [--reply] [--reply-to <r>]... [--title <text>]",
        "Forward a task to one or more repositories.",
        "Preserve the body, attachments and reply recipients. Add the current repo with --reply\nor named recipients with --reply-to. Use --title to replace the forwarded title.",
        "forward a3f9c2 client --reply");
    add(if worker { "tasks [--all|--open] [--limit <n>] [--offset <n>]" } else {
        "tasks [repo|.] [-A] [--all|--open] [--thread <id>] [--limit <n>] [--offset <n>]"
    }, "List active tasks (default).",
        "Includes open and in-progress tasks. Use --open for open only or --all to include closed tasks.\nSkip --offset entries and return up to --limit entries.",
        "tasks --open --limit 10 --json");
    if mode != AccessMode::AdminNonTty {
        add(
            "show <id> [--export [dir]]",
            "Show task details, progress and results.",
            "Read progress and Git changes since each checkpoint. Use --export to copy attachments to disk.",
            "show a3f9c2",
        );
        add("progress <id> [note...|--stdin] [--by <label>] [--release]",
            "Append progress and mark an open task in progress.",
            "Use a positional note or --stdin. Label the author with --by.\nUse --release on an in-progress task to return it to the open list. Record what changed and the next step.",
            "progress a3f9c2 --release \"Edge case covered. Remove the redundant check next.\"");
        add("close <id> [--reject|--blocked] [--result <text>|--stdin] [--attach <file>]...",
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
            .find(|c| c.name() == name)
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
    println!("gtd {} — Share work, not context.{label}\n\nUsage: gtd [--json] [command] [args]\n       gtd <command> --help  or  gtd help <command>\n\nCOMMANDS:", env!("CARGO_PKG_VERSION"));
    for cmd in list {
        println!("  {:10} {}", cmd.name(), cmd.summary);
    }
    println!("\nGLOBAL FLAGS:\n  --json   Machine-readable output    -h, --help    -V, --version");
    if mode != AccessMode::Worker {
        println!("  -A, --all-projects   Use all projects");
    }
    if mode == AccessMode::Full {
        println!("  --root <dir>         Override the workspace directory");
    }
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
            let has = |name| list.iter().any(|c| c.name() == name);
            assert_eq!(has("prune"), mode != AccessMode::Worker);
            for name in ["show", "close", "progress"] {
                assert_eq!(has(name), mode != AccessMode::AdminNonTty);
            }
            for cmd in list {
                if cmd.usage.starts_with("add ") || cmd.usage.starts_with("tasks ") {
                    assert_eq!(cmd.usage.contains("--thread"), mode != AccessMode::Worker);
                }
            }
        }
    }
}
