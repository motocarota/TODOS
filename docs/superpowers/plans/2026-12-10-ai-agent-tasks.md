# AI agent tasks Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans (default) or superpowers:subagent-driven-development to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** From the TUI, `x` queues a task for Claude (tag `AI`) and `X` starts a background
`todos agent-run` that has Claude Code implement the task in a git worktree, append a report to
the task and move it to `DA TESTARE`.

**Architecture:** A new `status:` field (`working`/`review`/`failed`) plus the `AI` tag drive
new list groups. `todos agent-run <task>` is a separate process: it claims the task, creates the
worktree, runs `claude -p` and sets the final status. It is the only writer of the frontmatter;
Claude writes only the report in the body. The TUI starts it through an injected `Launcher`
trait, and the existing file watcher shows progress.

**Tech Stack:** Rust 2021, ratatui 0.30, serde_yaml_ng (`Value` only), chrono, tempfile (tests),
`git`, `claude` CLI.

**Spec:** `docs/superpowers/specs/2026-12-10-ai-agent-tasks-design.md`

## Global Constraints

- UI strings and code comments in Italian; README in English.
- No new crate dependencies.
- Frontmatter edits rewrite exactly one line, through `task::set_field`. A result that doesn't
  re-read as intended is `EditError::UnsafeEdit`, never a corrupted file.
- Worktrees and logs live under `~/.cache/todos/` (or `$XDG_CACHE_HOME/todos/`), never under
  `~/.TODOS`.
- The AI tag is `AI`, matched case-insensitively.
- `claude` is launched with `--permission-mode acceptEdits`, never
  `--dangerously-skip-permissions`. The default budget is 5 USD.
- Run the tests with `cargo test` (lib tests live in `#[cfg(test)] mod tests` inside each file).

## Review Focus

- Tags containing commas, quotes, `#`, `null`, or written as a block list: `x` must round-trip
  exactly or refuse with an error, never corrupt the file (Task 1 tests).
- Task file names that aren't slugs (`Sfamare il Gatto.md`) must still give a valid branch
  (`ai/sfamare-il-gatto`) and worktree path (Task 4 test).
- Re-running a task whose branch exists but whose worktree was deleted must reattach the branch
  instead of failing (Task 4 test).

Deviation from spec: `TaskEntry` gets `status` but not `ai_branch`. Nothing reads the branch
from the entry (it is derived from the file name), so it stays only in the file, for humans.

---

### Task 1: `status`, `ai_branch` and tag edits in `task.rs`

**Files:**
- Modify: `src/task.rs` (`Meta`, `meta_from_mapping`, new `Status`, `set_status`, `set_ai_branch`, `set_tags`, `flow_item`; existing test `parses_full_frontmatter`)

**Interfaces:**
- Produces: `pub enum Status { Working, Review, Failed }` (`Debug, Clone, Copy, PartialEq, Eq, Hash`);
  `Meta.status: Option<Status>`, `Meta.ai_branch: Option<String>`;
  `pub fn set_status(content: &str, status: Option<Status>, fallback_title: &str, fallback_created: NaiveDate) -> Result<String, EditError>`;
  `pub fn set_ai_branch(content: &str, branch: &str, fallback_title: &str, fallback_created: NaiveDate) -> Result<String, EditError>`;
  `pub fn set_tags(content: &str, tags: &[String], fallback_title: &str, fallback_created: NaiveDate) -> Result<String, EditError>`.

- [ ] **Step 1: Write the failing tests** (append to `mod tests` in `src/task.rs`; also add
  `status: None, ai_branch: None,` to the `Meta { .. }` literal in `parses_full_frontmatter`)

```rust
    #[test]
    fn parses_status_and_ai_branch() {
        let m = valid("---\nstatus: Working\nai_branch: ai/torta\n---\n");
        assert_eq!(m.status, Some(Status::Working));
        assert_eq!(m.ai_branch.as_deref(), Some("ai/torta"));
        assert_eq!(valid("---\nstatus: review\n---\n").status, Some(Status::Review));
        assert_eq!(valid("---\nstatus: FAILED\n---\n").status, Some(Status::Failed));
        assert_eq!(valid("---\nstatus: boh\n---\n").status, None);
        assert_eq!(valid("---\nstatus:\n---\n").status, None);
        assert_eq!(valid("---\ntitle: x\n---\n").ai_branch, None);
    }

    #[test]
    fn set_status_touches_only_its_line() {
        let original = "---\ntitle: Torta\ncompleted:\ntags: [AI]\n---\n\ncorpo\n";
        let working = set_status(original, Some(Status::Working), "f", d(2026, 1, 1)).unwrap();
        assert_eq!(
            working,
            "---\ntitle: Torta\ncompleted:\ntags: [AI]\nstatus: working\n---\n\ncorpo\n"
        );
        let review = set_status(&working, Some(Status::Review), "f", d(2026, 1, 1)).unwrap();
        assert_eq!(review, working.replace("status: working", "status: review"));
        let cleared = set_status(&review, None, "f", d(2026, 1, 1)).unwrap();
        assert_eq!(cleared, working.replace("status: working", "status:"));
        assert_eq!(
            set_status("---\ntitle: [rotto\n---\n", None, "f", d(2026, 1, 1)),
            Err(EditError::InvalidFrontmatter)
        );
    }

    #[test]
    fn set_ai_branch_adds_its_line() {
        let out = set_ai_branch("---\ntitle: T\n---\ncorpo\n", "ai/torta", "f", d(2026, 1, 1));
        assert_eq!(out.unwrap(), "---\ntitle: T\nai_branch: ai/torta\n---\ncorpo\n");
    }

    #[test]
    fn set_tags_rewrites_flow_list_and_quotes_odd_tags() {
        let original = "---\ntitle: T\ntags: [gatto]\n---\ncorpo\n";
        let tags = vec!["gatto".to_string(), "AI".to_string()];
        assert_eq!(
            set_tags(original, &tags, "f", d(2026, 1, 1)).unwrap(),
            "---\ntitle: T\ntags: [gatto, AI]\n---\ncorpo\n"
        );
        assert_eq!(
            set_tags(original, &[], "f", d(2026, 1, 1)).unwrap(),
            "---\ntitle: T\ntags: []\n---\ncorpo\n"
        );
        let odd: Vec<String> = ["a, b", "l'apice", "#x", "null", "2026", "città", "-x"]
            .map(String::from)
            .to_vec();
        let out = set_tags(original, &odd, "f", d(2026, 1, 1)).unwrap();
        assert_eq!(valid(&out).tags, odd, "{out}");
        assert!(out.ends_with("---\ncorpo\n"));
    }

    #[test]
    fn set_tags_refuses_block_style_list() {
        let original = "---\ntitle: T\ntags:\n  - gatto\n---\n";
        let tags = vec!["gatto".to_string(), "AI".to_string()];
        assert_eq!(
            set_tags(original, &tags, "f", d(2026, 1, 1)),
            Err(EditError::UnsafeEdit)
        );
    }
```

- [ ] **Step 2: Implement until it passes**

Next to `Priority`:

```rust
/// Stato di lavorazione da parte di un agente AI. Campo opzionale `status:`;
/// assente, vuoto o sconosciuto = nessuno stato.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    /// Un agente ci sta lavorando.
    Working,
    /// L'agente ha finito: da testare e approvare.
    Review,
    /// L'agente si è fermato con un errore.
    Failed,
}

impl Status {
    fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "working" => Some(Self::Working),
            "review" => Some(Self::Review),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }

    fn as_yaml(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Review => "review",
            Self::Failed => "failed",
        }
    }
}
```

In `Meta` add (with doc comments) `pub status: Option<Status>,` and
`pub ai_branch: Option<String>,`. In `meta_from_mapping` add:

```rust
        status: map
            .get("status")
            .and_then(scalar_to_string)
            .and_then(|s| Status::parse(&s)),
        ai_branch: map.get("ai_branch").and_then(scalar_to_string),
```

After `set_title`:

