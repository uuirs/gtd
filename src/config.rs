use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_CONFIG_TOML: &str = r#"# GTD configuration (all sections and fields are optional; omit to use defaults).

[runtime]
max_attachment_bytes = 20971520

[policy]
# Restrict non-interactive (non-TTY, e.g. Agent GUI/CLI) invocations to single-repo worker mode
# (disables -A/--all-projects and remove), except inside projects whose aliases are listed in admin_repos.
restrict_non_tty = true
# When true, even PTY/TTY invocations default to restricted mode unless GTD_HUMAN=1 is set.
require_human_env = false
admin_repos = []
"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeConfig {
    pub max_attachment_bytes: u64,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            max_attachment_bytes: 20 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyConfig {
    pub restrict_non_tty: bool,
    pub require_human_env: bool,
    pub admin_repos: Vec<String>,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            restrict_non_tty: true,
            require_human_env: false,
            admin_repos: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Config {
    pub runtime: RuntimeConfig,
    pub policy: PolicyConfig,
}

pub fn config_path(root: &Path) -> PathBuf {
    root.join("config.toml")
}

pub fn write_default_config_if_missing(root: &Path) -> Result<bool, String> {
    let path = config_path(root);
    if path.exists() {
        return Ok(false);
    }
    fs::create_dir_all(root).map_err(|e| format!("failed to create {}: {e}", root.display()))?;
    fs::write(&path, DEFAULT_CONFIG_TOML)
        .map_err(|e| format!("failed to write {}: {e}", path.display()))?;
    Ok(true)
}

impl Config {
    pub fn load(root: &Path) -> Result<Self, String> {
        let path = config_path(root);
        if !path.exists() {
            return Ok(Self::default());
        }
        let content = fs::read_to_string(&path)
            .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        parse_config_toml(&content)
    }
}

/// Lightweight zero-dependency TOML parser supporting sections, numbers, booleans,
/// single-line or multi-line string arrays, and `#` comments.
pub fn parse_config_toml(content: &str) -> Result<Config, String> {
    parse_with_layout(content).map(|(cfg, _)| cfg)
}

#[derive(Default)]
struct PolicyLayout {
    header: Option<usize>,
    admin_lines: Option<std::ops::Range<usize>>,
}

// Caller holds TaskLock across registry validation and the policy edit.
pub(crate) fn set_admin(root: &Path, name: &str, grant: bool) -> Result<bool, String> {
    let Some(updated) = edit_admin(root, |repos| {
        if repos.iter().any(|r| r == name) == grant {
            return;
        }
        if grant {
            repos.push(name.to_owned());
        } else {
            repos.retain(|r| r != name);
        }
    })?
    else {
        return Ok(false);
    };
    crate::atomic_write(&config_path(root), &updated)?;
    Ok(true)
}

pub(crate) fn renamed_admin(root: &Path, old: &str, new: &str) -> Result<Option<String>, String> {
    edit_admin(root, |repos| {
        if repos.iter().any(|name| name == old) {
            repos.retain(|name| name != old && name != new);
            repos.push(new.to_owned());
        } else {
            // A dangling grant must not silently elevate a renamed project.
            repos.retain(|name| name != new);
        }
    })
}

fn edit_admin(root: &Path, edit: impl FnOnce(&mut Vec<String>)) -> Result<Option<String>, String> {
    let path = config_path(root);
    let content = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => DEFAULT_CONFIG_TOML.into(),
        Err(e) => return Err(format!("failed to read {}: {e}", path.display())),
    };
    let (cfg, layout) = parse_with_layout(&content)?;
    let mut repos = cfg.policy.admin_repos.clone();
    edit(&mut repos);
    if repos == cfg.policy.admin_repos {
        return Ok(None);
    }
    let values = repos
        .iter()
        .map(|r| {
            let escaped = r
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n")
                .replace('\t', "\\t");
            format!("\"{escaped}\"")
        })
        .collect::<Vec<_>>()
        .join(", ");
    let array = format!("[{values}]");
    let mut lines: Vec<_> = content.split_inclusive('\n').collect();
    let edit;
    if let Some(range) = layout.admin_lines {
        let first = lines[range.start];
        let last = lines[range.end - 1];
        let prefix = &first[..first.find('[').unwrap()];
        let suffix = &last[strip_comment(last).trim_end().len()..];
        edit = format!("{prefix}{array}{suffix}");
        lines.splice(range, [edit.as_str()]);
    } else {
        let at = layout.header.unwrap_or(lines.len());
        let newline = if at > 0 && !lines[at - 1].ends_with('\n') {
            "\n"
        } else {
            ""
        };
        let header = if layout.header.is_some() {
            ""
        } else {
            "[policy]\n"
        };
        edit = format!("{newline}{header}admin_repos = {array}\n");
        lines.insert(at, &edit);
    }
    let updated = lines.concat();
    if parse_config_toml(&updated)?.policy.admin_repos != repos {
        return Err("cannot encode admin_repos".into());
    }
    Ok(Some(updated))
}

