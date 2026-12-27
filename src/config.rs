use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_CONFIG_TOML: &str = r#"# GTD configuration (all sections and fields are optional; omit to use defaults).

[runtime]
max_concurrency = 2
max_attachment_bytes = 20971520

[scan]
max_depth = 5
skip_hidden = true
follow_symlinks = false
prune_at_git = false
skip_dirs = [
  "node_modules",
  "target",
  "vendor",
  "Library",
  "Applications",
  "Pods",
  "DerivedData",
  "__pycache__",
]

[git]
max_hash_file_bytes = 2097152
recent_commits = 5
changes_commits_limit = 50
dirty_files_display_limit = 30

[code]
max_files = 50000
max_file_bytes = 524288
binary_sniff_bytes = 8000
top_extensions = 10
markers = ["TODO", "FIXME", "HACK"]

[policy]
# Restrict non-interactive (non-TTY, e.g. Agent GUI/CLI) invocations to single-repo worker mode
# (disables -A/--all-projects, repos, prune, and --force), except inside repos listed in admin_repos.
restrict_non_tty = true
# When true, even PTY/TTY invocations default to restricted mode unless GTD_HUMAN=1 is set.
require_human_env = false
admin_repos = []
"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeConfig {
    pub max_concurrency: usize,
    pub max_attachment_bytes: u64,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            max_concurrency: 2,
            max_attachment_bytes: 20 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanConfig {
    pub max_depth: usize,
    pub skip_hidden: bool,
    pub follow_symlinks: bool,
    pub prune_at_git: bool,
    pub skip_dirs: Vec<String>,
}

impl Default for ScanConfig {
    fn default() -> Self {
        Self {
            max_depth: 5,
            skip_hidden: true,
            follow_symlinks: false,
            prune_at_git: false,
            skip_dirs: vec![
                "node_modules",
                "target",
                "vendor",
                "Library",
                "Applications",
                "Pods",
                "DerivedData",
                "__pycache__",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitConfig {
    pub max_hash_file_bytes: u64,
    pub recent_commits: usize,
    pub changes_commits_limit: usize,
    pub dirty_files_display_limit: usize,
}

impl Default for GitConfig {
    fn default() -> Self {
        Self {
            max_hash_file_bytes: 2 * 1024 * 1024,
            recent_commits: 5,
            changes_commits_limit: 50,
            dirty_files_display_limit: 30,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeConfig {
    pub max_files: usize,
    pub max_file_bytes: u64,
    pub binary_sniff_bytes: usize,
    pub top_extensions: usize,
    pub markers: Vec<String>,
}

impl Default for CodeConfig {
    fn default() -> Self {
        Self {
            max_files: 50_000,
            max_file_bytes: 512 * 1024,
            binary_sniff_bytes: 8000,
            top_extensions: 10,
            markers: vec!["TODO", "FIXME", "HACK"]
                .into_iter()
                .map(String::from)
                .collect(),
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
    pub scan: ScanConfig,
    pub git: GitConfig,
    pub code: CodeConfig,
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
            continue;
        }

        let (k, v) = line
            .split_once('=')
            .ok_or_else(|| format!("invalid config TOML on line {line_no}: {line}"))?;
        let key = k.trim();
        let mut val = v.trim().to_string();

        // Accumulate multi-line arrays like `skip_dirs = [\n  "a",\n]`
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
            ("runtime", "max_concurrency") => {
                let n = parse_usize(&val, line_no)?;
                cfg.runtime.max_concurrency = n.max(1);
            }
            ("runtime", "max_attachment_bytes") => {
                cfg.runtime.max_attachment_bytes = parse_u64(&val, line_no)?;
            }
            ("scan", "max_depth") => cfg.scan.max_depth = parse_usize(&val, line_no)?,
            ("scan", "skip_hidden") => cfg.scan.skip_hidden = parse_bool(&val, line_no)?,
            ("scan", "follow_symlinks") => cfg.scan.follow_symlinks = parse_bool(&val, line_no)?,
            ("scan", "prune_at_git") => cfg.scan.prune_at_git = parse_bool(&val, line_no)?,
            ("scan", "skip_dirs") => cfg.scan.skip_dirs = parse_string_array(&val, line_no)?,
            ("git", "max_hash_file_bytes") => {
                cfg.git.max_hash_file_bytes = parse_u64(&val, line_no)?
            }
            ("git", "recent_commits") => cfg.git.recent_commits = parse_usize(&val, line_no)?,
            ("git", "changes_commits_limit") => {
                cfg.git.changes_commits_limit = parse_usize(&val, line_no)?
            }
            ("git", "dirty_files_display_limit") => {
                cfg.git.dirty_files_display_limit = parse_usize(&val, line_no)?
            }
            ("code", "max_files") => cfg.code.max_files = parse_usize(&val, line_no)?,
            ("code", "max_file_bytes") => cfg.code.max_file_bytes = parse_u64(&val, line_no)?,
            ("code", "binary_sniff_bytes") => {
                cfg.code.binary_sniff_bytes = parse_usize(&val, line_no)?
            }
            ("code", "top_extensions") => cfg.code.top_extensions = parse_usize(&val, line_no)?,
            ("code", "markers") => {
                let markers = parse_string_array(&val, line_no)?;
                cfg.code.markers = markers.into_iter().filter(|m| !m.is_empty()).collect();
            }
            ("policy", "restrict_non_tty") => {
                cfg.policy.restrict_non_tty = parse_bool(&val, line_no)?;
            }
            ("policy", "require_human_env") => {
                cfg.policy.require_human_env = parse_bool(&val, line_no)?;
            }
            ("policy", "admin_repos") => {
                let repos = parse_string_array(&val, line_no)?;
                cfg.policy.admin_repos = repos.into_iter().filter(|r| !r.is_empty()).collect();
            }
            _ => {
                // Ignore unknown sections/keys for forward compatibility.
            }
        }
    }

    Ok(cfg)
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

fn parse_usize(val: &str, line_no: usize) -> Result<usize, String> {
    let cleaned: String = val.chars().filter(|&c| c != '_').collect();
    cleaned
        .parse::<usize>()
        .map_err(|_| format!("expected non-negative integer on line {line_no}: {val}"))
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
max_concurrency = 4

[scan]
prune_at_git = true
follow_symlinks = true
skip_dirs = [
  "dist", # inline comment
  "build",
]

[code]
binary_sniff_bytes = 4_096
markers = ["TODO", "NOTE"]
"#;
        let cfg = parse_config_toml(raw).unwrap();
        assert_eq!(cfg.runtime.max_concurrency, 4);
        assert!(cfg.scan.prune_at_git);
        assert!(cfg.scan.follow_symlinks);
        assert_eq!(cfg.scan.skip_dirs, vec!["dist", "build"]);
        assert_eq!(cfg.scan.max_depth, 5); // untouched default
        assert_eq!(cfg.code.binary_sniff_bytes, 4096);
        assert_eq!(cfg.code.markers, vec!["TODO", "NOTE"]);
    }
}