```rust
/// Imposta (`Some`) o svuota (`None`) `status:` modificando solo quella riga.
pub fn set_status(
    content: &str,
    status: Option<Status>,
    fallback_title: &str,
    fallback_created: NaiveDate,
) -> Result<String, EditError> {
    let line = match status {
        Some(s) => format!("status: {}", s.as_yaml()),
        None => "status:".to_string(),
    };
    set_field(content, "status", &line, fallback_title, fallback_created, |m| {
        m.status == status
    })
}

/// Imposta `ai_branch:` (il branch git su cui lavora l'agente) modificando solo quella riga.
pub fn set_ai_branch(
    content: &str,
    branch: &str,
    fallback_title: &str,
    fallback_created: NaiveDate,
) -> Result<String, EditError> {
    let line = format!("ai_branch: {}", yaml_scalar(branch));
    set_field(content, "ai_branch", &line, fallback_title, fallback_created, |m| {
        m.ai_branch.as_deref() == Some(branch)
    })
}

/// Riscrive `tags:` come lista su una riga. Una lista in stile blocco (più righe) non si può
/// riscrivere toccando una riga sola: il controllo di rilettura la rifiuta con `UnsafeEdit`.
pub fn set_tags(
    content: &str,
    tags: &[String],
    fallback_title: &str,
    fallback_created: NaiveDate,
) -> Result<String, EditError> {
    let items: Vec<String> = tags.iter().map(|t| flow_item(t)).collect();
    let line = format!("tags: [{}]", items.join(", "));
    set_field(content, "tags", &line, fallback_title, fallback_created, |m| {
        m.tags == tags
    })
}

/// Elemento di una lista YAML su una riga: così com'è se fatto solo di lettere, cifre, `_` e `-`
/// (e non inizia con `-` né è `null`), altrimenti tra apici singoli.
fn flow_item(s: &str) -> String {
    let plain = !s.is_empty()
        && !s.starts_with('-')
        && !s.eq_ignore_ascii_case("null")
        && s.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-');
    if plain {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "''"))
    }
}
```

Run: `cargo test --lib task::` — Expected: PASS

- [ ] **Step 3: Commit**

```bash
git add src/task.rs
git commit -m "feat(task): status, ai_branch and tags frontmatter edits"
```

---

### Task 2: Groups, AI queue and status edits in `store.rs`

**Files:**
- Modify: `src/store.rs` (`TaskEntry`, `Group`, `AI_TAG`, `tasks()` sort, `load_task`, `load_note`, new `edit` helper, `toggle_tag`, `set_status`, `set_ai_branch`)
- Modify: `src/tree.rs:87` (test helper literal: add `status: None,`)

**Interfaces:**
- Consumes: `task::Status`, `task::set_status`, `task::set_ai_branch`, `task::set_tags` (Task 1).
- Produces: `pub const AI_TAG: &str = "AI"`; `TaskEntry.status: Option<Status>`;
  `TaskEntry::is_ai(&self) -> bool`; `TaskEntry::group(&self) -> Group`;
  `pub enum Group { High, Medium, Low, AiQueue, AiWorking, Review, Completed }` (`Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord`) with `pub fn label(self) -> &'static str`;
  `Store::toggle_tag(&self, path: &Path, tag: &str) -> Result<(), StoreError>`;
  `Store::set_status(&self, path: &Path, status: Option<Status>) -> Result<(), StoreError>`;
  `Store::set_ai_branch(&self, path: &Path, branch: &str) -> Result<(), StoreError>`.

- [ ] **Step 1: Write the failing tests** (append to `mod tests` in `src/store.rs`)

```rust
    #[test]
    fn ai_groups_sit_between_low_and_completed() {
        let dir = fixture_root();
        let root = dir.path();
        let g = root.join("General");
        write(&g.join("basso.md"), "---\ntitle: basso\npriority: low\n---\n");
        write(&g.join("coda.md"), "---\ntitle: coda\ntags: [ai]\npriority: high\n---\n");
        write(&g.join("lavoro.md"), "---\ntitle: lavoro\ntags: [AI]\nstatus: working\n---\n");
        write(&g.join("testare.md"), "---\ntitle: testare\ntags: [AI]\nstatus: review\n---\n");
        write(
            &g.join("fallito.md"),
            "---\ntitle: fallito\ncreated: 2026-01-01\ntags: [AI]\nstatus: failed\n---\n",
        );
        write(
            &g.join("approvato.md"),
            "---\ntitle: approvato\ncreated: 2025-01-01\ncompleted: 2026-12-10\nstatus: review\n---\n",
        );
        let tasks = test_store(root).tasks(&g).unwrap();
        assert_eq!(
            titles(&tasks),
            vec![
                "comprare le crocchette", "rotto", "basso", "coda", "lavoro", "fallito",
                "testare", "approvato", "comprare un gatto",
            ]
        );
        let groups: Vec<Group> = tasks.iter().map(TaskEntry::group).collect();
        assert_eq!(
            groups,
            vec![
                Group::Medium, Group::Medium, Group::Low, Group::AiQueue, Group::AiWorking,
                Group::Review, Group::Review, Group::Completed, Group::Completed,
            ]
        );
        assert_eq!(tasks[4].status, Some(Status::Working));
        assert!(tasks[3].is_ai() && !tasks[0].is_ai());
    }

    #[test]
    fn toggle_tag_adds_and_removes_ai_case_insensitively() {
        let dir = fixture_root();
        let a = dir.path().join("General/a.md");
        let store = test_store(dir.path());
        store.toggle_tag(&a, AI_TAG).unwrap();
        assert!(fs::read_to_string(&a).unwrap().contains("tags: [gatto, AI]\n"));
        fs::write(&a, "---\ntitle: x\ntags: [ai, gatto]\n---\n").unwrap();
        store.toggle_tag(&a, AI_TAG).unwrap();
        assert_eq!(fs::read_to_string(&a).unwrap(), "---\ntitle: x\ntags: [gatto]\n---\n");
        let rotto = dir.path().join("General/rotto.md");
        assert!(matches!(
            store.toggle_tag(&rotto, AI_TAG),
            Err(StoreError::Edit(task::EditError::InvalidFrontmatter))
        ));
    }

    #[test]
    fn set_status_and_ai_branch_write_their_lines() {
        let dir = fixture_root();
        let a = dir.path().join("General/a.md");
        let store = test_store(dir.path());
        store.set_status(&a, Some(Status::Working)).unwrap();
        store.set_ai_branch(&a, "ai/a").unwrap();
        let content = fs::read_to_string(&a).unwrap();
        assert!(content.ends_with("status: working\nai_branch: ai/a\n---\n"), "{content}");
        let tasks = store.tasks(&dir.path().join("General")).unwrap();
        assert_eq!(tasks.iter().find(|t| t.path == a).unwrap().status, Some(Status::Working));
    }
```

- [ ] **Step 2: Implement until it passes**

Import `Status`: `use crate::task::{self, Parsed, Priority, Status};`. Add the constant after
`NOTES_DIR`:

```rust
/// Tag che mette un task nella coda di lavoro degli agenti AI (maiuscole indifferenti).
pub const AI_TAG: &str = "AI";
```

In `TaskEntry` add `/// Stato di lavorazione AI (`status:`); `None` per note e task illeggibili.`
`pub status: Option<Status>,`. Set `status: m.status,` in `load_task`'s `Valid` arm,
`status: None,` in its `Invalid` arm, `status: None,` in `load_note`, and `status: None,` in
`src/tree.rs` test helper `t()`.

After `TaskEntry`:

```rust
/// Gruppo di un task nel pannello, nell'ordine di visualizzazione.
/// Le note hanno un gruppo a parte, gestito dall'interfaccia.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    High,
    Medium,
    Low,
    /// Tag AI, nessuno stato: in attesa di un agente.
    AiQueue,
    /// `status: working`.
    AiWorking,
    /// `status: review` o `failed`: tocca all'umano.
    Review,
    Completed,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Self::High => "HIGH",
            Self::Medium => "MEDIUM",
            Self::Low => "LOW",
            Self::AiQueue => "CODA AI",
            Self::AiWorking => "IN LAVORAZIONE",
            Self::Review => "DA TESTARE",
            Self::Completed => "COMPLETATI",
        }
    }
}

impl TaskEntry {
    /// Ha il tag `AI` (maiuscole indifferenti).
    pub fn is_ai(&self) -> bool {
        self.tags.iter().any(|t| t.eq_ignore_ascii_case(AI_TAG))
    }

    /// `completed` vince su `status`, che vince sul tag AI, che vince sulla priorità.
    pub fn group(&self) -> Group {
        if self.completed {
            return Group::Completed;
        }
        match self.status {
            Some(Status::Working) => Group::AiWorking,
            Some(Status::Review | Status::Failed) => Group::Review,
            None if self.is_ai() => Group::AiQueue,
            None => match self.priority {
                Priority::High => Group::High,
                Priority::Medium => Group::Medium,
                Priority::Low => Group::Low,
            },
        }
    }
}
```

