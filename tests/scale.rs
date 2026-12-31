//! Run with cargo test --release --test scale -- --ignored --nocapture
use std::fs;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const COMMANDS: [&str; 7] = [
    "tasks",
    "show --content",
    "update",
    "search",
    "repos",
    "ask",
    "close --attach",
];

fn measure(base: &Path, count: usize) -> [Duration; COMMANDS.len()] {
    let project = base.join("sample");
    let root = base.join(format!("workspace-{count}"));
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("proof"), "completed").unwrap();
    let run = |args: &[&str]| {
        let start = Instant::now();
        let out = Command::new(env!("CARGO_BIN_EXE_gtd"))
            .current_dir(&project)
            .arg("--root")
            .arg(&root)
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        let elapsed = start.elapsed();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        (elapsed, String::from_utf8(out.stdout).unwrap())
    };
    run(&["init", "--dir"]);
    // Generate only isolated fixture data. Keep the active set and payload size fixed.
    let body = "x".repeat(1024);
    let path = root.join("TASKS.md");
    let mut index = BufWriter::new(fs::File::create(&path).unwrap());
    for i in 0..count {
        let state = if i < 10 { ' ' } else { 'x' };
        writeln!(index,"- [{state}] `{i:06x}` `2026-12-30` `@sample` test {i}\n  kind: `request`\n  body: |\n    {body}\n").unwrap();
    }
    index.flush().unwrap();
    drop(index);
    let mut samples: [Vec<Duration>; COMMANDS.len()] = std::array::from_fn(|_| Vec::new());
    for round in 0..6 {
        let (list, rows) = run(&["tasks", "--limit", "10"]);
        assert_eq!(rows.matches("\"id\":").count(), 10);
        let (show, content) = run(&["show", "000001", "--content"]);
        assert!(content.contains(&body));
        let (update, _) = run(&["update", "000001", "marker"]);
        let (search, hits) = run(&["search", "--grep", "marker"]);
        assert!(hits.contains("000001"));
        let (repos, counts) = run(&["repos"]);
        assert!(counts.contains("\"open_tasks\": 10"));
        let (ask, task) = run(&["ask", "extra"]);
        let id = task
            .split_once("\"id\": \"")
            .unwrap()
            .1
            .split('"')
            .next()
            .unwrap();
        let (close, done) = run(&["close", id, "--attach", "proof"]);
        assert!(done.contains("\"status\": \"done\"") && done.contains("proof"));
        if round != 0 {
            for (times, elapsed) in samples
                .iter_mut()
                .zip([list, show, update, search, repos, ask, close])
            {
                times.push(elapsed);
            }
        }
    }
    samples.map(|mut times| {
        times.sort_unstable();
        times[times.len() / 2]
    })
}

#[test]
#[ignore = "release benchmark using 10k and 50k tasks"]
fn large_history_command_latency() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("gtd-scale-{}-{nonce}", std::process::id()));
    let small = measure(&base, 10_000);
    let large = measure(&base, 50_000);
    fs::remove_dir_all(base).unwrap();
    let mut regressions = Vec::new();
    for ((cmd, baseline), observed) in COMMANDS.into_iter().zip(small).zip(large) {
        eprintln!("{cmd:16} 10k {baseline:>10.2?}   50k {observed:>10.2?}");
        // 5x the input, with headroom for process startup, filesystem and scheduler noise.
        if observed > baseline * 9 + Duration::from_millis(20) {
            regressions.push(cmd);
        }
    }
    assert!(regressions.is_empty(), "excessive growth: {regressions:?}");
}
