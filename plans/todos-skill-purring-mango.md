# `/todos` skill + `todos ai …` commands: Claude works on the tasks assigned to AI

## Context

Today the app only assigns: `x` writes `assigned: [AI]`, and the TUI shows the
`IN PROGRESS` / `TO TEST` groups based on `status:` (`working` / `review` / `failed`), which
the app reads but doesn't write (commit `10ae609` removed `agent-run`). The agent side is missing.

Goal: in Claude Code, launched **inside the project's repo**, say `/todos XYZ` (or
"work on project XYZ") and have Claude:
- consider only the tasks in `~/.TODOS/XYZ` whose `assigned` contains `AI`;
- read the task files;
- update `status:` at each stage (`working` → `review` / `failed`);
- save in the task file a summary of what it did.

Decisions made with the user:
- **Skill + CLI commands** in the `todos` binary (deterministic parsing and writes, reusing the
  app's code; no MCP).
- **Repo** = the current directory Claude is launched from.
- **Git**: one commit per task on the current branch, no push or merge.
- **Confirmation**: Claude shows the list of tasks found and waits for the OK before starting.

## Design

### CLI commands (non-interactive, no TUI)

`main.rs`: if `args[1] == "ai"` → `cli::run(&store, &args[2..], stdin, stdout)` and exit; without
arguments the TUI starts as today. Same root (`TODOS_DIR` / `~/.TODOS`). Errors on stderr,
exit code ≠ 0; unknown subcommand → usage, exit 2.

| Command | Effect |
|---|---|
| `todos ai projects` | Project names, one per line |
| `todos ai list <project>` | The project's AI queue as YAML (see below). Case-insensitive project name |
| `todos ai status <file> <working\|review\|failed\|none>` | Rewrites only the `status:` line (`none` empties it) |
| `todos ai report <file>` | Reads markdown from stdin and appends it to the body as `## AI Report (YYYY-MM-DD)` |

`<file>` must be a `.md` task inside the root (not a note), otherwise error: Claude
can't use the commands to write elsewhere.

**`list` selection**: tasks (not notes) with `AI` in `assigned` (case-insensitive,
`store::AI_ASSIGNEE`), not completed, with `status` missing, `working` (interrupted run) or
`failed` (new attempt). `review` is excluded (waiting for the human). Invalid frontmatter →
excluded with a warning on stderr.

**Order**: requirements before dependents (topological sort on `depends_on` among the selected
tasks), otherwise the current order of `Store::tasks` (priority, `created`, path).
**`blocked_by`**: open requirements (not completed and not `review`) that are *not* in the queue →
Claude skips them. A requirement in `review` counts as satisfied (done by AI, to be approved).

Output (YAML built with `serde_yaml_ng::Value`, no new dependency):
```yaml
project: TODOS
root: /Users/io/.TODOS/TODOS
tasks:
  - file: /Users/io/.TODOS/TODOS/subtask.md
    title: subtask
    priority: high
    status: null          # or working / failed
    depends_on: [buy-cat.md]
    blocked_by: []
```

### `skills/todos/SKILL.md` skill (in the repo, installed with a symlink)

`ln -s ~/projects/TODOS/skills/todos ~/.claude/skills/todos` → available in every repo.
Frontmatter `name: todos`, a `description` that covers "/todos XYZ", "work on project XYZ",
"tasks assigned to AI". `argument-hint: <project>`. Content (instructions for Claude):

1. **Project**: the argument; if missing, the name of the current directory. `todos ai list <p>`;
   if the project doesn't exist, show `todos ai projects` and ask which one.
2. **Confirmation**: table of the tasks (title, priority, status, blocked by). If the git
   working tree isn't clean, point it out. Wait for the OK; the user may exclude tasks.
3. **For each task, in order** (skipping those with a non-empty `blocked_by`):
   - `todos ai status <file> working`
   - read the task file (the body is the specification; also the notes in `NOTES/` if mentioned)
   - implement in the current repo, run the project's build/tests
   - **ok** → `git commit` (message with the task title) → `todos ai report` → `status review`
   - **blocked / red tests** → `git stash push -u -m "todos: <slug>"` (recoverable work,
     clean tree for the next task) → report with the reason and the stash name →
     `status failed` → move on to the next one
4. **Report** (via `todos ai report`, heredoc on stdin), sections: *Implementation*,
   *Decisions made*, *Missing parts*, *Verification* (commands and outcome), *Commit* (hash) or *Stash*.
5. **Prohibitions**: never `completed:` (it's the human approval), never touch `assigned`, `priority`,
   `title`, `tags` or tasks outside the queue; never push/merge; never edit the frontmatter by hand
   (only the `todos ai` commands).
6. **End**: summary per task (review / failed / skipped) with the commit hashes.

If `todos` isn't on the PATH: the skill says so and points to `cargo install --path .`.

### Code changes

1. **`src/task.rs`**
   - `Status::as_yaml()`; `Status::parse` becomes `pub` for the CLI (the CLI handles `none`).
   - `set_status(content, Option<Status>, fb_title, fb_created)` on `set_field`, like
     `set_priority` (single line, re-read check `m.status == status`).
   - `append_report(content, date, text) -> String`: ensures a trailing `\n`, blank line,
     `## AI Report (YYYY-MM-DD)`, blank line, text, trailing `\n`. Doesn't touch the frontmatter.
2. **`src/store.rs`**
   - `Store::set_status(path, Option<Status>)` and `Store::append_report(path, date, text)`
     (via the existing `edit` / `write_atomic`).
   - `Store::find_project(name) -> Option<PathBuf>` (case-insensitive match on `projects()`).
   - `Store::ai_queue(project) -> Vec<AiTask>` with selection, topological order and `blocked_by`
     as above. `AiTask { entry: TaskEntry, blocked_by: Vec<String> }`.
   - `Store::is_task_file(path)`: inside the root, in a project folder, not in `NOTES/`.
3. **`src/cli.rs`** (new, exported in `lib.rs`): argument parsing and formatting,
   with injected `impl Read`/`impl Write` for tests; today's date passed as a parameter.
4. **`src/main.rs`**: dispatch on `ai` before starting the TUI.
5. **`skills/todos/SKILL.md`** (new).
6. **README**: updated "AI agents" section (`todos ai` commands, skill installation,
   `/todos XYZ` flow, commit/stash, report).

## Verification

- `cargo test`: unit tests for `set_status` (add, replace, clear, other bytes
  unchanged), `append_report` (with/without trailing `\n`, file without frontmatter),
  `ai_queue` (AI/completed/review/notes filter, topological order, `blocked_by`, letter case),
  `cli` (YAML output of `list`, errors: missing project, file outside the root, note, invalid
  status) using `testutil`.
- Manual with a temporary `TODOS_DIR`: `cargo run -- ai list Test`, `ai status … working`,
  `echo "done" | cargo run -- ai report …`, check the files; with the TUI open on that
  `TODOS_DIR` the task moves to `IN PROGRESS` / `TO TEST` in real time.
- End-to-end: `cargo install --path .`, symlink of the skill, in a test repo a simple task
  assigned to AI (e.g. "add a HELLO.md file"), `/todos <project>`: list
  shown and confirmed, commit created, report in the file, `status: review`.