Replace the sort in `tasks()` (and update its doc comment to "per gruppo (vedi `Group`), poi per
priorità, `created` e path; tra i completati la priorità non conta"):

```rust
        out.sort_by_key(|t| {
            let group = t.group();
            // Tra i completati la priorità non conta.
            let rank = if group == Group::Completed {
                Priority::Medium
            } else {
                t.priority
            };
            (group, rank, t.created, t.path.clone())
        });
```

In `impl Store`, after `set_title`:

```rust
    /// Aggiunge `tag` se manca, altrimenti lo toglie (con qualunque maiuscola), riscrivendo `tags:`.
    pub fn toggle_tag(&self, path: &Path, tag: &str) -> Result<(), StoreError> {
        self.edit(path, |content, title, created| {
            let Parsed::Valid(meta) = task::parse_meta(content) else {
                return Err(task::EditError::InvalidFrontmatter);
            };
            let had = meta.tags.iter().any(|t| t.eq_ignore_ascii_case(tag));
            let mut tags: Vec<String> = meta
                .tags
                .into_iter()
                .filter(|t| !t.eq_ignore_ascii_case(tag))
                .collect();
            if !had {
                tags.push(tag.to_string());
            }
            task::set_tags(content, &tags, title, created)
        })
    }

    /// Imposta o svuota `status:`, con scrittura atomica.
    pub fn set_status(&self, path: &Path, status: Option<Status>) -> Result<(), StoreError> {
        self.edit(path, |content, title, created| {
            task::set_status(content, status, title, created)
        })
    }

    /// Imposta `ai_branch:`, con scrittura atomica.
    pub fn set_ai_branch(&self, path: &Path, branch: &str) -> Result<(), StoreError> {
        self.edit(path, |content, title, created| {
            task::set_ai_branch(content, branch, title, created)
        })
    }

    /// Legge il file, applica `f(contenuto, titolo di fallback, data di fallback)` e riscrive.
    fn edit(
        &self,
        path: &Path,
        f: impl FnOnce(&str, &str, NaiveDate) -> Result<String, task::EditError>,
    ) -> Result<(), StoreError> {
        let content = fs::read_to_string(path).map_err(io_err(path))?;
        let meta = fs::metadata(path).ok();
        let updated = f(&content, &file_stem(path), file_date(meta.as_ref()))?;
        write_atomic(path, &updated)
    }
```

Run: `cargo test` — Expected: PASS (existing ui/app ordering tests are unaffected: no AI tasks in
their fixtures).

- [ ] **Step 3: Commit**

```bash
git add src/store.rs src/tree.rs
git commit -m "feat(store): AI queue, status groups and tag/status edits"
```

---

### Task 3: Project config `.project.yml`

**Files:**
- Create: `src/config.rs`
- Modify: `src/lib.rs` (add `pub mod config;`), `src/store.rs` (`StoreError::Config`, `Store::project_config`)
- Modify: `src/testutil.rs` (add `configure_project`)

**Interfaces:**
- Produces: `config::CONFIG_FILE = ".project.yml"`; `config::DEFAULT_BUDGET_USD = 5.0`;
  `pub struct ProjectConfig { pub repo: PathBuf, pub base: Option<String>, pub max_budget_usd: f64, pub allowed_tools: Vec<String> }` (`Debug, Clone, PartialEq`);
  `config::parse(text: &str, home: Option<&Path>) -> Result<ProjectConfig, String>`;
  `Store::project_config(&self, project: &Path) -> Result<ProjectConfig, StoreError>` (also
  checks that `repo/.git` exists); `StoreError::Config(String)`;
  `testutil::configure_project(project: &Path) -> PathBuf` (returns the fake repo path
  `<project>/../.repo`, hidden so it's not listed as a project).

- [ ] **Step 1: Write the failing tests**

In `src/config.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_config_uses_defaults_and_expands_home() {
        let cfg = parse("repo: ~/projects/TODOS\n", Some(Path::new("/Users/io"))).unwrap();
        assert_eq!(
            cfg,
            ProjectConfig {
                repo: PathBuf::from("/Users/io/projects/TODOS"),
                base: None,
                max_budget_usd: DEFAULT_BUDGET_USD,
                allowed_tools: vec![],
            }
        );
    }

    #[test]
    fn full_config() {
        let text = "repo: /r\nbase: main\nmax_budget_usd: 1.5\nallowed_tools: ['Bash(cargo:*)']\n";
        let cfg = parse(text, None).unwrap();
        assert_eq!(cfg.base.as_deref(), Some("main"));
        assert_eq!(cfg.max_budget_usd, 1.5);
        assert_eq!(cfg.allowed_tools, vec!["Bash(cargo:*)".to_string()]);
        assert_eq!(parse("repo: /r\nmax_budget_usd: 2\n", None).unwrap().max_budget_usd, 2.0);
    }

    #[test]
    fn bad_configs_explain_the_problem() {
        for (text, needle) in [
            ("", "repo"),
            ("base: main\n", "repo"),
            ("repo: [non chiuso\n", "YAML"),
            ("repo: /r\nmax_budget_usd: tanti\n", "max_budget_usd"),
            ("repo: /r\nmax_budget_usd: 0\n", "max_budget_usd"),
            ("repo: /r\nallowed_tools: Bash\n", "allowed_tools"),
        ] {
            let err = parse(text, None).unwrap_err();
            assert!(err.contains(needle), "{text:?} → {err}");
        }
    }
}
```

In `src/store.rs` tests:

```rust
    #[test]
    fn project_config_requires_file_and_git_repo() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        let general = dir.path().join("General");
        let err = store.project_config(&general).unwrap_err().to_string();
        assert!(err.contains(".project.yml"), "{err}");
        let repo = crate::testutil::configure_project(&general);
        assert_eq!(store.project_config(&general).unwrap().repo, repo);
        fs::remove_dir(repo.join(".git")).unwrap();
        let err = store.project_config(&general).unwrap_err().to_string();
        assert!(err.contains("non è un repository git"), "{err}");
        assert_eq!(store.projects().unwrap().len(), 2, ".repo e .project.yml sono nascosti");
    }
```

- [ ] **Step 2: Implement until it passes**

`src/config.rs` (above the tests):

```rust
//! Configurazione di un progetto per gli agenti AI: il file nascosto `<progetto>/.project.yml`.
//!
//! ```yaml
//! repo: ~/projects/TODOS          # obbligatorio
//! base: main                      # opzionale: da dove parte il branch del task (default HEAD)
//! max_budget_usd: 5               # opzionale
//! allowed_tools: ["Bash(cargo:*)"] # opzionale: strumenti in più per Claude
//! ```

use std::path::{Path, PathBuf};

use serde_yaml_ng::{Mapping, Value};

pub const CONFIG_FILE: &str = ".project.yml";
pub const DEFAULT_BUDGET_USD: f64 = 5.0;

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectConfig {
    /// Repository git su cui lavora l'agente.
    pub repo: PathBuf,
    /// Branch o commit da cui parte il branch del task; `None` = HEAD del repo.
    pub base: Option<String>,
    pub max_budget_usd: f64,
    /// Strumenti in più concessi a Claude, nel formato di `--allowedTools` (es. `Bash(cargo:*)`).
    pub allowed_tools: Vec<String>,
}

/// Legge il contenuto di `.project.yml`. `home` serve a espandere `~/` in `repo`.
pub fn parse(text: &str, home: Option<&Path>) -> Result<ProjectConfig, String> {
    let map = match serde_yaml_ng::from_str::<Value>(text) {
        Ok(Value::Mapping(m)) => m,
        Ok(_) => return Err(format!("{CONFIG_FILE}: manca `repo:`")),
        Err(e) => return Err(format!("{CONFIG_FILE}: YAML non valido: {e}")),
    };
    let repo = str_field(&map, "repo").ok_or_else(|| format!("{CONFIG_FILE}: manca `repo:`"))?;
    let max_budget_usd = match map.get("max_budget_usd") {
        None | Some(Value::Null) => DEFAULT_BUDGET_USD,
        Some(v) => v.as_f64().filter(|b| *b > 0.0).ok_or_else(|| {
            format!("{CONFIG_FILE}: `max_budget_usd` deve essere un numero positivo")
        })?,
    };
    let tools_err = || format!("{CONFIG_FILE}: `allowed_tools` deve essere una lista di stringhe");
    let allowed_tools = match map.get("allowed_tools") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Sequence(items)) => items
            .iter()
            .map(|v| v.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(tools_err)?,
        Some(_) => return Err(tools_err()),
    };
    Ok(ProjectConfig {
        repo: expand_home(&repo, home),
        base: str_field(&map, "base"),
        max_budget_usd,
        allowed_tools,
    })
}

fn str_field(map: &Mapping, key: &str) -> Option<String> {
    map.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn expand_home(path: &str, home: Option<&Path>) -> PathBuf {
    match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}
```

`src/store.rs`: `use crate::config::{self, ProjectConfig};`; add to `StoreError`:

```rust
    #[error("{0}")]
    Config(String),
```

and to `impl Store`:

```rust
    /// Configurazione AI del progetto (`.project.yml`). Errore leggibile se manca, non è valida
    /// o se `repo` non è un repository git.
    pub fn project_config(&self, project: &Path) -> Result<ProjectConfig, StoreError> {
        let path = project.join(config::CONFIG_FILE);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(StoreError::Config(format!(
                    "Manca {} nel progetto: crealo con `repo: <percorso del repository>`",
                    config::CONFIG_FILE
                )))
            }
            Err(e) => return Err(io_err(&path)(e)),
        };
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let cfg = config::parse(&text, home.as_deref()).map_err(StoreError::Config)?;
        if !cfg.repo.join(".git").exists() {
            return Err(StoreError::Config(format!(
                "{}: {} non è un repository git",
                config::CONFIG_FILE,
                cfg.repo.display()
            )));
        }
        Ok(cfg)
    }
