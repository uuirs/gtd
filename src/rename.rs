//! Publish task, policy and registry changes as a single recoverable rename.
//! Keep complete replacement files in a durable journal until every write succeeds.
use crate::{atomic_write, config, registry, task};
use std::fs::{self, File};
use std::path::Path;

const PENDING: &str = "rename.pending";

// Ordinary commands can run together, including their usual TaskLock sections.
// The exclusive directory lock also covers recovery before access mode detection.
// Unlike a create-new lockfile, the OS releases this lock on process death.
pub fn enter(root: &Path, exclusive: bool) -> Result<Option<File>, String> {
    let dir = match File::open(root) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("failed to open workspace: {e}")),
    };
    if !exclusive {
        dir.lock_shared()
            .map_err(|e| format!("cannot lock workspace: {e}"))?;
        if !root.join(PENDING).try_exists().map_err(|e| e.to_string())? {
            return Ok(Some(dir));
        }
        dir.unlock().map_err(|e| e.to_string())?;
    }
    dir.lock()
        .map_err(|e| format!("cannot lock workspace exclusively: {e}"))?;
    // Another process may already have recovered it while we waited.
    recover(root)?;
    Ok(Some(dir))
}

pub fn apply(root: &Path, old: &str, new: &str) -> Result<(), String> {
    registry::validate_project_name(new)?;
    if new.starts_with('-') {
        return Err("project alias cannot start with '-'".into());
    }
    let mut entries = registry::load_registry(root)?;
    if old != new && entries.iter().any(|entry| entry.name == new) {
        return Err(format!("project '{new}' is already registered"));
    }
    registry::check_previous_name(&entries, old)?;
    let entry = entries
        .iter_mut()
        .find(|e| e.name == old)
        .ok_or_else(|| format!("project '{old}' is not registered"))?;
    if old == new {
        return Ok(());
    }
    entry.previous_names.retain(|name| name != new);
    entry
        .previous_names
        .push(std::mem::replace(&mut entry.name, new.to_owned()));
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    registry::validate_registry(&entries)?;
    let registry = registry::serialize_projects_toml(&entries);
    let tasks = task::renamed_index(root, old, new)?.unwrap_or_default();
    let config = config::renamed_admin(root, old, new)?.unwrap_or_default();

    // Length framing keeps arbitrary Markdown and TOML out of the control fields.
    // An empty section means that file needs no changes.
    let journal = format!(
        "gtd-rename-v1 {} {} {}\n{tasks}{config}{registry}",
        tasks.len(),
        config.len(),
        registry.len()
    );
    atomic_write(&root.join(PENDING), &journal)?;
    sync_workspace(root)?;
    commit(root, &journal)
}

fn sync_workspace(root: &Path) -> Result<(), String> {
    File::open(root)
        .and_then(|f| f.sync_all())
        .map_err(|e| format!("cannot sync workspace: {e}"))
}

fn recover(root: &Path) -> Result<(), String> {
    match fs::read_to_string(root.join(PENDING)) {
        Ok(journal) => commit(root, &journal),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot read pending rename: {e}")),
    }
}

fn commit(root: &Path, journal: &str) -> Result<(), String> {
    const INVALID: &str = "invalid rename.pending; workspace left unchanged";
    let (header, data) = journal.split_once('\n').ok_or(INVALID)?;
    let mut fields = header
        .strip_prefix("gtd-rename-v1 ")
        .ok_or(INVALID)?
        .split_whitespace();
    let mut size = || {
        fields
            .next()
            .and_then(|v| v.parse::<usize>().ok())
            .ok_or(INVALID)
    };
    let (tasks, rest) = data.split_at_checked(size()?).ok_or(INVALID)?;
    let (config, registry) = rest.split_at_checked(size()?).ok_or(INVALID)?;
    if registry.is_empty() || registry.len() != size()? || fields.next().is_some() {
        return Err(INVALID.into());
    }
    let entries = registry::parse_projects_toml(registry)?;
    if entries.is_empty() {
        return Err(INVALID.into());
    }
    let projects = registry::ProjectIndex::from_entries(entries);
    if !tasks.is_empty() && task::parse_index(tasks, &projects)?.is_empty() {
        return Err(INVALID.into());
    }
    if !config.is_empty() {
        config::parse_config_toml(config)?;
    }
    if !tasks.is_empty() {
        atomic_write(&task::tasks_path(root), tasks)?;
    }
    if !config.is_empty() {
        atomic_write(&config::config_path(root), config)?;
    }
    atomic_write(&registry::registry_path(root), registry)?;
    sync_workspace(root)?;
    fs::remove_file(root.join(PENDING)).map_err(|e| format!("cannot finish rename: {e}"))?;
    sync_workspace(root)
}
