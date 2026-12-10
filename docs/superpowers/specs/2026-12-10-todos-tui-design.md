# TODOS — a TUI to manage the TODOs of several projects

Date: 2026-12-10
Status: approved in brainstorming, waiting for spec review

## Goal

A local tool for macOS, written in Rust, to manage the TODOs of several projects.
The data are markdown files in `~/.TODOS`, editable both from the app and by hand
(Finder, Sublime Text, shell). The disk is the single source of truth.

### Success criteria

- At startup you see the list of projects with their number of tasks.
- You select a project, read a task in the preview, check it as completed and open it in Sublime Text.
- You create and delete projects and tasks from the app.
- Files and folders created or edited by hand show up in the app without restarting it.
- The app never corrupts a hand-written file.

### Out of scope (v1)

Filters or search by tag, configurable sorting, syncing, priorities/due dates,
subfolders inside a project, configurable editor, `.app` packaging.

## On-disk data model

```
~/.TODOS/
  General/
    sponge-cake.md
  DNNR/
    ...
```

- **Project** = every non-hidden folder directly under `~/.TODOS`.
- **Task** = every non-hidden `*.md` file directly inside a project folder.
  Subfolders (except `NOTES`) and other files are ignored.
- **Note** = every non-hidden `*.md` file directly inside `<project>/NOTES/`. It has the same
  format as a task, but it can't be completed: `completed`, `priority` and `depends_on` are ignored.
  Notes don't count in the projects' `open/total` counts.
- On first start `~/.TODOS` and `~/.TODOS/General` are created, if missing.

### Task format

```markdown
---
title: Sponge cake
created: 2026-12-10
completed:
tags: []
---

Free markdown body.
```

| Field | Type | If missing / empty |
|---|---|---|
| `title` | string | file name without `.md` |
| `created` | date `YYYY-MM-DD` | file creation date (fallback: mtime) |
| `completed` | date `YYYY-MM-DD` or empty | not completed; any non-empty value = completed |
| `tags` | list of strings | empty list |
| `priority` | `high` / `medium` / `low` (case-insensitive) | `medium`; also if empty or unknown |
| `depends_on` (also `depends on`) | list of file names in the same project (`.md` optional), or a comma-separated string | no requirements; names with `/`, starting with `.` or of non-existent files are ignored |

Other YAML fields are allowed: ignored when reading, preserved when writing.

The frontmatter is present if the file starts with a `---` line and has a second closing `---`
line. Otherwise the whole file is body.

### Tolerant reading

- **No frontmatter:** all the defaults in the table apply.
- **Invalid YAML:** the task is shown with the file name and a `⚠` marker.
  Checking is disabled on that task (the status line explains why). Opening
  in Sublime and deleting work.

### Surgical writing

- **Priority (`p` key):** replaces only the `priority:` line with `priority: high|medium|low`
  (lowercase), or adds it before the closing `---`. The same rules as for checking apply.
  Tasks created by the app have no `priority:` line, because the field is implicit.
- **Rename (`r` key):** replaces only the `title:` line (quoted if needed), or
  adds it. The same rules as for checking apply. The file name doesn't change, so the `depends_on`
  entries that reference it stay valid.
- **Check as completed:** sets `completed: <today>`. **Uncheck:** sets `completed:`.
- Only the `completed:` line of the frontmatter is edited. If missing, it is added before
  the closing `---`. If there is no frontmatter, one is added at the top of the file
  (`title` from the file name, `created` from the default, `completed`, `tags: []`) and the
  existing body stays unchanged.
- Every byte outside the `completed:` line stays identical.
- Writes are atomic: a temporary file in the same folder, then `rename`.

### Creation

- **Task:** the slug derives from the title. It is lowercased, accents are transliterated
  to ASCII (`è→e`) and every run of non-`[a-z0-9]` characters becomes `-`; then leading
  and trailing `-` are removed. If the slug is empty, the title is rejected. If the file already
  exists, `-2`, `-3`, … are appended. The file holds the frontmatter with `title` (original
  title), `created` (today), empty `completed`, `tags: []` and no body.
- **Note (`A` key):** same slug and same rules as tasks, in the `<project>/NOTES/` folder,
  created if missing. The frontmatter has `title`, `created` and `tags: []`, without `completed:`.
