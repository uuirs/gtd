use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectEntry {
    pub previous_names: Vec<String>,
    pub name: String,
    pub path: PathBuf,
    pub explicit_dir: bool,
    pub tags: Vec<String>,
}

pub fn check_previous_name(entries: &[ProjectEntry], name: &str) -> Result<(), String> {
    if let Some(entry) = entries
        .iter()
        .find(|e| e.previous_names.iter().any(|old| old == name))
    {
        return Err(format!(
            "project '{name}' was renamed to '{}'; use '{}' instead",
            entry.name, entry.name
        ));
    }
    Ok(())
}

pub(crate) fn validate_registry(entries: &[ProjectEntry]) -> Result<(), String> {
    let mut names = std::collections::HashSet::new();
    for entry in entries {
        if entry.path.as_os_str().is_empty() {
            return Err(format!("missing path for '{}'", entry.name));
        }
        for name in std::iter::once(&entry.name).chain(&entry.previous_names) {
            validate_project_name(name)?;
            if !names.insert(name) {
                return Err(format!("duplicate project alias '{name}'"));
            }
        }
    }
    Ok(())
}

pub fn registry_path(root: &Path) -> PathBuf {
    root.join("projects.toml")
}

pub fn load_registry(root: &Path) -> Result<Vec<ProjectEntry>, String> {
    let path = registry_path(root);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let content =
        fs::read_to_string(&path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    parse_projects_toml(&content)
}

pub fn save_registry(root: &Path, entries: &[ProjectEntry]) -> Result<(), String> {
    let path = registry_path(root);
    validate_registry(entries)?;
    let content = serialize_projects_toml(entries);
    crate::atomic_write(&path, &content)
}

/// Validate aliases against one registry snapshot, including stale dispatches.
pub struct ProjectIndex {
    entries: Vec<ProjectEntry>,
    by_name: std::collections::HashMap<String, usize>,
}

impl ProjectIndex {
    pub fn load(root: &Path) -> Result<Self, String> {
        Ok(Self::from_entries(load_registry(root)?))
    }

    pub fn from_entries(entries: Vec<ProjectEntry>) -> Self {
        let by_name = entries
            .iter()
            .enumerate()
            .map(|(i, p)| (p.name.clone(), i))
            .collect();
        Self { entries, by_name }
    }

    pub fn entries(&self) -> &[ProjectEntry] {
        &self.entries
    }

    pub fn get(&self, name: &str) -> Option<&ProjectEntry> {
        self.by_name.get(name).map(|&i| &self.entries[i])
    }

    pub fn require(&self, name: &str) -> Result<(), String> {
        if self.by_name.contains_key(name) {
            return Ok(());
        }
        validate_project_name(name)?;
        check_previous_name(&self.entries, name)?;
        Err(format!("project '{name}' is not registered"))
    }

    pub fn require_all<'a>(
        &self,
        names: impl IntoIterator<Item = &'a String>,
    ) -> Result<(), String> {
        for name in names {
            self.require(name)?;
        }
        Ok(())
    }
}

pub fn validate_project_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("project name cannot be empty".to_string());
    }
    if name.contains(['`', ',']) {
        return Err("invalid project name: backticks and commas are reserved".into());
    }
    if name == "." || name == ".." || name.contains("..") {
        return Err(format!(
            "invalid project name '{name}': cannot contain '..'"
        ));
    }
    if name
        .chars()
        .any(|c| c == '/' || c == '\\' || c.is_whitespace() || c.is_control())
    {
        return Err(format!(
            "invalid project name '{name}': cannot contain path separators, whitespace, or control characters"
        ));
    }
    Ok(())
}