```

`src/lib.rs`: add `pub mod config;`. `src/testutil.rs`:

```rust
/// Rende `project` un progetto configurato per gli agenti, con un repo git finto in
/// `<root>/.repo` (nascosto, quindi non è un progetto). Restituisce il path del repo.
pub fn configure_project(project: &Path) -> PathBuf {
    let repo = project.parent().unwrap().join(".repo");
    fs::create_dir_all(repo.join(".git")).unwrap();
    write(
        &project.join(".project.yml"),
        &format!("repo: '{}'\n", repo.display()),
    );
    repo
}
```

Run: `cargo test` — Expected: PASS

- [ ] **Step 3: Commit**

```bash
git add src/config.rs src/lib.rs src/store.rs src/testutil.rs
git commit -m "feat: per-project .project.yml with repo and agent limits"
```

---

### Task 4: `todos agent-run` (agent module, AGENTS.md, CLI subcommand)

**Files:**
- Create: `src/agent.rs`, `assets/AGENTS.md`
- Modify: `src/lib.rs` (`pub mod agent;`), `src/store.rs` (`Store::task`), `src/main.rs` (subcommand)

**Interfaces:**
- Consumes: `Store::{task, set_status, set_ai_branch, project_config}`, `TaskEntry::is_ai`,
  `task::{slugify, Status}`, `config::ProjectConfig`, `testutil::configure_project`.
- Produces: `agent::Paths { pub root: PathBuf, pub cache: PathBuf }`;
  `agent::Job { task, project, branch: String, worktree, log }` with `Job::new(task: &Path, paths: &Paths) -> Job`;
  `trait Runner { fn run(&self, program: &str, args: &[String], cwd: &Path, log: &Path) -> Result<bool, String>; }`;
  `agent::ProcessRunner`; `agent::build_prompt(agents_md: &str, job: &Job, today: NaiveDate) -> String`;
  `agent::claude_args(prompt: &str, job: &Job, cfg: &ProjectConfig) -> Vec<String>`;
  `agent::ensure_agents_md(root: &Path) -> Result<String, String>`;
  `agent::run(store: &Store, paths: &Paths, task: &Path, runner: &dyn Runner, today: NaiveDate) -> Result<Status, String>`;
  `Store::task(&self, path: &Path) -> TaskEntry`; CLI: `todos agent-run <task-file>`.

- [ ] **Step 1: Write the failing tests** (in `src/agent.rs`)

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DEFAULT_BUDGET_USD;
    use crate::testutil::{configure_project, test_store, today, write};
    use std::cell::RefCell;
    use std::collections::VecDeque;

    type Call = (String, Vec<String>, PathBuf);

    /// Registra i comandi e il contenuto del task in quel momento; risponde con `results`
    /// (poi `Ok(true)`).
    struct FakeRunner {
        task: PathBuf,
        results: RefCell<VecDeque<Result<bool, String>>>,
        calls: RefCell<Vec<Call>>,
        seen: RefCell<Vec<String>>,
    }

    impl FakeRunner {
        fn new(task: &Path, results: Vec<Result<bool, String>>) -> Self {
            Self {
                task: task.to_path_buf(),
                results: RefCell::new(results.into()),
                calls: RefCell::default(),
                seen: RefCell::default(),
            }
        }
    }

    impl Runner for FakeRunner {
        fn run(&self, program: &str, args: &[String], cwd: &Path, _log: &Path) -> Result<bool, String> {
            self.calls.borrow_mut().push((program.into(), args.to_vec(), cwd.into()));
            self.seen.borrow_mut().push(fs::read_to_string(&self.task).unwrap());
            self.results.borrow_mut().pop_front().unwrap_or(Ok(true))
        }
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// root/Gatto/<file> con tag AI, progetto configurato; cache accanto a root.
    fn setup(file: &str) -> (tempfile::TempDir, Paths, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("todos");
        let project = root.join("Gatto");
        let repo = configure_project(&project);
        let task = project.join(file);
        write(&task, "---\ntitle: Sfamare gatto\ntags: [AI]\n---\nCrocchette alle 8.\n");
        let paths = Paths { root, cache: dir.path().join("cache") };
        (dir, paths, task, repo)
    }

    fn worktree(paths: &Paths) -> PathBuf {
        paths.cache.join("worktrees/gatto/sfamare-gatto")
    }

    #[test]
    fn successful_run_claims_task_then_moves_it_to_review() {
        let (_dir, paths, task, repo) = setup("sfamare-gatto.md");
        let runner = FakeRunner::new(&task, vec![]);
        let store = test_store(&paths.root);
        assert_eq!(run(&store, &paths, &task, &runner, today()), Ok(Status::Review));

        let content = fs::read_to_string(&task).unwrap();
        assert!(content.contains("status: review\nai_branch: ai/sfamare-gatto\n"), "{content}");
        assert!(content.ends_with("Crocchette alle 8.\n"));
        assert!(runner.seen.borrow()[1].contains("status: working\n"), "preso in carico prima di Claude");

        let wt = worktree(&paths);
        let calls = runner.calls.borrow();
        assert_eq!(
            calls[0],
            ("git".into(), strings(&["worktree", "add", "-b", "ai/sfamare-gatto", wt.to_str().unwrap()]), repo)
        );
        let (program, args, cwd) = &calls[1];
        assert_eq!((program.as_str(), cwd), ("claude", &wt));
        assert_eq!(args[0], "-p");
        assert!(args[1].starts_with("# Istruzioni per gli agenti AI"), "{}", args[1]);
        assert!(args[1].contains(task.to_str().unwrap()) && args[1].contains("ai/sfamare-gatto"));
        assert!(paths.root.join(AGENTS_FILE).is_file(), "AGENTS.md creato");
    }

    #[test]
    fn claude_failure_marks_task_failed() {
        let (_dir, paths, task, _repo) = setup("sfamare-gatto.md");
        let runner = FakeRunner::new(&task, vec![Ok(true), Ok(false)]);
        let store = test_store(&paths.root);
        assert_eq!(run(&store, &paths, &task, &runner, today()), Ok(Status::Failed));
        assert!(fs::read_to_string(&task).unwrap().contains("status: failed\n"));
    }

    #[test]
    fn worktree_failure_marks_task_failed_and_logs_error() {
        let (_dir, paths, task, _repo) = setup("sfamare-gatto.md");
        let runner = FakeRunner::new(&task, vec![Ok(false), Ok(false)]);
        let store = test_store(&paths.root);
        let err = run(&store, &paths, &task, &runner, today()).unwrap_err();
        assert!(err.contains("git worktree add"), "{err}");
        assert!(fs::read_to_string(&task).unwrap().contains("status: failed\n"));
        assert_eq!(runner.calls.borrow().len(), 2, "Claude non parte");
        let log = fs::read_to_string(paths.cache.join("logs/gatto-sfamare-gatto.log")).unwrap();
        assert!(log.contains("todos agent-run: git worktree add"), "{log}");
    }

    #[test]
    fn existing_branch_without_worktree_is_reattached() {
        let (_dir, paths, task, _repo) = setup("sfamare-gatto.md");
        let runner = FakeRunner::new(&task, vec![Ok(false), Ok(true), Ok(true)]);
        let store = test_store(&paths.root);
        assert_eq!(run(&store, &paths, &task, &runner, today()), Ok(Status::Review));
        let wt = worktree(&paths);
        assert_eq!(
            runner.calls.borrow()[1].1,
            strings(&["worktree", "add", wt.to_str().unwrap(), "ai/sfamare-gatto"])
        );
    }

    #[test]
    fn existing_worktree_is_reused_without_git() {
        let (_dir, paths, task, _repo) = setup("sfamare-gatto.md");
        fs::create_dir_all(worktree(&paths)).unwrap();
        let runner = FakeRunner::new(&task, vec![]);
        let store = test_store(&paths.root);
        assert_eq!(run(&store, &paths, &task, &runner, today()), Ok(Status::Review));
        let calls = runner.calls.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "claude");
    }

    #[test]
    fn base_branch_is_passed_to_worktree_add() {
        let (_dir, paths, task, repo) = setup("sfamare-gatto.md");
        write(
            &paths.root.join("Gatto/.project.yml"),
            &format!("repo: '{}'\nbase: develop\n", repo.display()),
        );
        let runner = FakeRunner::new(&task, vec![]);
        run(&test_store(&paths.root), &paths, &task, &runner, today()).unwrap();
        assert_eq!(runner.calls.borrow()[0].1.last().map(String::as_str), Some("develop"));
    }

    #[test]
    fn task_without_ai_tag_is_refused_untouched() {
        let (_dir, paths, task, _repo) = setup("sfamare-gatto.md");
        let original = "---\ntitle: Sfamare gatto\ntags: [gatto]\n---\n";
        write(&task, original);
        let runner = FakeRunner::new(&task, vec![]);
        let err = run(&test_store(&paths.root), &paths, &task, &runner, today()).unwrap_err();
        assert!(err.contains("AI"), "{err}");
        assert_eq!(fs::read_to_string(&task).unwrap(), original);
        assert!(runner.calls.borrow().is_empty());
    }

    #[test]
    fn missing_config_fails_the_claimed_task() {
        let (_dir, paths, task, _repo) = setup("sfamare-gatto.md");
        fs::remove_file(paths.root.join("Gatto/.project.yml")).unwrap();
        let runner = FakeRunner::new(&task, vec![]);
        let err = run(&test_store(&paths.root), &paths, &task, &runner, today()).unwrap_err();
        assert!(err.contains(".project.yml"), "{err}");
        assert!(fs::read_to_string(&task).unwrap().contains("status: failed\n"));
    }

    #[test]
    fn custom_agents_md_is_kept_and_used() {
        let (_dir, paths, task, _repo) = setup("sfamare-gatto.md");
        write(&paths.root.join(AGENTS_FILE), "# Mie regole\n");
        let runner = FakeRunner::new(&task, vec![]);
        run(&test_store(&paths.root), &paths, &task, &runner, today()).unwrap();
        assert!(runner.calls.borrow()[1].1[1].starts_with("# Mie regole\n"));
        assert_eq!(fs::read_to_string(paths.root.join(AGENTS_FILE)).unwrap(), "# Mie regole\n");
    }

    #[test]
    fn file_names_that_are_not_slugs_give_valid_branches() {
        let (_dir, paths, task, _repo) = setup("Sfamare il Gatto.md");
        let job = Job::new(&task, &paths);
        assert_eq!(job.branch, "ai/sfamare-il-gatto");
        assert_eq!(job.worktree, paths.cache.join("worktrees/gatto/sfamare-il-gatto"));
        assert_eq!(job.log, paths.cache.join("logs/gatto-sfamare-il-gatto.log"));
    }

    #[test]
    fn claude_args_grant_edits_git_and_project_tools_within_budget() {
        let (_dir, paths, task, repo) = setup("sfamare-gatto.md");
        let job = Job::new(&task, &paths);
        let cfg = ProjectConfig {
            repo,
            base: None,
            max_budget_usd: DEFAULT_BUDGET_USD,
            allowed_tools: vec!["Bash(cargo:*)".into()],
        };
        let args = claude_args("fai", &job, &cfg);
        let project = paths.root.join("Gatto");
        let mut expected = strings(&[
            "-p", "fai", "--permission-mode", "acceptEdits", "--add-dir", project.to_str().unwrap(),
            "--max-budget-usd", "5", "--allowedTools",
        ]);
        expected.extend(strings(&BASE_TOOLS));
        expected.push("Bash(cargo:*)".into());
        assert_eq!(args, expected);
    }
}
```

