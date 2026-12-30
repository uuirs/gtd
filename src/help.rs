use crate::AccessMode;

struct Command {
    usage: &'static str,
    summary: &'static str,
    details: &'static str,
}

impl Command {
    fn name(&self) -> &str {
        self.usage.split_whitespace().next().unwrap()
    }
}

fn commands(mode: AccessMode) -> Vec<Command> {
    let worker = mode == AccessMode::Worker;
    let mut list = Vec::new();
    let mut add = |usage, summary, details| {
        list.push(Command {
            usage,
            summary,
            details,
        });
    };
    add(
        "init [--dir] [--name <alias>] [dir]",
        "Register a project.",
        "Defaults to the current Git project. --dir registers the exact directory, resolving symlinks.\n--name sets the project alias.\n\n  gtd init --dir --name notes ./notes",
    );
    add("repos", "List projects and active task counts.", "");
    if !worker {
        add(
            "remove <project> [--with-tasks]",
            "Unregister a project. Keep its directory.",
            "By default the project must have no tasks or return or reply routes.\n--with-tasks deletes its tasks, logs, unshared attachments and return or reply routes.",
        );
    }
    add(
        if worker {
            "ask [-p <project>] <title...> [options]"
        } else {
            "ask [-p <project>] <title...> [options] [--thread <id>]"
        },
        "Request work or ask for clarification.",
        "gtd ask --back <id> <question...>\nOnly cross-project requests accept --back. For a response, start a new request with gtd ask.\nHand off local work with gtd update <id> --release.\nAsk the direct requester for clarification or a decision. This closes the current task as blocked and sends the question, original request and input attachments only to that requester.\n\nTitle limit: 256 characters. Targets and reply recipients must be registered.\n  -p <project>              Destination (default: current project)\n  --body <text> | --stdin   Task details\n  --attach <file>           Attach a file (repeatable)\n  --reply                   Request a reply here from another project\n  --reply-to <project>      Request a reply elsewhere (repeatable)\n\n  gtd ask -p api \"Fix login timeout\" --reply",
    );
    add(
        "forward <id> <project>... [--no-inherit-reply] [--reply] [--reply-to <project>]... [--title <text>]",
        "Forward a task to registered projects.",
        "Creates fresh tasks and keeps the original. Copies details and attachments.\nUse --no-inherit-reply to clear inherited recipients before adding new ones. --title changes the forwarded title.\nRequest replies here with --reply or in a registered project with --reply-to.\n\n  gtd forward a3f9c2 client --reply",
    );
    add(
        if worker {
            "tasks [--sent] [--open|--all] [--limit <n>] [--offset <n>]"
        } else {
            "tasks [project|.|-A|--sent] [--open|--all] [--thread <id>] [--limit <n>] [--offset <n>]"
        },
        "List active tasks (default). Use --sent for outgoing requests.",
        "--sent lists requests sent directly from this project by ask or forward. Only destination, ID, title, creation time and status are shown. Use --sent on its own or with status and pagination flags.\nActive includes open and in-progress tasks. --open excludes work in progress.\n--all includes closed tasks. --offset skips entries before --limit applies.",
    );
    add(
        "show <id> [--export [dir]]",
        "Show details, progress, Git changes and results.",
        "--export copies attachments to disk.",
    );
    add(
            "update <id> [note...|--stdin] [--by <label>] [--start|--release]",
            "Append a note, start work or hand it off.",
            "A plain update requires a nonempty note. --by optionally labels the author.\n--start moves open work to in progress and sets the owner. --release returns it to open and clears the owner.\nIf already in that state, show the previous update time and append only a supplied note.\n\n  gtd update a3f9c2 --start\n  gtd update a3f9c2 \"Reproduced the timeout.\"\n\n  gtd update a3f9c2 --release \"Test added. Fix the timeout next.\"",
        );
    add(
            "close <id> [--reject|--blocked] [--result <text>|--stdin] [--attach <file>]...",
            "Close a task and send requested replies.",
            "Defaults to done. Rejected and blocked are also final. Closing twice fails. Repeat --attach for more files.\n\n  gtd close a3f9c2 --result \"Verified the timeout fix.\"",
        );
    list
}

pub(super) fn print_help(mode: AccessMode, topic: Option<&str>) -> Result<(), String> {
    let list = commands(mode);
    if let Some(name) = topic {
        let cmd = list
            .iter()
            .find(|c| c.name() == name)
            .ok_or_else(|| format!("unknown or unavailable command '{name}'. Run `gtd --help`."))?;
        println!("gtd {}\n\n{}", cmd.usage, cmd.summary);
        if !cmd.details.is_empty() {
            println!("{}", cmd.details);
        }
        if name == "remove" && mode == AccessMode::AdminNonTty {
            println!("Coordinators can use --with-tasks only for their current project.");
        }
        if name == "forward" && mode == AccessMode::AdminNonTty {
            println!("Forward external tasks blind to other projects only.");
        }
        if name == "tasks" && mode != AccessMode::Worker {
            println!(
                "Use . for this project, -A for all projects, or --thread to filter by thread."
            );
        }
        return Ok(());
    }
    let label = if mode == AccessMode::AdminNonTty {
        " (Coordinator Mode)"
    } else {
        ""
    };
    println!("gtd {} — Share work, not context.{label}\n\ngtd [--json] [command] [args]    gtd <command> --help | gtd help <command>\n\nCOMMANDS:", env!("CARGO_PKG_VERSION"));
    for cmd in list {
        println!("  {:10} {}", cmd.name(), cmd.summary);
    }
    println!("\nGLOBAL FLAGS:\n  --json  Machine-readable output    -h, --help    -V, --version");
    match mode {
        AccessMode::Worker => {}
        AccessMode::AdminNonTty => {
            println!("  -A, --all-projects   List summaries only. Details and updates stay local.")
        }
        AccessMode::Full => println!("  -A, --all-projects   Use all projects"),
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
            assert_eq!(has("remove"), mode != AccessMode::Worker);
            for name in ["show", "close", "update"] {
                assert!(has(name));
            }
            for cmd in list {
                if cmd.usage.starts_with("ask ") || cmd.usage.starts_with("tasks ") {
                    assert_eq!(cmd.usage.contains("--thread"), mode != AccessMode::Worker);
                }
            }
        }
    }
}
