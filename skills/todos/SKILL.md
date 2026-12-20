---
name: todos
description: Work on the tasks of the TODOS app (~/.TODOS) that are assigned to AI in a project, inside the current repo, and create or edit tasks in a project. Use it when the user writes "/todos XYZ", "work on project XYZ", "do the AI tasks of XYZ", asks to implement the tasks assigned to AI, asks to add/create a task (todo) in a TODOS project, or asks to change a task's text, title, priority, tags, assignees or dependencies.
argument-hint: <project>
allowed-tools: Bash(todos ai:*)
---

# Working on TODOS tasks assigned to AI

Tasks are markdown files in `~/.TODOS/<project>/` (or `$TODOS_DIR/<project>/`) with a YAML
frontmatter. The user manages them with the `todos` TUI, which refreshes by itself when the files
change. You work **in the repository of the current directory** and read/write tasks **only**
with the `todos ai …` commands:

| Command | Use |
|---|---|
| `todos ai projects` | project names |
| `todos ai list <project>` | AI queue as YAML: open tasks whose `assigned` contains `AI`, not in `review`, already ordered (requirements first). Fields: `file`, `title`, `priority`, `status`, `depends_on`, `blocked_by` |
| `todos ai status <file> working\|review\|failed` | updates `status:` (the TUI shows it next to the assignee: `(working)`, `(ready)`, `(failed)`) |
| `todos ai report <file>` | appends stdin to the end of the task under `## AI Report (date)` |
| `todos ai create <project> <title> [--description <text>] [--parent <file>]` | creates a new task with `author: AI` in the frontmatter; the description becomes its body; `--parent` (path or file name in the project) makes it a child of that task. Prints the new file's path |
| `todos ai body <file>` | replaces the whole body (everything after the frontmatter) with stdin; the frontmatter is untouched |
| `todos ai set <file> <field> <value>` | rewrites one frontmatter field: `title`, `priority` (`high`\|`medium`\|`low`), `status`, `tags`, `assigned`, `depends_on`. Lists are comma-separated (`""` empties them) and **replace** the current value; `depends_on` takes file names of tasks in the same project |

If `todos` is not on the PATH, stop and tell the user to install it with
`cargo install --path .` from the TODOS app repository.

