# TODOS

A terminal app for managing to-do lists across several projects on macOS.

Tasks are plain markdown files in `~/.TODOS`, one folder per project. You can edit them from
the app or by hand (Finder, Sublime Text, the shell); the app picks up changes on disk
immediately, without a restart. The interface labels are in Italian.

## Requirements

- macOS (deleted items go to the macOS Trash; tasks open in Sublime Text)
- Rust toolchain (stable), installed via [rustup](https://rustup.rs)
- Sublime Text, only for opening tasks with `⏎`

## Install / deploy

From the repository root:

```sh
cargo install --path .
```

This builds a release binary and copies it to `~/.cargo/bin/todos`. Make sure `~/.cargo/bin`
is on your `PATH` (rustup adds it by default; otherwise run `. "$HOME/.cargo/env"`).

To deploy a new version after pulling or changing the code, run the same command again: it
replaces the installed binary. Quit and restart any running `todos` to use the new version.

To run without installing, use `cargo run`. To run the tests, use `cargo test`.

## Usage

```sh
todos
```

On first launch the app creates `~/.TODOS` and the default project `~/.TODOS/General`.
To use a different folder, set `TODOS_DIR`:

```sh
TODOS_DIR=~/work-todos todos
```

### Layout

```
┌ Progetti ──────┐┌ General ──────────────────────────────┐
│> General  2/3  ││  HIGH                                 │
│  DNNR     5/13 ││> [ ] Torta margherita  #casa          │
│                ││  MEDIUM                               │
│                ││  [ ] Comprare gatto  #gatto           │
│                ││    [ ] Sfamare gatto                  │
└────────────────┘└───────────────────────────────────────┘
┌ torta-margherita.md ────────────────────────────────────┐
│---                                                      │
│title: Torta margherita                                  │
│...                                                      │
└─────────────────────────────────────────────────────────┘
 status line
 key help for the focused panel
```

- **Progetti** (projects): each project with its `open/total` task count. `General` is always first.
- **Tasks**: the selected project's tasks, grouped by priority (`HIGH`, `MEDIUM`, `LOW`), then
  the AI groups (`CODA AI`, `IN LAVORAZIONE`, `DA TESTARE`, see [AI agents](#ai-agents)), then
  the project's notes under `NOTE` (no checkbox), then completed tasks at the bottom under
  `COMPLETATI`. Tags appear as `#tag`.
- **Preview**: the raw content of the selected task or note file.

### Keys

| Key | Action |
|---|---|
| `h` `j` `k` `l` / arrows | Move between panels (`h`/`l`) and within a list (`j`/`k`); scroll in the preview |
| `esc` / `backspace` | Go back one panel |
| `⏎` | On a project: open its tasks. On a task: open the file in Sublime Text |
| `space` | Mark the task completed / not completed |
| `p` | Cycle priority: MEDIUM → HIGH → LOW → MEDIUM |
| `x` | Add / remove the `AI` tag: queue the task for Claude |
| `X` (shift-x) | Start Claude on the selected AI task (asks for `y` if it is already running) |
| `r` | Rename the selected task or note (changes `title:` only; the file name stays the same) |
| `n` | New project (in the projects panel) or new task (elsewhere) |
| `N` (shift-n) | New subtask of the selected task (tasks and preview panels) |
| `A` (shift-a) | New note in the selected project |
| `a` | Show / hide notes (for this session only) |
| `d` | Move the project, task or note to the Trash (asks for `y` to confirm) |
| `c` | Show / hide completed tasks (for this session only) |
| `q` | Quit |

Nothing is ever deleted permanently: `d` moves files and folders to the macOS Trash.

## Task file format

A project is any non-hidden folder directly inside `~/.TODOS`; a task is any non-hidden `.md`
file directly inside a project folder.

```markdown
---
title: accarezzare gatto
created: 2026-12-10
completed:
tags: [gatto]
priority: high
depends_on: [comprare-gatto.md]
---

Free markdown body.
```

| Field | Value | If missing or empty |
|---|---|---|
| `title` | text | file name without `.md` |
| `created` | date `YYYY-MM-DD` | file creation date |
| `completed` | date `YYYY-MM-DD`, or empty | not completed (any non-empty value counts as completed) |
| `tags` | list, or comma-separated text | no tags |
| `priority` | `high` / `medium` / `low` | `medium` |
| `depends_on` (or `depends on`) | file names of tasks in the same project; `.md` is optional | no dependencies |
| `status` | `working` / `review` / `failed` (set by the AI agent) | no status |
| `ai_branch` | git branch with the AI agent's work (set by the agent) | none |

Other fields are allowed and kept untouched. A file without frontmatter is still a task; the
defaults above apply. If the YAML is invalid, the task shows a `⚠` and can't be completed or
re-prioritised from the app until you fix the file.

When the app changes a task it rewrites only the `completed:` or `priority:` line and leaves
every other byte of the file as it was.

### Dependencies

A task listed in another task's `depends_on` is its requirement. In the task list, the tasks
that depend on a requirement are shown indented under it:

```
[ ] Comprare gatto
    [ ] coccolare gatto
    [ ] Sfamare gatto
```

- A task with two requirements appears under both.
- Dependents stay under their requirement even when it is completed. If completed tasks are
  hidden with `c`, they return to their own priority group.
- Dependencies never block completing a task.
- `N` creates a subtask: a new task with `depends_on: ['<selected task file>']`, shown
  under the selected task. Otherwise `depends_on` is edited by hand.

## Notes

Notes are markdown files that don't need to be completed. They live in the `NOTES` subfolder
of a project:

```
~/.TODOS/Gatto/
  comprare-gatto.md
  sfamare-gatto.md
  NOTES/
    razze-di-gatti.md
```

```markdown
---
title: Razze di gatti
created: 2026-12-10
tags: []
---

Free markdown body.
```

- Any non-hidden `.md` file directly inside `NOTES/` is a note. `title`, `created` and `tags`
  work as for tasks. `completed`, `priority` and `depends_on` are ignored.
- Notes are listed alphabetically by title. They don't count in a project's `open/total`.
- `⏎`, `r` and `d` work on notes. `space`, `p` and `N` don't.
- `A` creates the note file (and the `NOTES` folder if it doesn't exist). The file name comes
  from the title, the same way as for tasks.

## AI agents

Claude Code can work on tasks by itself, one git worktree per task. It needs the `claude` CLI
on your `PATH`.

1. Configure the project once with a hidden `.project.yml` in its folder:

   ```yaml
   repo: ~/projects/TODOS            # required: the git repository to work on
   base: main                        # optional: branch the work starts from (default: HEAD)
   max_budget_usd: 5                 # optional: spending cap per run (default 5)
   allowed_tools: ["Bash(cargo:*)"]  # optional: extra tools Claude may use without asking
   ```

2. Press `x` on a task to tag it `AI`: it moves to `CODA AI`. Claude only works on tasks
   with this tag.
3. Press `X` to start Claude. The task moves to `IN LAVORAZIONE` (`⟳`). The app runs
   `todos agent-run <task>` in the background, which keeps going if you quit the app.
   Claude works in `~/.cache/todos/worktrees/<project>/<task>` on branch `ai/<task>` and
   commits there. Only one agent runs on a task at a time: pressing `X` again while it runs
   only shows a message.
4. When Claude finishes, its final answer is appended to the task as a `## Report AI` section
   (what it did, what is missing, decisions taken) and the task moves to `DA TESTARE`. If the
   run fails, the task is marked `✗`. The log is in `~/.cache/todos/logs/<project>-<task>.log`.
5. Review the branch, merge it yourself, then complete the task with `space`. To run Claude
   again, press `X`. If a run was interrupted (for example by a reboot) the task stays in
   `IN LAVORAZIONE`; `X` asks for `y` and starts it again.

Claude only works on the task you started, and only inside its worktree:

- `todos agent-run` accepts only a task file directly inside a project folder of `~/.TODOS`
  (not a note, not a file elsewhere) that has the `AI` tag.
- Claude gets the task's text in its prompt and has no access to `~/.TODOS`: it can't read or
  change other tasks, notes or `.project.yml`. Only `todos` writes the task file.
- It runs with `--permission-mode acceptEdits` in the worktree, without your user settings
  (`--setting-sources project`: no global permissions, hooks or plugins) and without MCP
  servers. It may only run `git add/commit/status/diff/log` plus your `allowed_tools`;
  `git push/merge/rebase/checkout/switch/worktree/branch` are always denied.

The instructions Claude follows are in `~/.TODOS/AGENTS.md`, created on the first run. Edit
it to change how agents work; the app never overwrites it.

A task with `status: review` (set by hand) also shows under `DA TESTARE`, so the group works
for human tasks too.