- **Project:** the folder name is the entered text, after trimming. Names that are empty,
  contain `/`, start with `.` or already exist are rejected.

### Deletion

Tasks and projects are moved to the macOS Trash (`trash` crate), never deleted
permanently. A `y/n` confirmation is always required.

## Interface (TUI)

The terminal runs full screen (ratatui + crossterm). There is a single three-panel view.
At the bottom there is a status line for confirmations and errors, which clears on the next key, and a
help line with the keys of the active panel.

```
┌ Projects ──────┐┌ General ──────────────────────────────┐
│> General  2/3  ││  HIGH                                 │   40% of the height
│  DNNR     5/13 ││> [ ] Sponge cake  #home               │   columns 30% / 70%
│  HACCP    0/9  ││  MEDIUM                               │
│                ││  [ ] buy cat food  #cat               │
└────────────────┘└───────────────────────────────────────┘
┌ sponge-cake.md ─────────────────────────────────────────┐
│---                                                      │
│title: Sponge cake                                       │   60% of the height
│...                                                      │
└─────────────────────────────────────────────────────────┘
 status line
 hjkl navigate  ␣ complete  p priority  r rename  ⏎ open  n new  N subtask  d delete  c hide completed  q quit
```

### Focus and navigation

- The focus is always on one panel, which has a highlighted border. At startup it's on Projects.
- `l`/`→` moves the focus forward (Projects → Tasks → Preview). `h`/`←` moves it back.
  `esc`/`backspace` also go back one panel. The Preview takes the focus only
  if a task is selected.
- `j`/`k` and `↓`/`↑` move the selection in the focused list. In the Preview they scroll
  the text, which stops when the last line of the file reaches the top of the panel.
- Every panel always shows its selection (`> `), but it is reversed only where the focus is.
- `c` shows or hides completed tasks, from any panel. It lasts for the session only; at startup
  completed tasks are visible.
- `a` shows or hides notes, from any panel, with the same rules as `c`. At startup
  notes are visible.
- `A` (shift-a) opens the inline input `New note:`, from any panel, and creates a note in the selected
  project. The selection goes to the new note; if notes were hidden they become visible again.
- `q` quits.

### Projects panel

- Each row shows the name and the `open/total` count.
- The order is alphabetical, case-insensitive, with `General` always first.
- Moving the selection, the Tasks panel immediately shows the tasks of the highlighted project.
- `⏎` is the same as `l`.
- `n` opens the inline input "New project:". `⏎` confirms, `esc` cancels.
- `d` asks `Move "<name>" and N task(s) to the Trash? y/n`.

### Tasks panel

The panel title is the name of the selected project.

- Open tasks are grouped by priority under the `HIGH`, `MEDIUM` and `LOW` headers.
  Completed tasks all go at the bottom, under `COMPLETED`, whatever their priority. Inside each
  group the order is by ascending `created`, then by file name. Empty groups don't show up and
  headers can't be selected.
- The project's notes sit under the `NOTES` header, between open tasks and `COMPLETED` (at the bottom
  if completed tasks are hidden), in alphabetical order of title. They have no `[ ]` checkbox, they
  don't nest and have no subtasks. `space`, `p` and `N` on a note do nothing and the status line
  explains why; `r`, `⏎` and `d` work as on tasks.
- Tags appear as `#tag` after the title, for display only.
- **Requirements (`depends_on`):** a task that requires another visible task doesn't appear at the
  top level but nested under each of its requirements (possibly several times), indented by two spaces
  per level; chains nest on several levels. Only top-level tasks decide the group:
  nested ones follow the parent whatever their priority or state, even when the
  requirement is completed and sits in `COMPLETED`. Children are ordered by `created` and then by file
  name. A task already present among its own ancestors isn't repeated (cycles); if a task is only in a cycle,
  the first one in the normal order becomes a root. The tree is computed on the visible tasks: with `c`, a
  hidden completed requirement releases its dependents, which return to their group. Nested
  rows can be selected and accept all keys; checking is never blocked by requirements.
  The app writes `depends_on` only in subtasks created with `N`; otherwise it's edited by hand.
  Project counts don't change.
- Moving the selection, the Preview immediately shows the file of the highlighted task.
- `space` toggles the completed state (surgical write). The cursor stays on the same row.
- `p` cycles the priority: MEDIUM → HIGH → LOW → MEDIUM. The cursor follows the task into its
  new group. It is disabled on tasks with `⚠`.
