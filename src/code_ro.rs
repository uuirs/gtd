use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config::CodeConfig;
use crate::json::JsonValue;

#[derive(Debug, Clone)]
pub struct CodeSnapshot {
    pub total_files: usize,
    pub total_lines: usize,
    pub truncated: bool,
    pub extensions: Vec<(String, usize)>,
    pub markers: Vec<(String, usize)>,
}

impl CodeSnapshot {
    #[cfg(test)]
    pub fn marker_count(&self, name: &str) -> usize {
        self.markers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| *v)
            .unwrap_or(0)
    }

    pub fn to_json(&self) -> JsonValue {
        let marker_entries: Vec<(&str, JsonValue)> = self
            .markers
            .iter()
            .map(|(k, v)| (k.as_str(), JsonValue::Uint(*v as u64)))
            .collect();

        JsonValue::obj(vec![
            ("total_files", JsonValue::Uint(self.total_files as u64)),
            ("total_lines", JsonValue::Uint(self.total_lines as u64)),
            ("truncated", JsonValue::Bool(self.truncated)),
            (
                "top_extensions",
                JsonValue::Array(
                    self.extensions
                        .iter()
                        .map(|(ext, cnt)| {
                            JsonValue::obj(vec![
                                ("ext", JsonValue::Str(ext.clone())),
                                ("files", JsonValue::Uint(*cnt as u64)),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("markers", JsonValue::obj(marker_entries)),
        ])
    }

    pub fn summary_line(&self) -> String {
        let exts: Vec<String> = self
            .extensions
            .iter()
            .take(5)
            .map(|(e, c)| format!("{e}: {c}"))
            .collect();
        let ext_str = if exts.is_empty() {
            String::new()
        } else {
            format!(" ({})", exts.join(", "))
        };
        let marker_total: usize = self.markers.iter().map(|(_, v)| *v).sum();
        let marker_label = if self.markers.is_empty() {
            "markers".to_string()
        } else {
            self.markers
                .iter()
                .map(|(k, _)| k.as_str())
                .collect::<Vec<_>>()
                .join("/")
        };
        let trunc = if self.truncated { " [truncated]" } else { "" };
        format!(
            "{} tracked files, ~{} lines{ext_str}, {marker_total} {marker_label}{trunc}",
            self.total_files, self.total_lines
        )
    }
}

/// Pure static, read-only scan of git-tracked files (`git --no-optional-locks ls-files -z`).
/// Respects `.gitignore` automatically and never executes project code or tools.
pub fn inspect_code(repo: &Path, cfg: &CodeConfig) -> Result<CodeSnapshot, String> {
    if !repo.is_dir() {
        return Err(format!("directory does not exist: {}", repo.display()));
    }

    let output = Command::new("git")
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(repo)
        .args(["ls-files", "-z"])
        .output()
        .map_err(|e| format!("failed to execute git ls-files: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("git ls-files failed: {stderr}"));
    }

    let mut total_files = 0usize;
    let mut total_lines = 0usize;
    let mut truncated = false;
    let mut ext_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut marker_counts = vec![0usize; cfg.markers.len()];

    for raw_rel in output.stdout.split(|&b| b == 0).filter(|r| !r.is_empty()) {
        if total_files >= cfg.max_files {
            truncated = true;
            break;
        }
        let rel = String::from_utf8_lossy(raw_rel);
        let full_path: PathBuf = repo.join(rel.as_ref());
        let meta = match fs::symlink_metadata(&full_path) {
            Ok(m) if m.is_file() => m,
            _ => continue,
        };

        total_files += 1;

        let ext = full_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_else(|| "(no-ext)".to_string());
        *ext_counts.entry(ext).or_insert(0) += 1;

        if meta.len() <= cfg.max_file_bytes {
            if let Ok(mut file) = File::open(&full_path) {
                let mut buf = Vec::with_capacity(meta.len() as usize);
                if file.read_to_end(&mut buf).is_ok()
                    && !is_likely_binary(&buf, cfg.binary_sniff_bytes)
                {
                    if let Ok(text) = std::str::from_utf8(&buf) {
                        total_lines += text.lines().count();
                        if !cfg.markers.is_empty() {
                            for line in text.lines() {
                                for (i, marker) in cfg.markers.iter().enumerate() {
                                    if line.contains(marker.as_str()) {
                                        marker_counts[i] += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let mut extensions: Vec<(String, usize)> = ext_counts.into_iter().collect();
    extensions.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    extensions.truncate(cfg.top_extensions);

    let markers = cfg
        .markers
        .iter()
        .cloned()
        .zip(marker_counts.into_iter())
        .collect();

    Ok(CodeSnapshot {
        total_files,
        total_lines,
        truncated,
        extensions,
        markers,
    })
}

fn is_likely_binary(buf: &[u8], sniff_bytes: usize) -> bool {
    let sample_len = buf.len().min(sniff_bytes);
    buf[..sample_len].contains(&0)
}
