use crate::{
    atomic_write, hash::Sha256, json::JsonValue, read_stdin_text, resolve_project_from_cwd,
    validate_project_name, GlobalOpts,
};
use std::{
    fs::{self, OpenOptions},
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Command,
};

const MARK: &str = "<!-- gtd-handoff ";
pub(crate) const SETUP: &str = "Handoff requires a Git repository rooted at the GTD workspace. Initialize it yourself with `git init ~/.gtd` (use your workspace directory instead for --root or GTD_ROOT).";

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    // Never let the caller's repository or index redirect a workspace commit.
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_PREFIX",
        "GIT_NAMESPACE",
    ] {
        cmd.env_remove(key);
    }
    let out = cmd
        .current_dir(root)
        .args(["--no-optional-locks", "--literal-pathspecs"])
        .args(args)
        .output()
        .map_err(|_| crate::git_ro::UNAVAILABLE.to_string())?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let detail = if stderr.trim().is_empty() {
            "check workspace Git configuration and hooks"
        } else {
            stderr.trim()
        };
        return Err(format!("workspace git {} failed: {detail}", args[0]));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
}

fn workspace(root: &Path) -> Result<PathBuf, String> {
    if !root
        .join(".git")
        .try_exists()
        .map_err(crate::git_ro::path_error)?
    {
        return Err(SETUP.into());
    }
    let top = git(root, &["rev-parse", "--show-toplevel"])?;
    if Path::new(&top)
        .canonicalize()
        .map_err(crate::git_ro::path_error)?
        != root.canonicalize().map_err(crate::git_ro::path_error)?
    {
        return Err(SETUP.into());
    }
    Ok(PathBuf::from(git(
        root,
        &["rev-parse", "--absolute-git-dir"],
    )?))
}

fn local_time() -> Result<String, String> {
    let out = Command::new("date")
        .arg("+%Y-%m-%d %H:%M:%S %z")
        .output()
        .map_err(|e| format!("cannot read local date: {e}"))?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if !out.status.success() || !s.is_ascii() || s.len() != 25 {
        return Err("invalid local date".into());
    }
    Ok(s)
}

fn check_path(path: &Path, dir: bool) -> Result<(), String> {
    match path.symlink_metadata() {
        Ok(m) if (dir && m.is_dir()) || (!dir && m.is_file()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        _ => Err("unsafe or inaccessible handoff path".into()),
    }
}

fn append(root: &Path, repo: &str, text: &str) -> Result<bool, String> {
    let now = local_time()?;
    let day = &now[..10];
    let rel = format!("handoffs/{repo}/{day}.md");
    let path = root.join(&rel);
    check_path(&path, false)?;
    if !git(
        root,
        &[
            "status",
            "--porcelain",
            "--untracked-files=all",
            "--ignored",
            "--",
            &rel,
        ],
    )?
    .is_empty()
    {
        return Err("handoff file has pending changes or is ignored. Resolve it in the GTD workspace before appending.".into());
    }
    let old = match fs::read_to_string(&path) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(format!("cannot read handoff: {e}")),
    };
    let mut content = old.clone().unwrap_or_else(|| format!("# {day}\n"));
    let mut hash = Sha256::new();
    hash.update(text.as_bytes());
    let marker = format!("{MARK}{} -->", hash.finalize_hex());
    if content.lines().any(|line| line == marker) {
        return Ok(false);
    }
    content.push_str(&format!("\n{marker}\n## {}\n\n{text}\n", &now[11..]));
    atomic_write(&path, &content)?;
    // Only a new path needs an index entry for commit --only.
    let commit = || -> Result<(), String> {
        if old.is_none() {
            git(root, &["add", "--intent-to-add", "--", &rel])?;
        }
        git(
            root,
            &[
                "commit",
                "--only",
                "-m",
                &format!("handoff({repo}): {now}"),
                "--",
                &rel,
            ],
        )?;
        Ok(())
    };
    if let Err(err) = commit() {
        if fs::read_to_string(&path).ok().as_ref() != Some(&content) {
            return Err(format!(
                "{err}. Handoff changed externally; inspect the workspace before retrying."
            ));
        }
        if let Some(previous) = old {
            atomic_write(&path, &previous)?;
        } else {
            git(root, &["rm", "--cached", "--ignore-unmatch", "--", &rel])?;
            fs::remove_file(&path).map_err(|e| format!("cannot roll back handoff: {e}"))?;
        }
        return Err(err);
    }
    Ok(true)
}