fn parse_with_layout(content: &str) -> Result<(Config, PolicyLayout), String> {
    let mut layout = PolicyLayout::default();
    let mut cfg = Config::default();
    let mut section = String::new();
    let lines: Vec<&str> = content.lines().collect();
    let mut idx = 0;

    while idx < lines.len() {
        let line_no = idx + 1;
        let line = strip_comment(lines[idx]).trim();
        idx += 1;
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_string();
            if section == "policy" {
                layout.header = Some(idx);
            }
            continue;
        }

        let (k, v) = line
            .split_once('=')
            .ok_or_else(|| format!("invalid config TOML on line {line_no}: {line}"))?;
        let key = k.trim();
        let mut val = v.trim().to_string();

        // Accumulate multi-line arrays like `admin_repos = [\n  "a",\n]`
        if val.starts_with('[') && !has_closing_bracket(&val) {
            while idx < lines.len() {
                let next_part = strip_comment(lines[idx]).trim();
                idx += 1;
                if next_part.is_empty() {
                    continue;
                }
                val.push(' ');
                val.push_str(next_part);
                if has_closing_bracket(&val) {
                    break;
                }
            }
            if !has_closing_bracket(&val) {
                return Err(format!("unclosed array starting on line {line_no}"));
            }
        }

        match (section.as_str(), key) {
            ("runtime", "max_attachment_bytes") => {
                cfg.runtime.max_attachment_bytes = parse_u64(&val, line_no)?;
            }
            ("policy", "restrict_non_tty") => {
                cfg.policy.restrict_non_tty = parse_bool(&val, line_no)?;
            }
            ("policy", "require_human_env") => {
                cfg.policy.require_human_env = parse_bool(&val, line_no)?;
            }
            ("policy", "admin_repos") => {
                layout.admin_lines = Some(line_no - 1..idx);
                let repos = parse_string_array(&val, line_no)?;
                cfg.policy.admin_repos = repos.into_iter().filter(|r| !r.is_empty()).collect();
            }
            _ => {
                // Ignore unknown sections/keys for forward compatibility.
            }
        }
    }

    Ok((cfg, layout))
}

fn strip_comment(line: &str) -> &str {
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

fn has_closing_bracket(s: &str) -> bool {
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in s.chars() {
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
        } else if ch == ']' && !in_quotes {
            return true;
        }
    }
    false
}

fn parse_bool(val: &str, line_no: usize) -> Result<bool, String> {
    match val {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("expected boolean on line {line_no}: {val}")),
    }
}

fn parse_u64(val: &str, line_no: usize) -> Result<u64, String> {
    let cleaned: String = val.chars().filter(|&c| c != '_').collect();
    cleaned
        .parse::<u64>()
        .map_err(|_| format!("expected non-negative integer on line {line_no}: {val}"))
}

fn parse_string(val: &str, line_no: usize) -> Result<String, String> {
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

fn parse_string_array(val: &str, line_no: usize) -> Result<Vec<String>, String> {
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
                result.push(parse_string(trimmed, line_no)?);
            }
            current.clear();
        } else {
            current.push(ch);
        }
    }
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        result.push(parse_string(trimmed, line_no)?);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config_toml_parses_to_default() {
        let parsed = parse_config_toml(DEFAULT_CONFIG_TOML).unwrap();
        assert_eq!(parsed, Config::default());
    }

    #[test]
    fn test_partial_override_and_multiline_array() {
        let raw = r#"
[runtime]
max_attachment_bytes = 4_096

[policy]
admin_repos = [
  "dist", # inline comment
  "build",
]

"#;
        let cfg = parse_config_toml(raw).unwrap();
        assert_eq!(cfg.runtime.max_attachment_bytes, 4096);
        assert_eq!(cfg.policy.admin_repos, ["dist", "build"]);
    }
}