If the user asks to **create** tasks (not to work on the queue), go straight to
[Creating tasks](#creating-tasks); to **edit** existing tasks, to [Editing tasks](#editing-tasks).

## 1. Find the queue

- Project = `$ARGUMENTS`; if empty, the name of the current directory.
- `todos ai list <project>`. If the project doesn't exist: show `todos ai projects` and ask
  which one to use.
- Empty queue → say so and stop.

## 2. Ask for confirmation (mandatory)

Show a table: no., title, priority, status (`—`, `working` = interrupted run,
`failed` = new attempt), blocked by. Also point out:
- tasks with a non-empty `blocked_by`: they will be skipped;
- whether `git status --porcelain` is not empty (you work on each task with a separate commit, so
  changes already present would end up in your commits).

**Wait for the user's OK before touching anything.** The user may exclude tasks or
change the order.

## 3. For each confirmed task, in order

1. If `blocked_by` is not empty (or a requirement failed in this run): skip it, don't
   change its status.
2. `todos ai status <file> working`
3. Read the task file (Read). The title and the body are the specification; previous AI
   reports in the body explain the attempts already made. Also read the notes in
   `<project>/NOTES/` if the task mentions them. If the specification is ambiguous, make the most
   reasonable decision and write it down in the report: don't stop to ask.
4. Implement it in the current repo, following the project's conventions (CLAUDE.md, README).
5. Verify: run the project's build and tests.
6. **Succeeded** → `git add` the touched files and `git commit` with a message in the repo's
   style that mentions the task title. Then the report (below), then
   `todos ai status <file> review`.
7. **Failed** (blocked, red tests, impossible specification) → set the work aside
   with `git stash push -u -m "todos: <file-name-without-.md>"` (so the next task starts from
   a clean tree), write the report with the reason and the stash name, then
   `todos ai status <file> failed`. Move on to the next task.

## 4. Report

Write it in English with a heredoc, without the heading (the command adds it):

```sh
todos ai report "<file>" <<'EOF'
### Implementation
What was done, main files touched.

### Decisions made
Non-obvious choices and why.

### Missing parts
What is left to do or to check by hand ("none" if complete).

### Verification
Commands run and their result.

### Commit
<short hash> <message>   (or: ### Stash  todos: <name>)
EOF
```

## Creating tasks

Create a task only when the user asks for it, or after their OK on follow-up tasks you propose
(see [End](#5-end)). Project = the one the user names, otherwise `$ARGUMENTS`, otherwise the
name of the current directory; check it with `todos ai projects`.

```sh
todos ai create "<project>" "<title>" --description "$(cat <<'EOF'
What to do and why, acceptance criteria, relevant files or links.
EOF
)"
```

- Title: short and imperative (it also becomes the file name).
- Description (`--description`, optional but recommended): the task body, in the user's
  language, self-contained, so that whoever picks the task up (you in a later run, or a person)
  doesn't need this conversation. Multi-line text is fine (use the `$(cat <<'EOF' … EOF)` form
  above). Use the user's text as is if they dictated it.
- **Child task** (subtask): add `--parent <file>`, where `<file>` is the parent's path or its
  file name in the same project (e.g. `--parent fix-login.md`). The child gets
  `depends_on: ['<parent file>']`, exactly like `N` in the TUI. If the user names the parent by
  title, find its file with `grep -H '^title:' "${TODOS_DIR:-$HOME/.TODOS}/<project>"/*.md`;
  if more than one task matches, ask which one. The parent must be a task (not a note) of the
  same project.
- The command sets `author: AI` by itself. Don't assign the task, don't set priority or tags:
  the user does that in the TUI. If it matters, suggest them in the description or in your
  reply.
- Reply with the created file's path(s).

## Editing tasks

Edit a task only when the user asks for it (or after their OK on a change you propose).
Find the file like a parent in [Creating tasks](#creating-tasks) (by title with `grep -H '^title:'`;
ask if more than one matches), and **Read it first**.

- **Body** (the specification): write the complete new body, not a diff. Keep what the user
  didn't ask to change, in particular the previous `## AI Report (…)` sections: they are the
  history of the attempts.

  ```sh
  todos ai body "<file>" <<'EOF'
  The new body, in the user's language.

  ## AI Report (2026-12-15)
  …previous reports kept as they were…
  EOF
  ```

- **Frontmatter**: one `todos ai set` per field.

  ```sh
  todos ai set "<file>" title "Shorter title"
  todos ai set "<file>" priority high
  todos ai set "<file>" tags "backend, urgent"     # replaces the whole list
  todos ai set "<file>" assigned "AI, alice"
  todos ai set "<file>" depends_on "a.md, b.md"    # "" removes all dependencies
  ```

  To add or remove a single item of a list, read the current value from the file and pass the
  full new list. The title changes but the file name doesn't, so `depends_on` references stay
  valid. `completed` can't be set (completing is the user's approval), nor `created`/`author`.
- If a command fails with `invalid YAML` or `can't edit … without risking corrupting the file`,
  don't fix the file by hand: tell the user to fix the frontmatter.
- Reply with what you changed, per file.

## Rules

- Work **only** on the tasks returned by `todos ai list` and confirmed.
- Never write `completed:`: completing the task is the user's approval.
- Never edit task files by hand (neither the frontmatter nor the body): use only the
  `todos ai …` commands. Never create task files by hand: use `todos ai create`.
- While working on the queue, record your work only with `todos ai status` and
  `todos ai report`: don't rewrite the body, title, priority, assignees or dependencies of the
  tasks you are implementing. `todos ai body`/`set` are for edits the user asked for.
- No `git push`, merge, rebase or branch switches.
- Every task you put in `working` must end up in `review` or `failed` before you
  stop, even if you interrupt the run.

## 5. End

Summary per task: `review` (with the commit hash), `failed` (with reason and stash) or skipped
(with reason). If the work revealed follow-up work (the "Missing parts" of the reports, bugs
found along the way), list it and offer to create it as new tasks; create them only after the
user's OK. Remind the user that tasks marked `(ready)` are approved in the TUI with
`space`.