- [ ] **Step 2: Implement until it passes**

`assets/AGENTS.md` (the default written to `~/.TODOS/AGENTS.md`; Italian, user-editable):

~~~markdown
# Istruzioni per gli agenti AI

Stai lavorando in autonomia su un task dell'app TODOS. Nessuno risponde a domande mentre
lavori: decidi da solo e scrivi le decisioni nel report.

## Regole

1. Lavora solo su questo task. Non toccare altri task o note.
2. Lavora nel worktree indicato in fondo (è la directory corrente), sul branch indicato.
   Non cambiare branch e non fare merge, rebase o push.
3. Leggi per primo il file del task: titolo e corpo sono la specifica.
4. Esplora il codice, implementa ed esegui i test del progetto se ci sono.
5. Committa sul branch con messaggi chiari (anche più commit).
6. Non modificare il frontmatter del task (le righe tra i due `---` in cima): lo stato lo
   aggiorna `todos` quando hai finito.
7. Alla fine APPENDI in fondo al file del task il report qui sotto, anche se non hai finito o
   sei rimasto bloccato. Poi termina normalmente.

## Report

```
## Report AI (AAAA-MM-GG)

### Implementazione
Cosa hai fatto e dove (file, funzioni); come l'hai verificato (test eseguiti e risultato).

### Parti mancanti
Cosa non hai fatto o non funziona ancora, e perché. "Nessuna" se è tutto fatto.

### Decisioni prese
Scelte non ovvie e alternative scartate.

### Branch
`<branch>`: numero di commit e come provare le modifiche.
```
~~~

`src/store.rs`, in `impl Store`:

```rust
    /// Un singolo task letto dal disco (mai un errore: un file illeggibile è `invalid`).
    pub fn task(&self, path: &Path) -> TaskEntry {
        load_task(path)
    }
```

`src/agent.rs` (above the tests):

