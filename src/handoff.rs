use crate::{
    atomic_write,
    git_ro::{
        capture_anchor, eval_anchor, format_anchor_desc, AnchorSince, CodeAnchor, GIT_ENV_CLEAR,
    },
    hash::Sha256,
    json::JsonValue,
    read_stdin_text, resolve_project_from_cwd, validate_project_name, GlobalOpts,
};
use std::{
    fs::{self, OpenOptions},
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Command,
};

const MARK: &str = "<!-- gtd-handoff ";
const SOFT_LIMIT_BYTES: usize = 2048;

enum WorkspaceMode {
    Git(PathBuf),
    Plain,
}

struct RenderedEntry {
    date: String,
    time: String,
    body: String,
    anchor: Option<CodeAnchor>,
    since: Option<AnchorSince>,
}

impl RenderedEntry {
    fn to_json(&self) -> JsonValue {
        JsonValue::obj(vec![
            ("date", JsonValue::Str(self.date.clone())),
            ("time", JsonValue::Str(self.time.clone())),
            ("body", JsonValue::Str(self.body.clone())),
            (
                "anchor",
                self.anchor
                    .as_ref()
                    .map(CodeAnchor::to_json)
                    .unwrap_or(JsonValue::Null),
            ),
            (
                "since",
                self.since
                    .as_ref()
                    .map(AnchorSince::to_json)
                    .unwrap_or(JsonValue::Null),
            ),
        ])
    }
}

struct AppendOutcome {
    appended: bool,
    committed: bool,
}