fn read(dir: &Path, days: Option<usize>, limit: Option<usize>) -> Result<Vec<String>, String> {
    let entries = match fs::read_dir(dir) {
        Ok(it) => it,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(format!("cannot list handoffs: {e}")),
    };
    let mut paths = Vec::new();
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        let name = path.file_name().unwrap().to_string_lossy();
        if name.len() == 13
            && name.ends_with(".md")
            && name.bytes().take(10).enumerate().all(|(i, b)| {
                if i == 4 || i == 7 {
                    b == b'-'
                } else {
                    b.is_ascii_digit()
                }
            })
        {
            paths.push(path);
        }
    }
    paths.sort();
    let mut result = Vec::new();
    let mut left = limit.unwrap_or(usize::MAX);
    for path in
        paths
            .iter()
            .rev()
            .take(days.unwrap_or(if limit.is_some() { usize::MAX } else { 1 }))
    {
        check_path(path, false)?;
        let s = fs::read_to_string(path).map_err(|e| format!("cannot read handoff: {e}"))?;
        let mut parts = s.split(MARK);
        let mut page = parts.next().unwrap().trim_end().to_owned();
        let items: Vec<_> = parts
            .map(|part| {
                part.split_once('\n')
                    .map(|(_, body)| body.trim_end())
                    .ok_or("invalid handoff entry")
            })
            .collect::<Result<_, _>>()?;
        let recent = &items[items.len().saturating_sub(left)..];
        for item in recent {
            page.push_str("\n\n");
            page.push_str(item);
        }
        result.push(page);
        left -= recent.len();
        if left == 0 {
            break;
        }
    }
    result.reverse();
    Ok(result)
}

pub fn run(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    if opts.all || opts.all_projects {
        return Err("invalid scope: handoff requires a single repo".into());
    }
    let mut project = None;
    let mut days = None;
    let mut limit = None;
    let mut stdin = false;
    let mut message = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-p" if project.is_none() => {
                let name = args
                    .next()
                    .filter(|s| !s.starts_with('-'))
                    .ok_or("expected repo after -p")?;
                validate_project_name(name)?;
                project = Some(crate::find_project(&opts.root, name)?.name);
            }
            "--stdin" if !stdin => stdin = true,
            "--days" | "--limit" => {
                let n = args
                    .next()
                    .and_then(|v| v.parse::<usize>().ok())
                    .filter(|&n| n > 0)
                    .ok_or_else(|| format!("invalid {arg}: expected a positive integer"))?;
                if arg == "--days" {
                    days = Some(n);
                } else {
                    limit = Some(n);
                }
            }
            s if !s.starts_with('-') && message.is_none() => message = Some(s.to_string()),
            _ => return Err(format!("unexpected argument '{arg}'")),
        }
    }
    if stdin && message.is_some()
        || (stdin || message.is_some()) && (days.is_some() || limit.is_some())
    {
        return Err("cannot combine handoff read and write options or multiple inputs".into());
    }
    let git_dir = workspace(&opts.root)?;
    if stdin {
        message = Some(read_stdin_text()?);
    }
    let body = message.as_deref().map(|s| s.trim_end_matches(['\n', '\r']));
    if body.is_some_and(|s| s.trim().is_empty() || s.contains(MARK) || s.contains('\0')) {
        return Err("invalid handoff: empty text, NUL or reserved entry marker".into());
    }
    // Serialize GTD writers across all projects sharing this Git index.
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(git_dir.join("gtd-handoff.lock"))
        .map_err(|e| format!("cannot open handoff lock: {e}"))?;
    let start = std::time::Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed().as_secs() < 10 => {
                std::thread::sleep(std::time::Duration::from_millis(30))
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err("timed out waiting for handoff lock".into())
            }
            Err(e) => return Err(format!("cannot lock handoff: {e}")),
        }
    }
    let repo = match project {
        Some(name) => name,
        None => resolve_project_from_cwd(&opts.root)?.name,
    };
    validate_project_name(&repo)?;
    if repo.eq_ignore_ascii_case(".git") {
        return Err("invalid handoff repo alias".into());
    }
    let parent = opts.root.join("handoffs");
    let dir = parent.join(&repo);
    check_path(&parent, true)?;
    check_path(&dir, true)?;
    let mut fields = vec![("repo", JsonValue::Str(repo.clone()))];
    if let Some(text) = body {
        let added = append(&opts.root, &repo, text)?;
        fields.push(("appended", JsonValue::Bool(added)));
        if !opts.json {
            println!(
                "{}",
                if added {
                    "Handoff committed."
                } else {
                    "Already recorded today."
                }
            );
        }
    } else {
        let pages = read(&dir, days, limit)?;
        if !opts.json {
            println!("{}", pages.join("\n\n"));
        }
        fields.push((
            "days",
            JsonValue::Array(pages.into_iter().map(JsonValue::Str).collect()),
        ));
    }
    if opts.json {
        println!("{}", JsonValue::obj(fields).to_pretty_string());
    }
    Ok(())
}
