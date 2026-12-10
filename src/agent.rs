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
            worktree: paths
                .cache
                .join("worktrees")
                .join(&project_slug)
                .join(&slug),
            log: paths
                .cache
                .join("logs")
                .join(format!("{project_slug}-{slug}.log")),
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
        let err = out
            .try_clone()
            .map_err(|e| format!("{}: {e}", log.display()))?;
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
    let cfg = store
        .project_config(&job.project)
        .map_err(|e| e.to_string())?;
    let agents_md = ensure_agents_md(&paths.root)?;
    add_worktree(runner, job, &cfg)?;
    let prompt = build_prompt(&agents_md, job, today);
    runner.run(
        "claude",
        &claude_args(&prompt, job, &cfg),
        &job.worktree,
        &job.log,
    )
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
    // Un worktree la cui cartella è stata cancellata a mano resta registrato in git e
    // blocca `worktree add`: `prune` lo dimentica (l'esito non conta).
    runner.run(
        "git",
        &["worktree".into(), "prune".into()],
        &cfg.repo,
        &job.log,
    )?;
    let wt = job.worktree.display().to_string();
    let mut new_branch: Vec<String> = vec![
        "worktree".into(),
        "add".into(),
        "-b".into(),
        job.branch.clone(),
        wt.clone(),
    ];
    new_branch.extend(cfg.base.clone());
    if runner.run("git", &new_branch, &cfg.repo, &job.log)? {
        return Ok(());
    }
    let existing: Vec<String> = vec!["worktree".into(), "add".into(), wt, job.branch.clone()];
    if runner.run("git", &existing, &cfg.repo, &job.log)? {
        Ok(())
    } else {
        Err(format!(
            "git worktree add fallito: vedi {}",
            job.log.display()
        ))
    }
}

