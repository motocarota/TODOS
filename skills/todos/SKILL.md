---
name: todos
description: Work on the tasks of the TODOS app (~/.TODOS) that are assigned to AI in a project, inside the current repo. Use it when the user writes "/todos XYZ", "work on project XYZ", "do the AI tasks of XYZ" or asks to implement the tasks assigned to AI.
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

If `todos` is not on the PATH, stop and tell the user to install it with
`cargo install --path .` from the TODOS app repository.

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

## Rules

- Work **only** on the tasks returned by `todos ai list` and confirmed.
- Never write `completed:`: completing the task is the user's approval.
- Never edit the frontmatter by hand (neither `assigned`, `priority`, `title`, `tags`,
  `depends_on`): use only `todos ai status` and `todos ai report`. The task body is changed
  only with `todos ai report`.
- No `git push`, merge, rebase or branch switches.
- Every task you put in `working` must end up in `review` or `failed` before you
  stop, even if you interrupt the run.

## 5. End

Summary per task: `review` (with the commit hash), `failed` (with reason and stash) or skipped
(with reason). Remind the user that tasks marked `(ready)` are approved in the TUI with
`space`.
