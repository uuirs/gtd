# Changelog

## 0.1.0 (unreleased)

First release of gtd, a local CLI for handing off work between people and agents.

- Append notes with `gtd update`. Use `--start` to begin work and `--release` to return it to the queue. This replaces the pre-release `progress` command.
- Resume a task across sessions with progress notes, Git revision details and a next step.
- Register plain directories or use automatic Git project discovery. Linked worktrees share a queue.
- Track directly dispatched requests with `gtd --sent`.
- Request work across projects, attach inputs, forward requests and route replies or clarification questions.
- Use JSON output for automation. Non-interactive workers read tasks in their current project only.

Sessions must share a local workspace. There is no hosted synchronization.