fn append_log(log: &Path, message: &str) {
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log) {
        let _ = writeln!(file, "todos agent-run: {message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DEFAULT_BUDGET_USD;
    use crate::testutil::{configure_project, test_store, today, write};
    use std::cell::RefCell;
    use std::collections::VecDeque;

    type Call = (String, Vec<String>, PathBuf);

    /// Registra i comandi (tranne `git worktree prune`) e il contenuto del task in quel momento;
    /// risponde con `results` (poi `Ok(true)`).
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
        fn run(
            &self,
            program: &str,
            args: &[String],
            cwd: &Path,
            _log: &Path,
        ) -> Result<bool, String> {
            // `worktree prune` è solo pulizia: lo copre il test con git vero.
            if args == ["worktree", "prune"] {
                return Ok(true);
            }
            self.calls
                .borrow_mut()
                .push((program.into(), args.to_vec(), cwd.into()));
            self.seen
                .borrow_mut()
                .push(fs::read_to_string(&self.task).unwrap());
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
        write(
            &task,
            "---\ntitle: Sfamare gatto\ntags: [AI]\n---\nCrocchette alle 8.\n",
        );
        let paths = Paths {
            root,
            cache: dir.path().join("cache"),
        };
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
        assert_eq!(
            run(&store, &paths, &task, &runner, today()),
            Ok(Status::Review)
        );

        let content = fs::read_to_string(&task).unwrap();
        assert!(
            content.contains("status: review\nai_branch: ai/sfamare-gatto\n"),
            "{content}"
        );
        assert!(content.ends_with("Crocchette alle 8.\n"));
        assert!(
            runner.seen.borrow()[1].contains("status: working\n"),
            "preso in carico prima di Claude"
        );

        let wt = worktree(&paths);
        let calls = runner.calls.borrow();
        assert_eq!(
            calls[0],
            (
                "git".into(),
                strings(&[
                    "worktree",
                    "add",
                    "-b",
                    "ai/sfamare-gatto",
                    wt.to_str().unwrap()
                ]),
                repo
            )
        );
        let (program, args, cwd) = &calls[1];
        assert_eq!((program.as_str(), cwd), ("claude", &wt));
        assert_eq!(args[0], "-p");
        assert!(
            args[1].starts_with("# Istruzioni per gli agenti AI"),
            "{}",
            args[1]
        );
        assert!(args[1].contains(task.to_str().unwrap()) && args[1].contains("ai/sfamare-gatto"));
        assert!(paths.root.join(AGENTS_FILE).is_file(), "AGENTS.md creato");
    }

    #[test]
    fn claude_failure_marks_task_failed() {
        let (_dir, paths, task, _repo) = setup("sfamare-gatto.md");
        let runner = FakeRunner::new(&task, vec![Ok(true), Ok(false)]);
        let store = test_store(&paths.root);
        assert_eq!(
            run(&store, &paths, &task, &runner, today()),
            Ok(Status::Failed)
        );
        assert!(fs::read_to_string(&task)
            .unwrap()
            .contains("status: failed\n"));
    }

    #[test]
    fn worktree_failure_marks_task_failed_and_logs_error() {
        let (_dir, paths, task, _repo) = setup("sfamare-gatto.md");
        let runner = FakeRunner::new(&task, vec![Ok(false), Ok(false)]);
        let store = test_store(&paths.root);
        let err = run(&store, &paths, &task, &runner, today()).unwrap_err();
        assert!(err.contains("git worktree add"), "{err}");
        assert!(fs::read_to_string(&task)
            .unwrap()
            .contains("status: failed\n"));
        assert_eq!(runner.calls.borrow().len(), 2, "Claude non parte");
        let log = fs::read_to_string(paths.cache.join("logs/gatto-sfamare-gatto.log")).unwrap();
        assert!(log.contains("todos agent-run: git worktree add"), "{log}");
    }

    #[test]
    fn existing_branch_without_worktree_is_reattached() {
        let (_dir, paths, task, _repo) = setup("sfamare-gatto.md");
        let runner = FakeRunner::new(&task, vec![Ok(false), Ok(true), Ok(true)]);
        let store = test_store(&paths.root);
        assert_eq!(
            run(&store, &paths, &task, &runner, today()),
            Ok(Status::Review)
        );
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
        assert_eq!(
            run(&store, &paths, &task, &runner, today()),
            Ok(Status::Review)
        );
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
        assert_eq!(
            runner.calls.borrow()[0].1.last().map(String::as_str),
            Some("develop")
        );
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
        assert!(fs::read_to_string(&task)
            .unwrap()
            .contains("status: failed\n"));
    }

    #[test]
    fn custom_agents_md_is_kept_and_used() {
        let (_dir, paths, task, _repo) = setup("sfamare-gatto.md");
        write(&paths.root.join(AGENTS_FILE), "# Mie regole\n");
        let runner = FakeRunner::new(&task, vec![]);
        run(&test_store(&paths.root), &paths, &task, &runner, today()).unwrap();
        assert!(runner.calls.borrow()[1].1[1].starts_with("# Mie regole\n"));
        assert_eq!(
            fs::read_to_string(paths.root.join(AGENTS_FILE)).unwrap(),
            "# Mie regole\n"
        );
    }

    #[test]
    fn file_names_that_are_not_slugs_give_valid_branches() {
        let (_dir, paths, task, _repo) = setup("Sfamare il Gatto.md");
        let job = Job::new(&task, &paths);
        assert_eq!(job.branch, "ai/sfamare-il-gatto");
        assert_eq!(
            job.worktree,
            paths.cache.join("worktrees/gatto/sfamare-il-gatto")
        );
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
            "-p",
            "fai",
            "--permission-mode",
            "acceptEdits",
            "--add-dir",
            project.to_str().unwrap(),
            "--max-budget-usd",
            "5",
            "--allowedTools",
        ]);
        expected.extend(strings(&BASE_TOOLS));
        expected.push("Bash(cargo:*)".into());
        assert_eq!(args, expected);
    }

    /// Git vero, Claude finto: per i casi in cui conta come si comporta git.
    struct RealGit;

    impl Runner for RealGit {
        fn run(
            &self,
            program: &str,
            args: &[String],
            cwd: &Path,
            log: &Path,
        ) -> Result<bool, String> {
            match program {
                "git" => ProcessRunner.run(program, args, cwd, log),
                _ => Ok(true),
            }
        }
    }

    #[test]
    fn deleted_worktree_folder_is_recreated_on_rerun_with_real_git() {
        let (_dir, paths, task, _fake_repo) = setup("sfamare-gatto.md");
        let repo = paths.root.parent().unwrap().join("vero");
        let git = |args: &[&str], cwd: &Path| {
            let ok = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(cwd)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        fs::create_dir_all(&repo).unwrap();
        git(&["init", "-q"], &repo);
        git(&["commit", "-q", "--allow-empty", "-m", "init"], &repo);
        write(
            &paths.root.join("Gatto/.project.yml"),
            &format!("repo: '{}'\n", repo.display()),
        );
        let store = test_store(&paths.root);
        assert_eq!(
            run(&store, &paths, &task, &RealGit, today()),
            Ok(Status::Review)
        );
        fs::remove_dir_all(worktree(&paths)).unwrap();
        assert_eq!(
            run(&store, &paths, &task, &RealGit, today()),
            Ok(Status::Review),
            "{}",
            fs::read_to_string(paths.cache.join("logs/gatto-sfamare-gatto.log")).unwrap()
        );
        assert!(worktree(&paths).join(".git").exists());
    }
}
