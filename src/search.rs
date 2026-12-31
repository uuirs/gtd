use std::collections::{HashMap, HashSet};

use crate::task::{render_current_content, ProgressEntry, TaskItem};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchMode {
    Bm25,
    Grep { case_sensitive: bool },
}

#[derive(Debug, Clone)]
pub struct SearchHit<'a> {
    pub item: &'a TaskItem,
    pub score: f64,
    pub match_count: usize,
    pub snippets: Vec<String>,
}

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}')
}

/// Tokenizes ASCII/Unicode words (lowercased) plus CJK unigrams and bigrams.
pub fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    let mut cjk_run: Vec<char> = Vec::new();

    let flush_word = |word: &mut String, out: &mut Vec<String>| {
        if !word.is_empty() {
            out.push(std::mem::take(word));
        }
    };
    let flush_cjk = |run: &mut Vec<char>, out: &mut Vec<String>| {
        if run.is_empty() {
            return;
        }
        for &ch in run.iter() {
            out.push(ch.to_string());
        }
        for pair in run.windows(2) {
            let mut s = String::with_capacity(6);
            s.push(pair[0]);
            s.push(pair[1]);
            out.push(s);
        }
        run.clear();
    };

    for ch in text.chars() {
        if is_cjk(ch) {
            flush_word(&mut word, &mut tokens);
            cjk_run.push(ch);
        } else if ch.is_alphanumeric() {
            flush_cjk(&mut cjk_run, &mut tokens);
            for lc in ch.to_lowercase() {
                word.push(lc);
            }
        } else {
            flush_word(&mut word, &mut tokens);
            flush_cjk(&mut cjk_run, &mut tokens);
        }
    }
    flush_word(&mut word, &mut tokens);
    flush_cjk(&mut cjk_run, &mut tokens);
    tokens
}

/// Builds the searchable body text for a task (projected current view by default,
/// or full append-only history when `include_history` is true).
pub fn build_searchable_body(
    item: &TaskItem,
    progress: &[ProgressEntry],
    include_history: bool,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if include_history {
        if let Some(body) = item.body.as_deref() {
            if !body.is_empty() {
                parts.push(body.to_string());
            }
        }
        for entry in progress {
            if let Some(note) = entry.note.as_deref() {
                if !note.is_empty() {
                    parts.push(note.to_string());
                }
            }
        }
    } else {
        let current = render_current_content(item, progress);
        if !current.is_empty() {
            parts.push(current);
        }
    }
    if let Some(result) = item.result.as_deref() {
        if !result.is_empty() {
            parts.push(result.to_string());
        }
    }
    if !item.attachments.is_empty() {
        let names: Vec<&str> = item.attachments.iter().map(|a| a.name.as_str()).collect();
        parts.push(format!("attachments: {}", names.join(", ")));
    }
    if !item.result_attachments.is_empty() {
        let names: Vec<&str> = item
            .result_attachments
            .iter()
            .map(|a| a.name.as_str())
            .collect();
        parts.push(format!("result attachments: {}", names.join(", ")));
    }
    parts.join("\n")
}

