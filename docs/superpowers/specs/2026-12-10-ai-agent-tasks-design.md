# Claude works autonomously on tasks tagged `AI`

## Context

The task `~/.TODOS/TODOS/tasto-per-assegnare-a-claude-un-task.md` asks that Claude be able to pick up
and complete on its own the tasks marked `AI`, leaving a report and putting the task in
"to test" while it waits for human approval. The queues (Claude's work, human approval)
must be visible in the TUI.

Decisions made with the user:
- **Trigger from the TUI**: `x` adds/removes the `AI` tag (= queue), `X` starts Claude.
- **Isolation**: each task runs in a git worktree on branch `ai/<slug>`; merging is up to the human.
- **Project repo**: hidden file `~/.TODOS/<project>/.project.yml` with `repo:`.
- **Status**: new `status:` field (`working` | `review` | `failed`); `completed:` stays
  the human approval. This also solves the "to test tag" task.

## Design

### Flow
```
x  → tags: [..., AI]                         (AI QUEUE)
X  → spawn detached `todos agent-run <task>`  
       ├─ status: working, ai_branch: ai/<slug>   (IN PROGRESS)
       ├─ git worktree add ~/.cache/todos/worktrees/<project>/<slug> -b ai/<slug>  (reused if it exists)
       ├─ claude -p <prompt> (cwd = worktree) > ~/.cache/todos/logs/<project>-<slug>.log
       │    Claude: receives AGENTS.md + the task text in the prompt, implements, commits on the
       │    branch; agent-run appends its final answer (the report) to the task
       │    (update: Claude has no access to ~/.TODOS, lock for a single agent per task)
       └─ exit 0 → status: review (TO TEST)  |  exit ≠ 0 → status: failed
space → completed: <date>  (human approval, as today)
```
The existing watcher reloads the TUI on every change to the file (live status and report).
`agent-run` is a separate process: it survives closing the TUI, and if the TUI is closed the
status is updated anyway. Only `agent-run` writes the frontmatter, Claude writes only in the body.

### Components

1. **`src/task.rs`**: `Status` enum (`Working`/`Review`/`Failed`, case-insensitive parse,
   unknown = none) in `Meta.status`; `set_status(content, Option<Status>, ..)`,
   `set_tags(content, &[String], ..)` and `set_ai_branch` built on the existing `set_field`
   (single-line edit and re-read check). Multi-line block-style tags end up in `UnsafeEdit`,
   which is shown as an error: acceptable.
2. **`src/store.rs`**: `toggle_tag(path, "AI")`, `set_status`, `set_ai_branch` (like
   `set_priority`, with `write_atomic`); `project_config(project) -> Result<ProjectConfig>` that
   reads `.project.yml`:
   ```yaml
   repo: ~/projects/TODOS          # required for X
   base: main                      # optional, default = HEAD of the repo
   max_budget_usd: 5               # optional, default 5
   allowed_tools: ["Bash(cargo:*)", "Bash(git:*)"]   # optional, added to the defaults
   ```
   `TaskEntry` gets `status` and `ai_branch`.
3. **`src/agent.rs`** (new): `agent-run` logic, with testable pure parts:
   `build_prompt(task, config, paths)`, `claude_args(config, paths)` (`-p`,
   `--permission-mode acceptEdits`, `--add-dir <project dir>`, `--allowedTools ...`,
   `--max-budget-usd`), `worktree_path/branch_name(slug)`, and `run(store, task, runner)` with a
   `Runner` trait (git + claude) so it can be tested with a fake. Creates `~/.TODOS/AGENTS.md` from
   the embedded default (`include_str!("../assets/AGENTS.md")`) if missing and never overwrites
   it: the user can customise it.
4. **`assets/AGENTS.md`** (new): instructions for the agent. Work only on this task, in the
   worktree. Run the project's tests. Commit on the branch. Append to the task
   `## AI Report (YYYY-MM-DD)` with the sections *Implementation*, *Missing parts*,
   *Decisions made* and *Branch*. Don't edit the frontmatter and don't merge or push. If
   blocked, write the report with the missing parts and exit normally.
5. **`src/main.rs`**: if `args[1] == "agent-run"` → `agent::run(...)`, without the TUI. `X` starts
   `current_exe() agent-run <path>` with `process_group(0)` and null stdio.
6. **`src/app.rs`**: `x` → toggles the `AI` tag. `X` → without `.project.yml`/`repo` shows a
   status error; if the task is `working` asks for `y` confirmation ("already in progress,
   restart?", for interrupted runs); otherwise starts it. The spawn goes through an injected trait
   like `Opener` (e.g. `Launcher`), so tests don't launch processes.
7. **`src/ui.rs`** + sorting: a `group(task)` function shared by sorting and rendering.
   Order: `HIGH`, `MEDIUM`, `LOW`, `AI QUEUE` (AI tag, no status, open), `IN PROGRESS`,
   `TO TEST` (`review`, plus `failed` with a `✗` marker), `NOTES`, `COMPLETED` (completed
   wins over status). Nesting by `depends_on` stays as it is. Update the help for `x`/`X`.
8. **README**: `status` field, `.project.yml`, `x`/`X` keys, AGENTS.md, review/merge flow.

### Errors
- Missing config/repo, or the repo isn't a git repo → message in the status line, no
  spawn.
- `git worktree add` fails → `status: failed`, with the error in the log.
- `agent-run` killed (reboot) → the task stays `working`: `X` asks for confirmation and restarts,
  the worktree is reused.

## Implementation

0. Save this design as a spec in `docs/superpowers/specs/2026-12-10-ai-agent-tasks-design.md`
   and commit it; then a detailed plan with writing-plans.
1. TDD for steps 1→7 above, in order (`task` → `store` → `agent` → `app`/`ui` → `main`).

Main files: `src/task.rs`, `src/store.rs`, `src/agent.rs` (new), `src/app.rs`,
`src/ui.rs`, `src/main.rs`, `src/lib.rs`, `assets/AGENTS.md` (new), `README.md`.
Reuse: `task::set_field`/`replace_line`, `store::write_atomic`, `store::load_task`,
the `Opener` injection pattern, `testutil.rs`.

## Verification

- `cargo test`: parsing of `status`, `set_status`/`set_tags` (round-trip, unchanged bytes),
  grouping/order of the new groups, `x`/`X` with a fake launcher, `agent::run` with a fake
  runner (exit 0 → review, ≠0 → failed, already existing worktree).
- Manual E2E: `TODOS_DIR=/tmp/td`, a project with `.project.yml` pointing to a test git
  repo, a task "add a hello.txt file". `x` → AI QUEUE, `X` → IN PROGRESS →
  TO TEST, report in the preview, branch `ai/<slug>` with the commit, log in
  `~/.cache/todos/logs/`. Use `max_budget_usd: 1`.