```rust
//! `todos agent-run <task>`: fa lavorare Claude Code su un task in un git worktree dedicato.
//! Solo questo processo scrive il frontmatter del task (`status`, `ai_branch`);
//! Claude scrive solo il report nel corpo.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use chrono::NaiveDate;

use crate::config::ProjectConfig;
use crate::store::{Store, AI_TAG};
use crate::task::{self, Status};

/// Istruzioni per gli agenti, in `<root>/AGENTS.md`.
pub const AGENTS_FILE: &str = "AGENTS.md";
const DEFAULT_AGENTS: &str = include_str!("../assets/AGENTS.md");

/// Comandi git sempre concessi a Claude, oltre a `allowed_tools` del progetto.
const BASE_TOOLS: [&str; 5] = [
    "Bash(git add:*)",
    "Bash(git commit:*)",
    "Bash(git status:*)",
    "Bash(git diff:*)",
    "Bash(git log:*)",
];

/// `root` = `~/.TODOS`; `cache` = `~/.cache/todos` (worktree e log: fuori da `root`, così il
/// watcher della TUI non ricarica a ogni riga di log).
pub struct Paths {
    pub root: PathBuf,
    pub cache: PathBuf,
}

/// Dove e come lavora l'agente su un task, ricavato dal path del task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub task: PathBuf,
    pub project: PathBuf,
    pub branch: String,
    pub worktree: PathBuf,
    pub log: PathBuf,
}

impl Job {
    pub fn new(task: &Path, paths: &Paths) -> Job {
        let project = task.parent().map(Path::to_path_buf).unwrap_or_default();
        let slug = slug_of(task.file_stem(), "task");
        let project_slug = slug_of(project.file_name(), "progetto");
        Job {
            task: task.to_path_buf(),
            branch: format!("ai/{slug}"),
            worktree: paths.cache.join("worktrees").join(&project_slug).join(&slug),
            log: paths.cache.join("logs").join(format!("{project_slug}-{slug}.log")),
            project,
        }
    }
}

fn slug_of(name: Option<&std::ffi::OsStr>, fallback: &str) -> String {
    name.and_then(|n| task::slugify(&n.to_string_lossy()))
        .unwrap_or_else(|| fallback.to_string())
}

/// Esegue comandi esterni. In produzione: processi veri con l'output aggiunto al log.
pub trait Runner {
    /// Esegue `program args` in `cwd`; `Ok(true)` se termina con successo.
    fn run(&self, program: &str, args: &[String], cwd: &Path, log: &Path) -> Result<bool, String>;
}

pub struct ProcessRunner;

impl Runner for ProcessRunner {
    fn run(&self, program: &str, args: &[String], cwd: &Path, log: &Path) -> Result<bool, String> {
        let out = OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .map_err(|e| format!("{}: {e}", log.display()))?;
        let err = out.try_clone().map_err(|e| format!("{}: {e}", log.display()))?;
        Command::new(program)
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err)
            .status()
            .map(|s| s.success())
            .map_err(|e| format!("{program}: {e}"))
    }
}

/// Istruzioni generali (`AGENTS.md`) seguite dai dati di questo task.
pub fn build_prompt(agents_md: &str, job: &Job, today: NaiveDate) -> String {
    format!(
        "{agents_md}\n\n---\n\n# Il tuo task\n\n\
         - File del task (leggilo per primo, poi appendi in fondo il report): {}\n\
         - Worktree in cui lavori (directory corrente): {}\n\
         - Branch: {}\n\
         - Data di oggi: {}\n",
        job.task.display(),
        job.worktree.display(),
        job.branch,
        today.format("%Y-%m-%d")
    )
}

/// Il prompt va subito dopo `-p`: `--allowedTools` accetta più valori e va in fondo.
pub fn claude_args(prompt: &str, job: &Job, cfg: &ProjectConfig) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-p".into(),
        prompt.into(),
        "--permission-mode".into(),
        "acceptEdits".into(),
        // Per poter appendere il report al file del task, che sta fuori dal worktree.
        "--add-dir".into(),
        job.project.display().to_string(),
        "--max-budget-usd".into(),
        cfg.max_budget_usd.to_string(),
        "--allowedTools".into(),
    ];
    args.extend(BASE_TOOLS.iter().map(|t| t.to_string()));
    args.extend(cfg.allowed_tools.iter().cloned());
    args
}

/// Legge `<root>/AGENTS.md`, creandolo dal testo di default se manca. Non lo sovrascrive mai.
pub fn ensure_agents_md(root: &Path) -> Result<String, String> {
    let path = root.join(AGENTS_FILE);
    if !path.exists() {
        fs::write(&path, DEFAULT_AGENTS).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Prende in carico il task (`status: working`), prepara il worktree, lancia Claude e alla fine
/// imposta `review` (uscita 0) o `failed`. Ogni errore finisce anche nel log.
pub fn run(
    store: &Store,
    paths: &Paths,
    task: &Path,
    runner: &dyn Runner,
    today: NaiveDate,
) -> Result<Status, String> {
    let job = Job::new(task, paths);
    if let Some(dir) = job.log.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let outcome = claim(store, &job).and_then(|()| {
        let result = work(store, paths, &job, runner, today);
        let status = match result {
            Ok(true) => Status::Review,
            _ => Status::Failed,
        };
        store
            .set_status(task, Some(status))
            .map_err(|e| e.to_string())?;
        result.map(|_| status)
    });
    if let Err(e) = &outcome {
        append_log(&job.log, e);
    }
    outcome
}

fn claim(store: &Store, job: &Job) -> Result<(), String> {
    let entry = store.task(&job.task);
    if entry.invalid {
        return Err("YAML non valido nel task: correggilo prima".into());
    }
    if entry.completed {
        return Err("il task è già completato".into());
    }
    if !entry.is_ai() {
        return Err(format!("il task non ha il tag {AI_TAG}"));
    }
    store
        .set_status(&job.task, Some(Status::Working))
        .and_then(|()| store.set_ai_branch(&job.task, &job.branch))
        .map_err(|e| e.to_string())
}

fn work(
    store: &Store,
    paths: &Paths,
    job: &Job,
    runner: &dyn Runner,
    today: NaiveDate,
) -> Result<bool, String> {
    let cfg = store.project_config(&job.project).map_err(|e| e.to_string())?;
    let agents_md = ensure_agents_md(&paths.root)?;
    add_worktree(runner, job, &cfg)?;
    let prompt = build_prompt(&agents_md, job, today);
    runner.run("claude", &claude_args(&prompt, job, &cfg), &job.worktree, &job.log)
}

/// Crea il worktree su un branch nuovo; se il branch esiste già (worktree cancellato a mano) lo
/// riaggancia; se il worktree esiste già (rilancio) lo riusa così com'è.
fn add_worktree(runner: &dyn Runner, job: &Job, cfg: &ProjectConfig) -> Result<(), String> {
    if job.worktree.exists() {
        return Ok(());
    }
    if let Some(dir) = job.worktree.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let wt = job.worktree.display().to_string();
    let mut new_branch: Vec<String> =
        vec!["worktree".into(), "add".into(), "-b".into(), job.branch.clone(), wt.clone()];
    new_branch.extend(cfg.base.clone());
    if runner.run("git", &new_branch, &cfg.repo, &job.log)? {
        return Ok(());
    }
    let existing: Vec<String> = vec!["worktree".into(), "add".into(), wt, job.branch.clone()];
    if runner.run("git", &existing, &cfg.repo, &job.log)? {
        Ok(())
    } else {
        Err(format!("git worktree add fallito: vedi {}", job.log.display()))
    }
}

fn append_log(log: &Path, message: &str) {
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log) {
        let _ = writeln!(file, "todos agent-run: {message}");
    }
}
```

`src/lib.rs`: add `pub mod agent;`. `src/main.rs`: add the subcommand. Replace the start of
`main()` so the store is built once, then branch:

```rust
use todos::agent;
use todos::task::Status;

fn cache_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_CACHE_HOME") {
        return Some(PathBuf::from(dir).join("todos"));
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache/todos"))
}

/// `todos agent-run <file del task>`: esecuzione senza TUI, lanciata dal tasto `X`.
fn agent_run(store: &Store, root: PathBuf, task: &Path) -> ExitCode {
    let Some(cache) = cache_dir() else {
        eprintln!("todos: variabile HOME non impostata");
        return ExitCode::FAILURE;
    };
    let paths = agent::Paths { root, cache };
    match agent::run(store, &paths, task, &agent::ProcessRunner, today()) {
        Ok(Status::Review) => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("todos agent-run: {e}");
            ExitCode::FAILURE
        }
    }
}
```

and in `main()`, right after `store.init()` succeeds:

```rust
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args.get(1).is_some_and(|a| a == "agent-run") {
        let Some(task) = args.get(2) else {
            eprintln!("uso: todos agent-run <file del task>");
            return ExitCode::FAILURE;
        };
        return agent_run(&store, root, Path::new(task));
    }
```

Run: `cargo test && cargo build` — Expected: PASS, builds.

- [ ] **Step 3: Commit**

```bash
git add assets/AGENTS.md src/agent.rs src/lib.rs src/store.rs src/main.rs
git commit -m "feat: todos agent-run runs Claude Code on an AI task in a git worktree"
```

---

### Task 5: `x` / `X` in the TUI

**Files:**
- Modify: `src/app.rs` (`Launcher` trait, `ConfirmAction`, `Mode::Confirm`, `App::new`, `handle_normal`, `handle_confirm`, `ask_delete`, new `editable_task`, `toggle_ai`, `start_agent`, `launch`; test `delete_project_requires_confirmation`)
- Modify: `src/testutil.rs` (`RecordingLauncher`, `app_with_launcher`), `src/main.rs` (`AgentLauncher`)

