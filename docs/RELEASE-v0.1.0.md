# gtd v0.1.0 — Pick up where the last session stopped

Yesterday’s agent reproduced a layout bug at 320px and ruled out a fixed width because it broke the page at 768px. Today you open a fresh session.

> Find the sidebar issue in gtd, check what changed since yesterday and try the next fix. Verify both sizes before closing it.

With gtd v0.1.0, the new agent can recover the investigation, review subsequent Git changes and record the verified result on the same task. The task stays in a local workspace outside the repository.

## When the same error comes back

Find an exact error code or describe the symptom in English or Chinese. Search closed tasks and earlier revisions to recover details that disappeared from the latest summary.

## When another project owns the fix

Send reproduction steps and a log to the API project. Track the request from the frontend and get the result back in your queue. The API project keeps its working notes and can ask the sender for missing details.

## When the plan changes

Revise a single checklist item or rewrite the plan. The next session sees the latest version first, and the original request and earlier decisions remain available.

## Get v0.1.0

Homebrew uses this repository as a tap.

```sh
brew tap uuirs/gtd https://github.com/uuirs/gtd.git
brew install uuirs/gtd/gtd
```

Or install with Cargo.

```sh
cargo install gtd --version 0.1.0 --locked
```

Or download a prebuilt archive and verify it against [SHA256SUMS.txt](https://github.com/uuirs/gtd/releases/download/v0.1.0/SHA256SUMS.txt).

- [macOS on Apple silicon](https://github.com/uuirs/gtd/releases/download/v0.1.0/gtd-aarch64-apple-darwin.tar.gz)
- [Linux x86_64 (musl)](https://github.com/uuirs/gtd/releases/download/v0.1.0/gtd-x86_64-unknown-linux-musl.tar.gz)
- [Linux ARM64 (GNU)](https://github.com/uuirs/gtd/releases/download/v0.1.0/gtd-aarch64-unknown-linux-gnu.tar.gz)

Sessions must share the same local workspace, which defaults to `~/.gtd`. There is no hosted sync. If you used the experimental repo ID format, point `GTD_ROOT` at a fresh directory before using v0.1.0.

[English guide](https://github.com/uuirs/gtd/blob/v0.1.0/README.md) · [简体中文指南](https://github.com/uuirs/gtd/blob/v0.1.0/README.zh-CN.md)
