use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectEntry {
    pub name: String,
    pub path: PathBuf,
    pub explicit_dir: bool,
    pub tags: Vec<String>,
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
    let content = serialize_projects_toml(entries);
    crate::atomic_write(&path, &content)
}

/// Registration, not current disk availability, determines whether a queue exists.
pub fn require_registered<'a>(
    root: &Path,
    names: impl IntoIterator<Item = &'a String>,
) -> Result<(), String> {
    let entries = load_registry(root)?;
    for name in names {
        validate_project_name(name)?;
        if !entries.iter().any(|entry| entry.name == *name) {
            return Err(format!("project '{name}' is not registered"));
        }
    }
    Ok(())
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
    let mut cur_name: Option<String> = None;
    let mut cur_path: Option<String> = None;
    let mut explicit_dir = false;
    let mut cur_tags: Vec<String> = Vec::new();
    let mut in_table = false;

    let flush = |in_table: bool,
                 cur_name: &mut Option<String>,
                 cur_path: &mut Option<String>,
                 explicit_dir: bool,
                 cur_tags: &mut Vec<String>,
                 entries: &mut Vec<ProjectEntry>|
     -> Result<(), String> {
        if !in_table {
            return Ok(());
        }
        let name = cur_name
            .take()
            .ok_or_else(|| "missing 'name' in [[projects]] entry".to_string())?;
        let path = cur_path
            .take()
            .ok_or_else(|| format!("missing 'path' in [[projects]] entry '{name}'"))?;
        let tags = std::mem::take(cur_tags);
        entries.push(ProjectEntry {
            name,
            path: PathBuf::from(path),
            explicit_dir,
            tags,
        });
        Ok(())
    };

    for (line_idx, raw_line) in content.lines().enumerate() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line == "[[projects]]" {
            flush(
                in_table,
                &mut cur_name,
                &mut cur_path,
                explicit_dir,
                &mut cur_tags,
                &mut entries,
            )?;
            explicit_dir = false;
            in_table = true;
            continue;
        }
        if !in_table {
            return Err(format!(
                "unexpected line {} outside [[projects]]: {line}",
                line_idx + 1
            ));
        }
        let (k, v) = line
            .split_once('=')
            .ok_or_else(|| format!("invalid TOML assignment on line {}: {line}", line_idx + 1))?;
        let key = k.trim();
        let val = v.trim();
        match key {
            "name" => cur_name = Some(parse_toml_string(val, line_idx + 1)?),
            "path" => cur_path = Some(parse_toml_string(val, line_idx + 1)?),
            "explicit_dir" => explicit_dir = val.parse().map_err(|_| "invalid explicit_dir")?,
            "tags" => cur_tags = parse_toml_string_array(val, line_idx + 1)?,
            _ => {}
        }
    }
    flush(
        in_table,
        &mut cur_name,
        &mut cur_path,
        explicit_dir,
        &mut cur_tags,
        &mut entries,
    )?;
    Ok(entries)
}

pub fn serialize_projects_toml(entries: &[ProjectEntry]) -> String {
    let mut out =
        String::from("# Registered projects (read-only targets; projects are self-contained)\n");
    for entry in entries {
        out.push_str("\n[[projects]]\n");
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
    fn test_roundtrip_registry() {
        let entries = vec![
            ProjectEntry {
                explicit_dir: true,
                name: "gtd".to_string(),
                path: PathBuf::from("/path/to/gtd"),
                tags: vec!["rust".to_string(), "cli".to_string()],
            },
            ProjectEntry {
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