fn git_workspace(root: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    // Never let the caller's repository or index redirect a workspace commit.
    for key in GIT_ENV_CLEAR {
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

fn format_marker(hash_hex: &str, anchor: Option<&CodeAnchor>) -> String {
    let mut s = format!("{MARK}{hash_hex}");
    if let Some(a) = anchor {
        s.push_str(&a.format_attrs());
    }
    s.push_str(" -->");
    s
}

fn parse_marker_meta(meta_line: &str) -> Option<CodeAnchor> {
    let inner = meta_line.trim().strip_suffix("-->")?.trim();
    let mut tokens = inner.split_ascii_whitespace();
    let _hash = tokens.next()?;
    CodeAnchor::parse_attrs(tokens)
}

fn format_anchor_line(anchor: &CodeAnchor, since: &AnchorSince) -> String {
    format!("> anchor: {}", format_anchor_desc(anchor, since))
}

fn detect_workspace_mode(root: &Path) -> Result<WorkspaceMode, String> {
    let has_dot_git = match root.join(".git").try_exists() {
        Ok(b) => b,
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Err(e) => return Err(crate::git_ro::path_error(e).to_string()),
    };
    if !has_dot_git {
        return Ok(WorkspaceMode::Plain);
    }
    let top = git_workspace(root, &["rev-parse", "--show-toplevel"])?;
    if Path::new(&top)
        .canonicalize()
        .map_err(crate::git_ro::path_error)?
        != root.canonicalize().map_err(crate::git_ro::path_error)?
    {
        return Ok(WorkspaceMode::Plain);
    }
    Ok(WorkspaceMode::Git(PathBuf::from(git_workspace(
        root,
        &["rev-parse", "--absolute-git-dir"],
    )?)))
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

fn is_valid_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    if !b
        .iter()
        .enumerate()
        .all(|(i, &c)| i == 4 || i == 7 || c.is_ascii_digit())
    {
        return false;
    }
    let month: u8 = s[5..7].parse().unwrap_or(0);
    let day: u8 = s[8..10].parse().unwrap_or(0);
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

fn check_path(path: &Path, dir: bool) -> Result<(), String> {
    match path.symlink_metadata() {
        Ok(m) if (dir && m.is_dir()) || (!dir && m.is_file()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        _ => Err("unsafe or inaccessible handoff path".into()),
    }
}

fn append(
    root: &Path,
    ws: &WorkspaceMode,
    repo: &str,
    text: &str,
    anchor: Option<&CodeAnchor>,
) -> Result<AppendOutcome, String> {
    let now = local_time()?;
    let day = &now[..10];
    let rel = format!("handoffs/{repo}/{day}.md");
    let path = root.join(&rel);
    check_path(&path, false)?;
    if matches!(ws, WorkspaceMode::Git(_))
        && !git_workspace(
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
    let hash_hex = hash.finalize_hex();
    let hash_prefix = format!("{MARK}{hash_hex}");
    if content.lines().any(|line| {
        line.strip_prefix(&hash_prefix)
            .is_some_and(|rest| rest == " -->" || rest.starts_with(' '))
    }) {
        return Ok(AppendOutcome {
            appended: false,
            committed: false,
        });
    }
    let marker = format_marker(&hash_hex, anchor);
    content.push_str(&format!("\n{marker}\n## {}\n\n{text}\n", &now[11..]));
    atomic_write(&path, &content)?;
    if matches!(ws, WorkspaceMode::Plain) {
        return Ok(AppendOutcome {
            appended: true,
            committed: false,
        });
    }
    // Only a new path needs an index entry for commit --only.
    let commit = || -> Result<(), String> {
        if old.is_none() {
            git_workspace(root, &["add", "--intent-to-add", "--", &rel])?;
        }
        git_workspace(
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
            git_workspace(root, &["rm", "--cached", "--ignore-unmatch", "--", &rel])?;
            fs::remove_file(&path).map_err(|e| format!("cannot roll back handoff: {e}"))?;
        }
        return Err(err);
    }
    Ok(AppendOutcome {
        appended: true,
        committed: true,
    })
}

fn read(
    dir: &Path,
    since: Option<&str>,
    limit: Option<usize>,
    target_repo_dir: Option<&Path>,
) -> Result<(Vec<String>, Vec<RenderedEntry>), String> {
    let entries = match fs::read_dir(dir) {
        Ok(it) => it,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok((vec![], vec![])),
        Err(e) => return Err(format!("cannot list handoffs: {e}")),
    };
    let mut paths = Vec::new();
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        let name = path.file_name().unwrap().to_string_lossy();
        if name.len() == 13 && name.ends_with(".md") && is_valid_date(&name[..10]) {
            if let Some(s) = since {
                if &name[..10] < s {
                    continue;
                }
            }
            paths.push((name[..10].to_string(), path));
        }
    }
    paths.sort_by(|a, b| a.0.cmp(&b.0));

    let mut pages_rev = Vec::new();
    let mut flat_rev: Vec<Vec<RenderedEntry>> = Vec::new();
    let mut left = limit.unwrap_or(usize::MAX);

    for (date, path) in paths.iter().rev() {
        check_path(path, false)?;
        let s = fs::read_to_string(path).map_err(|e| format!("cannot read handoff: {e}"))?;
        let mut parts = s.split(MARK);
        let mut page = parts.next().unwrap().trim_end().to_owned();
        let raw_items: Vec<(Option<CodeAnchor>, &str)> = parts
            .map(|part| {
                part.split_once('\n')
                    .map(|(meta, body)| (parse_marker_meta(meta), body.trim_end()))
                    .ok_or("invalid handoff entry")
            })
            .collect::<Result<_, _>>()?;
        let recent = &raw_items[raw_items.len().saturating_sub(left)..];
        if recent.is_empty() {
            continue;
        }
        let mut day_entries = Vec::with_capacity(recent.len());
        for (anchor, raw_item) in recent {
            let (header_line, time, body) = if let Some(rest) = raw_item.strip_prefix("## ") {
                let (h, b) = raw_item.split_once('\n').unwrap_or((raw_item, ""));
                let t = rest.split_once('\n').map(|(l, _)| l).unwrap_or(rest).trim();
                (Some(h), t.to_string(), b.trim_start_matches('\n').to_string())
            } else {
                (None, String::new(), raw_item.to_string())
            };
            let since_info = anchor.as_ref().map(|a| eval_anchor(target_repo_dir, a));
            page.push_str("\n\n");
            match (header_line, anchor.as_ref(), since_info.as_ref()) {
                (Some(h), Some(a), Some(si)) => {
                    page.push_str(h);
                    page.push('\n');
                    page.push_str(&format_anchor_line(a, si));
                    if !body.is_empty() {
                        page.push_str("\n\n");
                        page.push_str(&body);
                    }
                }
                _ => page.push_str(raw_item),
            }
            day_entries.push(RenderedEntry {
                date: date.clone(),
                time,
                body,
                anchor: anchor.clone(),
                since: since_info,
            });
        }
        pages_rev.push(page);
        flat_rev.push(day_entries);
        left -= recent.len();
        if left == 0 {
            break;
        }
    }

    pages_rev.reverse();
    flat_rev.reverse();
    let flat = flat_rev.into_iter().flatten().collect();
    Ok((pages_rev, flat))
}

pub fn run(opts: &GlobalOpts, cmd: &str, args: &[String], restricted: bool) -> Result<(), String> {
    if opts.all || opts.all_projects {
        return Err("invalid scope: handoff requires a single repo".into());
    }
    let resume = cmd == "resume";
    let fresh = cmd == "fresh";
    let mut only = false;
    let mut project = None;
    let mut since = None;
    let mut limit = None;
    let mut stdin = false;
    let mut message = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--handoffs-only" if resume => only = true,
            "-p" if !fresh && project.is_none() => {
                let name = args
                    .next()
                    .filter(|s| !s.starts_with('-'))
                    .ok_or("expected repo after -p")?;
                validate_project_name(name)?;
                project = Some(crate::find_project(&opts.root, name)?);
            }
            "--stdin" if !resume && !stdin => stdin = true,
            "--limit" if resume => {
                let n = args
                    .next()
                    .and_then(|v| v.parse::<usize>().ok())
                    .filter(|&n| n > 0)
                    .ok_or_else(|| "invalid --limit: expected a positive integer".to_string())?;
                limit = Some(n);
            }
            "--since" if resume => {
                let val = args
                    .next()
                    .filter(|v| is_valid_date(v))
                    .ok_or_else(|| "invalid --since: expected YYYY-MM-DD".to_string())?;
                since = Some(val.to_string());
            }
            s if !resume && !s.starts_with('-') && message.is_none() => {
                message = Some(s.to_string())
            }
            _ => return Err(format!("unexpected argument '{arg}'")),
        }
    }
    if stdin && message.is_some() {
        return Err("cannot combine handoff read and write options or multiple inputs".into());
    }
    let writing = stdin || message.is_some();
    if !resume && !writing {
        return Err(format!("usage: gtd {cmd} <text>|--stdin"));
    }
    if resume && since.is_none() && limit.is_none() {
        limit = Some(5);
    }
    let ws_mode = detect_workspace_mode(&opts.root)?;
    if stdin {
        message = Some(read_stdin_text()?);
    }
    let body = message.as_deref().map(|s| s.trim_end_matches(['\n', '\r']));
    if body.is_some_and(|s| s.trim().is_empty() || s.contains(MARK) || s.contains('\0')) {
        return Err("invalid handoff: empty text, NUL or reserved entry marker".into());
    }
    if let Some(text) = body {
        if text.len() > SOFT_LIMIT_BYTES {
            eprintln!(
                "warning: handoff body is {} bytes (recommended <= {} bytes); keep entries concise and move action items to `gtd add`",
                text.len(),
                SOFT_LIMIT_BYTES
            );
        }
    }
    let _lock = lock_workspace(&opts.root, &ws_mode, writing)?;
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let current = || crate::project_for_dir(&opts.root, &cwd, false);
    let (repo, target_repo_dir): (String, Option<PathBuf>) = match project {
        Some(entry) => {
            let cur = current()?;
            let same_as_cwd = cur.as_ref().is_some_and(|p| p.name == entry.name);
            if resume && !only && restricted && !same_as_cwd {
                return Err(
                    "cannot read tasks outside current repo; use resume --handoffs-only".into(),
                );
            }
            let dir = if same_as_cwd {
                Some(cwd.clone())
            } else if entry.path.is_dir() {
                Some(entry.path)
            } else {
                None
            };
            (entry.name, dir)
        }
        None if !writing => {
            let entry = current()?
                .ok_or("not inside a target git repository; specify -p <repo>")?;
            (entry.name, Some(cwd.clone()))
        }
        None => {
            let entry = resolve_project_from_cwd(&opts.root)?;
            (entry.name, Some(cwd.clone()))
        }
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
        let anchor = target_repo_dir.as_deref().and_then(capture_anchor);
        let outcome = append(&opts.root, &ws_mode, &repo, text, anchor.as_ref())?;
        fields.push(("appended", JsonValue::Bool(outcome.appended)));
        fields.push(("committed", JsonValue::Bool(outcome.committed)));
        if let Some(a) = anchor {
            fields.push(("anchor", a.to_json()));
        }
        if !opts.json {
            println!(
                "{}",
                if outcome.appended {
                    if outcome.committed {
                        "Handoff committed."
                    } else {
                        "Handoff saved."
                    }
                } else {
                    "Already recorded today."
                }
            );
        }
        if fresh {
            let next = "Open a new independent session in this same directory and run gtd resume (or enter $gtd in Codex). Keep this session open.";
            if !opts.json {
                println!("{next}");
            }
            fields.push(("next", JsonValue::Str(next.into())));
        }
    } else {
        let (pages, entries) = read(&dir, since.as_deref(), limit, target_repo_dir.as_deref())?;
        if !opts.json {
            if !pages.is_empty() {
                println!("{}", pages.join("\n\n"));
            }
        }
        fields.push((
            "days",
            JsonValue::Array(pages.into_iter().map(JsonValue::Str).collect()),
        ));
        fields.push((
            "entries",
            JsonValue::Array(entries.iter().map(RenderedEntry::to_json).collect()),
        ));
        if resume && !only {
            let tasks: Vec<_> = crate::load_tasks(&opts.root)?
                .into_iter()
                .filter(|t| t.project == repo && !t.status.is_closed())
                .collect();
            let now = crate::time::now_unix_secs();
            let mut task_jsons = Vec::with_capacity(tasks.len());
            if !opts.json {
                println!("Outstanding tasks ({})", tasks.len());
            }
            for t in &tasks {
                let progress = crate::task::load_progress(&opts.root, &t.id)?;
                if !opts.json {
                    let age_suffix = if t.status == crate::task::TaskStatus::InProgress {
                        progress
                            .iter()
                            .rev()
                            .find(|e| e.event == crate::task::ProgressEvent::Progress)
                            .and_then(|e| crate::time::parse_rfc3339_utc(&e.at))
                            .or_else(|| {
                                t.updated_at
                                    .as_deref()
                                    .and_then(crate::time::parse_rfc3339_utc)
                            })
                            .map(|ts| {
                                let elapsed = (now - ts).max(1);
                                format!(
                                    " (updated {} ago)",
                                    crate::time::format_duration_short(elapsed)
                                )
                            })
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    println!("{} {} {}{}", t.status.checkbox(), t.id, t.title, age_suffix);
                    if t.status == crate::task::TaskStatus::InProgress {
                        if let Some(last) = progress.last() {
                            if let Some(ref a) = last.anchor {
                                let since_info = eval_anchor(target_repo_dir.as_deref(), a);
                                println!("    anchor: {}", format_anchor_desc(a, &since_info));
                            }
                            if let Some(ref note) = last.note {
                                let first_line = note.lines().next().unwrap_or("");
                                if !first_line.is_empty() {
                                    println!("    progress: {first_line}");
                                }
                            }
                        }
                    }
                }
                let mut summary = t.to_summary_json(!restricted);
                if !progress.is_empty() {
                    let progress_json: Vec<JsonValue> = progress
                        .iter()
                        .map(|e| {
                            let s = e
                                .anchor
                                .as_ref()
                                .map(|a| eval_anchor(target_repo_dir.as_deref(), a));
                            e.to_json(s.as_ref())
                        })
                        .collect();
                    if let JsonValue::Object(ref mut pairs) = summary {
                        pairs.push(("progress".to_string(), JsonValue::Array(progress_json)));
                    }
                }
                task_jsons.push(summary);
            }
            fields.push(("tasks", JsonValue::Array(task_jsons)));
        }
    }
    if opts.json {
        println!("{}", JsonValue::obj(fields).to_pretty_string());
    }
    Ok(())
}

fn lock_workspace(
    root: &Path,
    ws: &WorkspaceMode,
    writing: bool,
) -> Result<Option<fs::File>, String> {
    // Serialize GTD writers across all projects sharing this workspace.
    let path = match ws {
        WorkspaceMode::Git(git_dir) => git_dir.join("gtd-handoff.lock"),
        WorkspaceMode::Plain => root.join(".handoff.lock"),
    };
    if writing {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("cannot create workspace dir: {e}"))?;
        }
    }
    let lock = match OpenOptions::new()
        .read(true)
        .write(writing)
        .create(writing)
        .truncate(false)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if !writing && e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot open handoff lock: {e}")),
    };
    let start = std::time::Instant::now();
    loop {
        match if writing {
            lock.try_lock()
        } else {
            lock.try_lock_shared()
        } {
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
    Ok(Some(lock))
}