**Interfaces:**
- Consumes: `Store::{toggle_tag, project_config}`, `TaskEntry::is_ai`, `AI_TAG`, `Status`.
- Produces: `pub trait Launcher { fn launch(&self, task: &Path) -> Result<(), String>; }`;
  `pub enum ConfirmAction { Delete, Relaunch }`;
  `Mode::Confirm { target: PathBuf, prompt: String, action: ConfirmAction }`;
  `App::new(store: Store, opener: Box<dyn Opener>, launcher: Box<dyn Launcher>, clock: fn() -> NaiveDate) -> App`;
  `testutil::RecordingLauncher(pub Rc<RefCell<Vec<PathBuf>>>)`;
  `testutil::app_with_launcher(root: &Path, opener: impl Opener + 'static, launcher: impl Launcher + 'static) -> App`.

- [ ] **Step 1: Write the failing tests** (in `src/app.rs` tests; import `configure_project`,
  `app_with_launcher`, `RecordingLauncher` from `crate::testutil`; in
  `delete_project_requires_confirmation` add `action: ConfirmAction::Delete,` to the expected
  `Mode::Confirm`)

```rust
    // --- Agenti AI ---

    #[test]
    fn x_toggles_ai_tag_and_cursor_follows_task() {
        let dir = fixture_root();
        let a = dir.path().join("General/a.md");
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('x')]);
        assert!(fs::read_to_string(&a).unwrap().contains("tags: [gatto, AI]\n"));
        assert_eq!(
            task_titles(&app),
            vec!["rotto", "comprare le crocchette", "comprare un gatto"],
            "in CODA AI, dopo i gruppi di priorità"
        );
        assert_eq!(app.tasks[app.task_sel].task.path, a);
        press(&mut app, &[Char('x')]);
        assert!(fs::read_to_string(&a).unwrap().contains("tags: [gatto]\n"));
    }

    #[test]
    fn x_on_invalid_task_or_note_explains() {
        let dir = fixture_root();
        write(&dir.path().join("General/NOTES/n.md"), "---\ntitle: nota\n---\n");
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down, Char('x')]);
        assert_eq!(app.status.as_deref(), Some(INVALID_YAML));
        press(&mut app, &[Down, Char('x')]);
        assert_eq!(app.status.as_deref(), Some(NOTE_NOT_TASK));
    }

    #[test]
    fn shift_x_launches_agent_on_configured_ai_task() {
        let dir = fixture_root();
        configure_project(&dir.path().join("General"));
        let launcher = RecordingLauncher::default();
        let mut app = app_with_launcher(dir.path(), RecordingOpener::default(), launcher.clone());
        press(&mut app, &[Char('l'), Char('x'), Char('X')]);
        assert_eq!(*launcher.0.borrow(), vec![dir.path().join("General/a.md")]);
        assert!(app.status.as_deref().unwrap().contains("Claude avviato"), "{:?}", app.status);
    }

    #[test]
    fn shift_x_explains_why_it_cannot_start() {
        let dir = fixture_root();
        let launcher = RecordingLauncher::default();
        let mut app = app_with_launcher(dir.path(), RecordingOpener::default(), launcher.clone());
        press(&mut app, &[Char('l'), Char('X')]);
        assert!(app.status.as_deref().unwrap().contains("Premi prima x"), "{:?}", app.status);
        press(&mut app, &[Char('x'), Char('X')]);
        assert!(app.status.as_deref().unwrap().contains(".project.yml"), "{:?}", app.status);
        press(&mut app, &[Down, Down, Char('X')]);
        assert_eq!(app.tasks[app.task_sel].task.title, "comprare un gatto");
        assert_eq!(app.status.as_deref(), Some("Il task è già completato"));
        assert!(launcher.0.borrow().is_empty());
    }

    #[test]
    fn shift_x_on_working_task_asks_before_relaunching() {
        let dir = fixture_root();
        let a = dir.path().join("General/a.md");
        configure_project(&dir.path().join("General"));
        write(
            &a,
            "---\ntitle: comprare le crocchette\ncreated: 2026-01-01\ntags: [gatto, AI]\nstatus: working\n---\n",
        );
        let launcher = RecordingLauncher::default();
        let mut app = app_with_launcher(dir.path(), RecordingOpener::default(), launcher.clone());
        press(&mut app, &[Char('l'), Down]);
        assert_eq!(app.tasks[app.task_sel].task.path, a);
        press(&mut app, &[Char('X')]);
        assert_eq!(
            app.mode,
            Mode::Confirm {
                target: a.clone(),
                prompt: "Claude sta già lavorando su \"comprare le crocchette\". Rilanciarlo?".into(),
                action: ConfirmAction::Relaunch,
            }
        );
        press(&mut app, &[Char('n')]);
        assert!(launcher.0.borrow().is_empty());
        press(&mut app, &[Char('X'), Char('y')]);
        assert_eq!(*launcher.0.borrow(), vec![a]);
    }
```

- [ ] **Step 2: Implement until it passes**

In `src/app.rs`: import `use crate::store::{ProjectSummary, Store, StoreError, TaskEntry, AI_TAG};`
and `use crate::task::Status;`. Add after `Opener`:

```rust
/// Avvia un agente AI su un task. In produzione: `todos agent-run <task>` in background.
pub trait Launcher {
    fn launch(&self, task: &Path) -> Result<(), String>;
}

/// Cosa fa `y` nella conferma.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmAction {
    /// Sposta `target` nel Cestino.
    Delete,
    /// Rilancia l'agente su `target`, che risulta già in lavorazione.
    Relaunch,
}
```

`Mode::Confirm { target: PathBuf, prompt: String, action: ConfirmAction }`. Add field
`launcher: Box<dyn Launcher>` to `App`, a `launcher` parameter to `App::new` after `opener`.
In `handle_key`: `Mode::Confirm { target, action, .. } => self.handle_confirm(&target, action, key.code),`.
In `ask_delete`: `self.mode = Mode::Confirm { target, prompt, action: ConfirmAction::Delete };`.
New `handle_confirm`:

```rust
    fn handle_confirm(&mut self, target: &Path, action: ConfirmAction, code: KeyCode) {
        if !matches!(code, KeyCode::Char('y' | 'Y')) {
            self.status = Some("Annullato".into());
            return;
        }
        match action {
            ConfirmAction::Delete => match self.store.delete(target) {
                Ok(()) => {
                    self.status = Some("Spostato nel Cestino".into());
                    self.reload();
                }
                Err(e) => self.status = Some(e.to_string()),
            },
            ConfirmAction::Relaunch => self.launch(target),
        }
    }
```

In `handle_normal`, next to the `p` arm:

```rust
            (Focus::Tasks | Focus::Preview, Char('x')) => self.toggle_ai(),
            (Focus::Tasks | Focus::Preview, Char('X')) => self.start_agent(),
```

New methods:

```rust
    /// Il task selezionato, se si può modificare; altrimenti spiega perché nella riga di stato.
    fn editable_task(&mut self) -> Option<TaskEntry> {
        let t = self.selected_task()?.clone();
        if t.note {
            self.status = Some(NOTE_NOT_TASK.into());
            return None;
        }
        if t.invalid {
            self.status = Some(INVALID_YAML.into());
            return None;
        }
        Some(t)
    }

    /// Mette o toglie il task dalla coda AI. Il cursore segue il task nel nuovo gruppo.
    fn toggle_ai(&mut self) {
        let Some(t) = self.editable_task() else {
            return;
        };
        match self.store.toggle_tag(&t.path, AI_TAG) {
            Ok(()) => self.reload(),
            Err(e) => self.status = Some(e.to_string()),
        }
    }

    /// Avvia Claude sul task: serve il tag AI e un progetto configurato (`.project.yml`).
    fn start_agent(&mut self) {
        let Some(t) = self.editable_task() else {
            return;
        };
        if t.completed {
            self.status = Some("Il task è già completato".into());
            return;
        }
        if !t.is_ai() {
            self.status = Some(format!(
                "Premi prima x: Claude lavora solo sui task con il tag {AI_TAG}"
            ));
            return;
        }
        let project = t.path.parent().unwrap_or(Path::new(""));
        if let Err(e) = self.store.project_config(project) {
            self.status = Some(e.to_string());
            return;
        }
        if t.status == Some(Status::Working) {
            self.mode = Mode::Confirm {
                prompt: format!("Claude sta già lavorando su \"{}\". Rilanciarlo?", t.title),
                target: t.path,
                action: ConfirmAction::Relaunch,
            };
            return;
        }
        self.launch(&t.path);
    }

    fn launch(&mut self, task: &Path) {
        self.status = Some(match self.launcher.launch(task) {
            Ok(()) => "Claude avviato: il task passa in IN LAVORAZIONE".into(),
            Err(e) => e,
        });
    }
```