pub fn parse_projects_toml(content: &str) -> Result<Vec<ProjectEntry>, String> {
    let mut entries = Vec::new();
    let mut current: Option<ProjectEntry> = None;
    for (line_idx, raw_line) in content.lines().enumerate() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line == "[[projects]]" {
            if let Some(entry) = current.take() {
                entries.push(entry);
            }
            current = Some(ProjectEntry {
                previous_names: vec![],
                name: String::new(),
                path: PathBuf::new(),
                explicit_dir: false,
                tags: vec![],
            });
            continue;
        }
        let Some(entry) = current.as_mut() else {
            return Err(format!(
                "unexpected line {} outside [[projects]]: {line}",
                line_idx + 1
            ));
        };
        let (k, v) = line
            .split_once('=')
            .ok_or_else(|| format!("invalid TOML assignment on line {}: {line}", line_idx + 1))?;
        let key = k.trim();
        let val = v.trim();
        match key {
            "id" => return Err("unsupported repo ID registry; use a fresh GTD_ROOT".into()),
            "previous_names" => entry.previous_names = parse_toml_string_array(val, line_idx + 1)?,
            "name" => entry.name = parse_toml_string(val, line_idx + 1)?,
            "path" => entry.path = parse_toml_string(val, line_idx + 1)?.into(),
            "explicit_dir" => {
                entry.explicit_dir = val.parse().map_err(|_| "invalid explicit_dir")?
            }
            "tags" => entry.tags = parse_toml_string_array(val, line_idx + 1)?,
            _ => {}
        }
    }
    entries.extend(current);
    validate_registry(&entries)?;
    Ok(entries)
}

pub fn serialize_projects_toml(entries: &[ProjectEntry]) -> String {
    let mut out =
        String::from("# Registered projects (read-only targets; projects are self-contained)\n");
    for entry in entries {
        out.push_str("\n[[projects]]\n");
        if !entry.previous_names.is_empty() {
            let names = entry
                .previous_names
                .iter()
                .map(|n| toml_quote(n))
                .collect::<Vec<_>>();
            out.push_str(&format!("previous_names = [{}]\n", names.join(", ")));
        }
        out.push_str(&format!("name = {}\n", toml_quote(&entry.name)));
        out.push_str(&format!(
            "path = {}\n",
            toml_quote(&entry.path.to_string_lossy())
        ));
        if entry.explicit_dir {
            out.push_str("explicit_dir = true\n");
        }
        if !entry.tags.is_empty() {
            let quoted: Vec<String> = entry.tags.iter().map(|t| toml_quote(t)).collect();
            out.push_str(&format!("tags = [{}]\n", quoted.join(", ")));
        }
    }
    out
}

fn toml_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch == '#' && !in_quotes {
            return &line[..idx];
        }
    }
    line
}

fn parse_toml_string(val: &str, line_no: usize) -> Result<String, String> {
    if !(val.starts_with('"') && val.ends_with('"') && val.len() >= 2) {
        return Err(format!("expected quoted string on line {line_no}: {val}"));
    }
    let inner = &val[1..val.len() - 1];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => return Err(format!("dangling escape on line {line_no}")),
            }
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

fn parse_toml_string_array(val: &str, line_no: usize) -> Result<Vec<String>, String> {
    if !(val.starts_with('[') && val.ends_with(']')) {
        return Err(format!("expected array on line {line_no}: {val}"));
    }
    let inner = val[1..val.len() - 1].trim();
    if inner.is_empty() {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in inner.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            current.push(ch);
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            current.push(ch);
        } else if ch == ',' && !in_quotes {
            let trimmed = current.trim();
            if !trimmed.is_empty() {
                result.push(parse_toml_string(trimmed, line_no)?);
            }
            current.clear();
        } else {
            current.push(ch);
        }
    }
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        result.push(parse_toml_string(trimmed, line_no)?);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_repo_ids_and_reserved_names() {
        let entry = "[[projects]]\nname = \"a\"\npath = \"/a\"\n";
        assert!(parse_projects_toml(&format!("{entry}id = \"p1234567890abcdef\"\n")).is_err());
        assert!(parse_projects_toml(&format!("{entry}previous_names = [\"a\"]\n")).is_err());
    }

    #[test]
    fn test_roundtrip_registry() {
        let entries = vec![
            ProjectEntry {
                previous_names: vec![],
                explicit_dir: true,
                name: "gtd".to_string(),
                path: PathBuf::from("/path/to/gtd"),
                tags: vec!["rust".to_string(), "cli".to_string()],
            },
            ProjectEntry {
                previous_names: vec![],
                explicit_dir: false,
                name: "notes".to_string(),
                path: PathBuf::from("/tmp/my notes"),
                tags: vec![],
            },
        ];
        let toml = serialize_projects_toml(&entries);
        let parsed = parse_projects_toml(&toml).unwrap();
        assert_eq!(parsed, entries);
    }
}