fn truncate_snippet(line: &str, max_chars: usize) -> String {
    let trimmed = line.trim();
    let count = trimmed.chars().count();
    if count <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

pub fn search_tasks<'a>(
    docs: &[(&'a TaskItem, String)],
    query: &str,
    mode: SearchMode,
    limit: usize,
) -> Vec<SearchHit<'a>> {
    match mode {
        SearchMode::Bm25 => search_bm25(docs, query, limit),
        SearchMode::Grep { case_sensitive } => search_grep(docs, query, case_sensitive, limit),
    }
}

fn search_grep<'a>(
    docs: &[(&'a TaskItem, String)],
    pattern: &str,
    case_sensitive: bool,
    limit: usize,
) -> Vec<SearchHit<'a>> {
    if pattern.is_empty() || limit == 0 {
        return Vec::new();
    }
    let needle = if case_sensitive {
        pattern.to_string()
    } else {
        pattern.to_lowercase()
    };

    let mut hits = Vec::new();
    for (item, body) in docs {
        let mut match_count = 0usize;
        let mut snippets = Vec::new();

        let title_hay = if case_sensitive {
            item.title.clone()
        } else {
            item.title.to_lowercase()
        };
        if title_hay.contains(&needle) {
            match_count += title_hay.matches(&needle).count();
        }

        for line in body.lines() {
            let line_hay = if case_sensitive {
                line.to_string()
            } else {
                line.to_lowercase()
            };
            if line_hay.contains(&needle) {
                match_count += line_hay.matches(&needle).count();
                if snippets.len() < 3 {
                    snippets.push(truncate_snippet(line, 160));
                }
            }
        }

        if match_count > 0 {
            hits.push(SearchHit {
                item,
                score: match_count as f64,
                match_count,
                snippets,
            });
        }
    }

    hits.sort_by(|a, b| {
        b.match_count
            .cmp(&a.match_count)
            .then_with(|| a.item.id.cmp(&b.item.id))
    });
    hits.truncate(limit);
    hits
}

fn search_bm25<'a>(
    docs: &[(&'a TaskItem, String)],
    query: &str,
    limit: usize,
) -> Vec<SearchHit<'a>> {
    let q_tokens: Vec<String> = {
        let mut seen = HashSet::new();
        tokenize(query)
            .into_iter()
            .filter(|t| seen.insert(t.clone()))
            .collect()
    };
    if q_tokens.is_empty() || docs.is_empty() || limit == 0 {
        return Vec::new();
    }

    const TITLE_WEIGHT: f64 = 2.0;
    const K1: f64 = 1.5;
    const B: f64 = 0.75;

    let mut doc_tfs: Vec<(HashMap<String, f64>, f64)> = Vec::with_capacity(docs.len());
    let mut df: HashMap<String, usize> = HashMap::new();
    let mut total_len = 0.0f64;

    for (item, body) in docs {
        let mut tf: HashMap<String, f64> = HashMap::new();
        let mut len = 0.0f64;
        for tok in tokenize(&item.title) {
            *tf.entry(tok).or_insert(0.0) += TITLE_WEIGHT;
            len += TITLE_WEIGHT;
        }
        for tok in tokenize(body) {
            *tf.entry(tok).or_insert(0.0) += 1.0;
            len += 1.0;
        }
        for tok in tf.keys() {
            *df.entry(tok.clone()).or_insert(0) += 1;
        }
        total_len += len;
        doc_tfs.push((tf, len));
    }

    let n = docs.len() as f64;
    let avg_dl = (total_len / n).max(1.0);
    let q_set: HashSet<&str> = q_tokens.iter().map(String::as_str).collect();

    let mut hits = Vec::new();
    for (idx, (item, body)) in docs.iter().enumerate() {
        let (ref tf, dl) = doc_tfs[idx];
        let mut score = 0.0f64;
        let mut matched_terms = 0usize;
        for qt in &q_tokens {
            let Some(&freq) = tf.get(qt) else {
                continue;
            };
            matched_terms += 1;
            let doc_freq = *df.get(qt).unwrap_or(&0) as f64;
            let idf = ((n - doc_freq + 0.5) / (doc_freq + 0.5) + 1.0).ln();
            let numer = freq * (K1 + 1.0);
            let denom = freq + K1 * (1.0 - B + B * (dl / avg_dl));
            score += idf * (numer / denom);
        }
        if score <= 0.0 {
            continue;
        }

        // Select up to 2 best-matching body lines as snippets.
        let mut line_scores: Vec<(usize, usize, &str)> = body
            .lines()
            .enumerate()
            .filter_map(|(line_no, line)| {
                let count = tokenize(line)
                    .into_iter()
                    .filter(|t| q_set.contains(t.as_str()))
                    .collect::<HashSet<_>>()
                    .len();
                (count > 0).then_some((count, line_no, line))
            })
            .collect();
        line_scores.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let snippets = line_scores
            .into_iter()
            .take(2)
            .map(|(_, _, line)| truncate_snippet(line, 160))
            .collect();

        hits.push(SearchHit {
            item,
            score,
            match_count: matched_terms,
            snippets,
        });
    }

    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.item.id.cmp(&b.item.id))
    });
    hits.truncate(limit);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task::{TaskKind, TaskStatus};

    fn fake_task(id: &str, title: &str, body: &str) -> TaskItem {
        TaskItem {
            kind: TaskKind::Request,
            id: id.into(),
            thread: None,
            status: TaskStatus::Open,
            date: "2026-12-30".into(),
            created_at: None,
            updated_at: None,
            project: "demo".into(),
            owner: None,
            title: title.into(),
            git_head: None,
            from: None,
            reply_to: Vec::new(),
            body: Some(body.into()),
            result: None,
            attachments: Vec::new(),
            result_attachments: Vec::new(),
        }
    }

    #[test]
    fn bm25_ranks_relevant_english_and_cjk_tasks() {
        let t1 = fake_task(
            "aaaaaa",
            "Fix login timeout",
            "OAuth token refresh fails with ERR_TIMEOUT",
        );
        let t2 = fake_task("bbbbbb", "Refactor parser", "Clean up whitespace handling");
        let t3 = fake_task("cccccc", "发布检查清单", "确认 crates.io 令牌与四平台构建");
        let docs = vec![
            (&t1, t1.body.clone().unwrap()),
            (&t2, t2.body.clone().unwrap()),
            (&t3, t3.body.clone().unwrap()),
        ];

        let hits = search_tasks(&docs, "login timeout", SearchMode::Bm25, 5);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].item.id, "aaaaaa");

        let zh = search_tasks(&docs, "四平台构建", SearchMode::Bm25, 5);
        assert_eq!(zh.len(), 1);
        assert_eq!(zh[0].item.id, "cccccc");
    }

    #[test]
    fn grep_matches_literal_case_insensitive_and_sensitive() {
        let t1 = fake_task(
            "aaaaaa",
            "Auth bug",
            "Error code: ERR_TIMEOUT\nretry failed",
        );
        let t2 = fake_task("bbbbbb", "Docs", "mention err_timeout once");
        let docs = vec![
            (&t1, t1.body.clone().unwrap()),
            (&t2, t2.body.clone().unwrap()),
        ];

        let ci = search_tasks(
            &docs,
            "ERR_TIMEOUT",
            SearchMode::Grep {
                case_sensitive: false,
            },
            5,
        );
        assert_eq!(ci.len(), 2);

        let cs = search_tasks(
            &docs,
            "ERR_TIMEOUT",
            SearchMode::Grep {
                case_sensitive: true,
            },
            5,
        );
        assert_eq!(cs.len(), 1);
        assert_eq!(cs[0].item.id, "aaaaaa");
    }
}