`src/testutil.rs` (import `Launcher` from `crate::app`):

```rust
/// Registra i task passati all'agente invece di lanciare processi.
#[derive(Clone, Default)]
pub struct RecordingLauncher(pub Rc<RefCell<Vec<PathBuf>>>);

impl Launcher for RecordingLauncher {
    fn launch(&self, task: &Path) -> Result<(), String> {
        self.0.borrow_mut().push(task.to_path_buf());
        Ok(())
    }
}

pub fn app_with(root: &Path, opener: impl Opener + 'static) -> App {
    app_with_launcher(root, opener, RecordingLauncher::default())
}

pub fn app_with_launcher(
    root: &Path,
    opener: impl Opener + 'static,
    launcher: impl Launcher + 'static,
) -> App {
    App::new(test_store(root), Box::new(opener), Box::new(launcher), today)
}
```

`src/main.rs` (`use std::os::unix::process::CommandExt; use std::process::Stdio;`,
`use todos::app::{App, Launcher, Opener};`):

```rust
/// Lancia `todos agent-run <task>` staccato dalla TUI: continua anche se la TUI si chiude.
struct AgentLauncher;

impl Launcher for AgentLauncher {
    fn launch(&self, task: &Path) -> Result<(), String> {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Impossibile avviare l'agente: {e}"))?;
        let mut child = Command::new(exe)
            .arg("agent-run")
            .arg(task)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // Gruppo di processi proprio: non riceve Ctrl-C né la chiusura del terminale.
            .process_group(0)
            .spawn()
            .map_err(|e| format!("Impossibile avviare l'agente: {e}"))?;
        // Raccoglie l'uscita, così non restano processi zombie finché la TUI è aperta.
        thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}
```

and `App::new(store, Box::new(SublimeOpener), Box::new(AgentLauncher), today)` in `run`.

Run: `cargo test && cargo build` — Expected: PASS, builds.

- [ ] **Step 3: Commit**

```bash
git add src/app.rs src/testutil.rs src/main.rs
git commit -m "feat(app): x queues a task for Claude, X launches the agent"
```

---

### Task 6: AI groups and markers in the UI, README

**Files:**
- Modify: `src/ui.rs` (`task_rows`, `task_item`, `help_lines`; new test + `screen_sized` helper)
- Modify: `README.md`

**Interfaces:**
- Consumes: `TaskEntry::group`, `Group::label`, `TaskEntry.status`, `Status`.

- [ ] **Step 1: Write the failing test** (in `src/ui.rs` tests)

```rust
    fn screen_sized(app: &App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| render(f, app)).unwrap();
        let buf = terminal.backend().buffer().clone();
        buf.content
            .chunks(width as usize)
            .map(|row| row.iter().map(|c| c.symbol()).collect::<String>().trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn ai_groups_sit_before_notes_with_status_markers() {
        let dir = tempfile::tempdir().unwrap();
        let g = dir.path().join("General");
        write(&g.join("basso.md"), "---\ntitle: basso\npriority: low\n---\n");
        write(&g.join("coda.md"), "---\ntitle: coda\ntags: [AI]\n---\n");
        write(&g.join("lavoro.md"), "---\ntitle: lavoro\ntags: [AI]\nstatus: working\n---\n");
        write(&g.join("fallito.md"), "---\ntitle: fallito\ntags: [AI]\nstatus: failed\n---\n");
        write(&g.join("testare.md"), "---\ntitle: testare\ntags: [AI]\nstatus: review\n---\n");
        write(&g.join("NOTES/nota.md"), "---\ntitle: nota\n---\n");
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('l')]);
        let s = screen_sized(&app, 120, 60);
        let order = [
            line_of(&s, "LOW"),
            line_of(&s, "[ ] basso"),
            line_of(&s, "CODA AI"),
            line_of(&s, "[ ] coda  #AI"),
            line_of(&s, "IN LAVORAZIONE"),
            line_of(&s, "[ ] ⟳ lavoro  #AI"),
            line_of(&s, "DA TESTARE"),
            line_of(&s, "[ ] ✗ fallito  #AI"),
            line_of(&s, "[ ] testare  #AI"),
            line_of(&s, "NOTE"),
        ];
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}\n{s}");
        assert!(s.contains("x coda AI") && s.contains("X avvia Claude"), "aiuto:\n{s}");
    }
```

- [ ] **Step 2: Implement until it passes**

`use crate::task::Status;`. In `task_rows`, replace the group computation and update the doc
comment ("HIGH, MEDIUM, LOW, CODA AI, IN LAVORAZIONE, DA TESTARE, NOTE, COMPLETATI"):

```rust
            let group = if t.note { "NOTE" } else { t.group().label() };
```

In `task_item`, after the checkbox span:

```rust
    match t.status {
        Some(Status::Working) => {
            spans.push(Span::styled("⟳ ", Style::new().fg(Color::Yellow)));
        }
        Some(Status::Failed) => spans.push(Span::styled("✗ ", Style::new().fg(Color::Red))),
        Some(Status::Review) | None => {}
    }
```

In `help_lines`, insert `x coda AI  X avvia Claude  ` after `p priorità  ` in both the
`Focus::Tasks` and `Focus::Preview` texts.

`README.md` changes:
- Keys table, after `p`: `| x | Add / remove the AI tag: queue the task for Claude |` and
  `| X (shift-x) | Start Claude on the selected AI task (asks for y if it is already running) |`.
- Layout section: the groups list becomes `HIGH`, `MEDIUM`, `LOW`, `CODA AI`,
  `IN LAVORAZIONE`, `DA TESTARE`, `NOTE`, `COMPLETATI`.
- Task file format table: rows `status` (`working` / `review` / `failed`, or empty → no
  status) and `ai_branch` (written by the agent: the git branch with its work).
- New section `## AI agents` after `## Notes`:

~~~markdown
## AI agents

Claude Code can work on tasks by itself, one git worktree per task.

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
   commits there. It never merges or pushes.
4. When Claude finishes, it appends a `## Report AI` section to the task (what it did, what is
   missing, decisions taken) and the task moves to `DA TESTARE`. If the run fails, the task is
   marked `✗`. The output is in `~/.cache/todos/logs/<project>-<task>.log`.
5. Review the branch, merge it yourself, then complete the task with `space`. To run Claude
   again, press `X`.

The instructions Claude follows are in `~/.TODOS/AGENTS.md`, created on the first run. Edit
it to change how agents work; the app never overwrites it. Claude runs with
`--permission-mode acceptEdits`: it can edit files in the worktree and the task file, and run
only the git commands in its allow list plus your `allowed_tools`.
~~~

Run: `cargo test` — Expected: PASS

- [ ] **Step 3: Commit**

```bash
git add src/ui.rs README.md
git commit -m "feat(ui): AI queue, working and review groups; document AI agents"
```

---

### Task 7: End-to-end check with a real Claude run

No code; this checks the whole flow. It spends real API credit (capped at 1 USD).

- [ ] **Step 1: Scratch setup and headless run**

```bash
cargo install --path .
S=$(mktemp -d) && git -C "$S" init -q repo && git -C "$S/repo" commit -q --allow-empty -m init
mkdir -p "$S/todos/Prova"
printf "repo: %s/repo\nmax_budget_usd: 1\n" "$S" > "$S/todos/Prova/.project.yml"
printf -- "---\ntitle: aggiungi hello\ntags: [AI]\n---\nCrea hello.txt con scritto ciao.\n" > "$S/todos/Prova/aggiungi-hello.md"
TODOS_DIR="$S/todos" todos agent-run "$S/todos/Prova/aggiungi-hello.md"; echo "exit $?"
cat "$S/todos/Prova/aggiungi-hello.md"
git -C "$S/repo" log --oneline ai/aggiungi-hello
tail -20 ~/.cache/todos/logs/prova-aggiungi-hello.log
```

Expected: exit 0; frontmatter has `status: review` and `ai_branch: ai/aggiungi-hello`; the body
ends with `## Report AI (...)`; the branch has a commit adding `hello.txt`.

- [ ] **Step 2: TUI flow** (manual, in a terminal): `TODOS_DIR="$S/todos" todos`, create a task,
  then `x` (CODA AI) → `X` (IN LAVORAZIONE ⟳) → wait → DA TESTARE, with the report visible in
  the preview. Then clean up: `git -C "$S/repo" worktree prune; rm -rf "$S" ~/.cache/todos/worktrees/prova ~/.cache/todos/logs/prova-*`.
