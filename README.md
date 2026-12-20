# TODOS

A terminal app for managing to-do lists across several projects on macOS.

Tasks are plain markdown files in `~/.TODOS`, one folder per project. You can edit them from
the app or by hand (Finder, Sublime Text, the shell); the app picks up changes on disk
immediately, without a restart.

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
┌ Projects ──────┐┌ General ──────────────────────────────┐
│> General  2/3  ││  HIGH                                 │
│  DNNR     5/13 ││> [ ] Sponge cake  #home               │
│                ││  MEDIUM                               │
│                ││  [ ] Buy a cat  #cat                  │
│                ││    [ ] Feed the cat                   │
└────────────────┘└───────────────────────────────────────┘
┌ sponge-cake.md ─────────────────────────────────────────┐
│---                                                      │
│title: Sponge cake                                       │
│...                                                      │
└─────────────────────────────────────────────────────────┘
 status line
 key help for the focused panel
```

- **Projects**: each project with its `open/total` task count. `General` is always first.
- **Tasks**: the selected project's tasks, grouped by priority (`HIGH`, `MEDIUM`, `LOW`), then
  the project's notes under `NOTES` (no checkbox), then completed tasks at the bottom under
  `COMPLETED`. Each task and note shows its tags after the title as `#tag` (e.g. `#cat`),
  then whoever it is assigned to as `@name` (e.g. `@alice`, `@AI`), then its work status, if
  any (`(working)`, `(ready)`, `(failed)`, see [AI agents](#ai-agents)).
- **Preview**: the raw content of the selected task or note file.

### Keys

| Key | Action |
|---|---|
| `h` `j` `k` `l` / arrows | Move between panels (`h`/`l`) and within a list (`j`/`k`); scroll in the preview |
| `esc` / `backspace` | Go back one panel |
| `⏎` | On a project: open its tasks. On a task: open the file in Sublime Text |
| `space` | Mark the task completed / not completed |
| `p` | Cycle priority: MEDIUM → HIGH → LOW → MEDIUM |
| `x` | Assign to / unassign from `AI` in `assigned:` (the task stays in its group) |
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
title: pet the cat
created: 2026-12-10
completed:
tags: [cat]
priority: high
depends_on: [buy-cat.md]
---

Free markdown body.
```

| Field | Value | If missing or empty |
|---|---|---|
| `title` | text | file name without `.md` |
| `created` | date `YYYY-MM-DD` | file creation date |
| `completed` | date `YYYY-MM-DD`, or empty | not completed (any non-empty value counts as completed) |
| `tags` | list, or comma-separated text | no tags |
| `assigned` | list, or comma-separated text; shown as `@name` | nobody |
| `priority` | `high` / `medium` / `low` | `medium` |
| `depends_on` (or `depends on`) | file names of tasks in the same project; `.md` is optional | no dependencies |
| `status` | `working` / `review` / `failed`, written by whoever works on the task; the app only reads it | no status |

Other fields are allowed and kept untouched. A file without frontmatter is still a task; the
defaults above apply. If the YAML is invalid, the task shows a `⚠` and can't be completed or
re-prioritised from the app until you fix the file.

When the app changes a task it rewrites only the `completed:` or `priority:` line and leaves
every other byte of the file as it was.

### Dependencies

A task listed in another task's `depends_on` is its requirement. In the task list, the tasks
that depend on a requirement are shown indented under it:

```
[ ] Buy a cat
    [ ] Cuddle the cat
    [ ] Feed the cat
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
~/.TODOS/Cat/
  buy-cat.md
  feed-cat.md
  NOTES/
    cat-breeds.md
```

```markdown
---
title: Cat breeds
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

The TUI only assigns tasks; it doesn't start any agent. An agent (for example Claude Code
running in the project's repository) works on the tasks assigned to it and records its
progress in the task file:

1. Press `x` on a task to assign it to `AI` (`assigned: [AI]`, shown as `@AI`). An `AI` tag in
   `tags:` doesn't count as an assignment.
2. The agent writes `status: working` while it works on the task: the row shows
   `@AI (working)`.
3. When it is done, the agent writes `status: review` and appends a report to the task body:
   the row shows `@AI (ready)`. `status: failed` shows `@AI (failed)`.
4. You review the work and complete the task with `space`: it moves to `COMPLETED` and keeps
   its `(ready)` marker.

The status never moves a task: it stays in its priority group, among the other things to do.
`status` works for human tasks too: set `status: review` by hand to mark a task `(ready)`.

### Commands for agents

With arguments, `todos` runs a command instead of the TUI (same `TODOS_DIR`):

| Command | Effect |
|---|---|
| `todos ai projects` | Print project names, one per line |
| `todos ai list <project>` | Print the project's AI queue as YAML (project name is case-insensitive) |
| `todos ai status <file> <working\|review\|failed\|none>` | Rewrite only the `status:` line (`none` empties it) |
| `todos ai report <file>` | Append stdin to the task body under `## AI Report (YYYY-MM-DD)` |
| `todos ai body <file>` | Replace the task body (everything after the frontmatter) with stdin; the frontmatter is left untouched |
| `todos ai set <file> <field> <value>` | Rewrite only that frontmatter line. Fields: `title`, `priority` (`high\|medium\|low`), `status` (like `todos ai status`), `tags`, `assigned`, `depends_on` (comma-separated, `""` empties the list; `depends_on` takes file names of tasks in the same project). `completed` is refused |
| `todos ai create <project> <title> [--description <text>] [--parent <file>]` | Create a task with `author: AI` in its frontmatter and the description as its body; with `--parent` (a path, or a file name in the project) it's a subtask (`depends_on: ['<file>']`, like `N` in the TUI). Print its path |

The AI queue holds the open tasks assigned to `AI` whose status isn't `review` (so `working`
from an interrupted run and `failed` are retried). Requirements come before the tasks that
depend on them; otherwise the order is the TUI's. `blocked_by` lists the open requirements
the agent can't do in this run (not in the queue, or blocked themselves); a requirement in
`review` counts as done. Tasks with invalid YAML are skipped with a warning on stderr.

`status` and `report` only accept task files inside `TODOS_DIR` (not notes).

### Claude Code skill

[`skills/todos/SKILL.md`](skills/todos/SKILL.md) teaches Claude Code to work through a
project's AI queue. Install it once for all repositories:

```sh
ln -s "$PWD/skills/todos" ~/.claude/skills/todos
```

Then start Claude Code in the project's repository and type `/todos <project>` (or "work on
project <project>"; without a name it uses the current directory's name). Claude:

1. shows the queue and waits for your confirmation;
2. for each task, sets `working`, implements it, runs the project's build and tests;
3. on success makes one commit per task on the current branch (no push or merge), appends a
   report (implementation, decisions, missing parts, verification, commit) and sets `review`;
4. on failure stashes its changes as `todos: <task file>`, appends a report with the reason
   and sets `failed`.

It never sets `completed:`: approving the work stays with you.