- `r` opens the inline input `Rename:` pre-filled with the current title. `⏎` saves and the selection
  stays on the task; an empty title is rejected and the input stays open. `esc` cancels. It is
  disabled on tasks with `⚠`.
- `⏎` runs `open -a "Sublime Text" <path>`. The TUI stays active. If the command fails,
  an error appears in the status line.
- `n` opens the inline input "New task:". `⏎` creates the file and you stay in the list, with the
  selection on the new task. `esc` cancels.
- `N` (shift-n) opens the inline input `New subtask of "<title>":` and creates a subtask of the selected
  task: a new task as with `n`, plus `depends_on: ['<parent file>']`
  (always in single quotes). It appears nested under the parent, with the selection on it
  (on the first occurrence, if the parent appears several times). It also works on tasks with `⚠`.
- `d` asks `Move "<title>" to the Trash? y/n`.

### Preview panel

- The title is the file name (`NOTES/<file>` for notes). The content is the raw file, frontmatter included, with
  word wrapping. Non-UTF-8 bytes appear as `�`.
- Scrolling resets to zero when the selected task changes.
- `space`, `p`, `r`, `⏎`, `n`, `N` and `d` act on the shown task, as in the Tasks panel. After checking,
  the selection stays on that task, instead of on the same row.
- If there is no task the panel shows "No task selected". If the shown task disappears
  and the project has no more tasks, the focus returns to the Tasks panel.

### Auto-reload

A watcher (`notify` + debouncer, ~200 ms) watches `~/.TODOS` recursively.
On every event projects, tasks and preview are reloaded from disk. The selection stays on the
same project and on the same file (by path), even if the order changes, and the preview's scroll
also stays where it was. If the selected item no longer exists, the selection moves
to the closest index. If the open project is deleted while the focus is on Tasks or
Preview, the focus returns to Projects.

## Architecture

A single binary crate `todos`.

| Module | Responsibility | Depends on |
|---|---|---|
| `task` | Parsing of a task file (frontmatter + body) into `Task`; surgical toggle of `completed`; rendering of the file for a new task; slug. Pure functions on strings where possible. | `serde`, YAML crate |
| `store` | Filesystem access with a parametric root: project list and counts, loading the tasks of a project, project/task creation, toggle (read → `task` → atomic write), deletion to the Trash. | `task`, `trash` |
| `tree` | Pure function `nest`: from the sorted tasks to the tree rows (`TaskRow` with a level), with dependents under their requirements (`depends_on`). | `store` |
| `app` | UI state without terminal I/O: focused panel, project and task selection, preview content and scroll, mode (normal / input / confirm), completed filter, status message. `handle_key(KeyEvent) -> Vec<Action>` plus applying the actions through `store`. | `store` |
| `ui` | ratatui rendering functions from `&App` to a frame. | `app`, `ratatui` |
| `main` | Terminal setup and restore (also in the panic hook), event loop on a channel that merges keys and watcher events, running `open`. | everything |

Opening in Sublime goes through a small abstraction (`Opener`), so that the `app`
tests don't start processes.

### Error handling

- There are no `unwrap`/`expect` on I/O. `store` errors (a `thiserror` type) are
  shown in the status line and the app keeps going.
- Fatal errors only at startup (can't create `~/.TODOS`, terminal not available):
  message on stderr and exit code ≠ 0.
- The terminal is always restored on exit, even on panic.

## Tests

- **`task`:** parsing with, without and with a broken frontmatter; defaults; toggle back and forth
  checking that the rest of the file is identical byte by byte; adding `completed:`
  when missing; adding the frontmatter to a file that has none; preserving extra
  fields; slug (accents, symbols, empty).
- **`store`:** on a temporary directory (`tempfile`): project listing and sorting,
  counts, ignored files and folders, creation with collisions, invalid project names,
  task sorting.
- **`app`:** key sequences → expected focus, selection, mode and actions; keeping
  the selection after a reload.
- **`ui`:** rendering of the three panels with `ratatui::backend::TestBackend`.

## Prerequisites

Rust is not installed on the machine: install it with `rustup` (Homebrew is available).
The final binary is installed with `cargo install --path .` and launched with `todos`.
