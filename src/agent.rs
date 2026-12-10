//! `todos agent-run <task>`: fa lavorare Claude Code su un task in un git worktree dedicato.
//!
//! Claude è confinato nel worktree: non vede la cartella dei task, riceve il testo del task nel
//! prompt e restituisce il report come risposta finale, che questo processo aggiunge al task.
//! Solo questo processo scrive il file del task (`status`, `ai_branch`, report).

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use chrono::NaiveDate;

use crate::config::ProjectConfig;
use crate::store::{Store, AI_ASSIGNEE, NOTES_DIR};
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

/// Comandi negati anche se `allowed_tools` del progetto li permetterebbe: Claude resta sul suo
/// branch e nel suo worktree, e non pubblica niente.
const DENIED_TOOLS: [&str; 7] = [
    "Bash(git push:*)",
    "Bash(git merge:*)",
    "Bash(git rebase:*)",
    "Bash(git checkout:*)",
    "Bash(git switch:*)",
    "Bash(git worktree:*)",
    "Bash(git branch:*)",
];

/// `root` = `~/.TODOS`; `cache` = `~/.cache/todos` (worktree e log: fuori da `root`, così il
/// watcher della TUI non ricarica a ogni riga di log).
#[derive(Debug, Clone)]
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
    /// Risposta finale di Claude (il report), prima di essere aggiunta al task.
    pub report: PathBuf,
    /// Tenuto bloccato per tutta l'esecuzione: un secondo `agent-run` sullo stesso task rinuncia.
    pub lock: PathBuf,
}

impl Job {
    pub fn new(task: &Path, paths: &Paths) -> Job {
        let project = task.parent().map(Path::to_path_buf).unwrap_or_default();
        let slug = slug_of(task.file_stem(), "task");
        let project_slug = slug_of(project.file_name(), "progetto");
        let logs = paths.cache.join("logs");
        Job {
            task: task.to_path_buf(),
            branch: format!("ai/{slug}"),
            worktree: paths
                .cache
                .join("worktrees")
                .join(&project_slug)
                .join(&slug),
            log: logs.join(format!("{project_slug}-{slug}.log")),
            report: logs.join(format!("{project_slug}-{slug}.report.md")),
            lock: logs.join(format!("{project_slug}-{slug}.lock")),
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
    /// Esegue `program args` in `cwd`; `Ok(true)` se termina con successo. Lo stderr va sempre
    /// in `log`; lo stdout in `out` se c'è, altrimenti in `log`.
    fn run(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
        log: &Path,
        out: Option<&Path>,
    ) -> Result<bool, String>;
}

pub struct ProcessRunner;

impl Runner for ProcessRunner {
    fn run(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
        log: &Path,
        out: Option<&Path>,
    ) -> Result<bool, String> {
        let append = |path: &Path| {
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(|e| format!("{}: {e}", path.display()))
        };
        let err = append(log)?;
        let stdout = match out {
            Some(out) => File::create(out).map_err(|e| format!("{}: {e}", out.display()))?,
            None => append(log)?,
        };
        Command::new(program)
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(err)
            .status()
            .map(|s| s.success())
            .map_err(|e| format!("{program}: {e}"))
    }
}

/// Istruzioni generali (`AGENTS.md`), dati del lavoro e testo del task. Inizia sempre con una
/// riga fissa, così un `AGENTS.md` che comincia con `-` non viene letto come un'opzione.
pub fn build_prompt(agents_md: &str, job: &Job, task_text: &str, today: NaiveDate) -> String {
    format!(
        "Sei un agente AI che lavora su un solo task dell'app TODOS.\n\n\
         {agents_md}\n\n---\n\n# Il tuo task\n\n\
         - Worktree in cui lavori (directory corrente): {}\n\
         - Branch: {}\n\
         - Data di oggi: {}\n\n\
         Contenuto del file del task:\n\n````markdown\n{}\n````\n",
        job.worktree.display(),
        job.branch,
        today.format("%Y-%m-%d"),
        task_text.trim_end()
    )
}

/// Il prompt va subito dopo `-p`; le liste di strumenti (che accettano più valori) in fondo.
/// Niente impostazioni utente (permessi, hook, plugin) né server MCP: solo il repo.
pub fn claude_args(prompt: &str, cfg: &ProjectConfig) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-p".into(),
        prompt.into(),
        "--permission-mode".into(),
        "acceptEdits".into(),
        "--setting-sources".into(),
        "project".into(),
        "--strict-mcp-config".into(),
        "--max-budget-usd".into(),
        cfg.max_budget_usd.to_string(),
        "--disallowedTools".into(),
    ];
    args.extend(DENIED_TOOLS.iter().map(|t| t.to_string()));
    args.push("--allowedTools".into());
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

/// Prova a prendere il lock del task. `Ok(None)` se un altro `agent-run` lo tiene già.
/// Il lock si libera chiudendo il file (anche se il processo muore).
pub fn try_lock(job: &Job) -> Result<Option<File>, String> {
    if let Some(dir) = job.lock.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&job.lock)
        .map_err(|e| format!("{}: {e}", job.lock.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(format!("{}: {e}", job.lock.display())),
    }
}

/// Un `agent-run` sta lavorando su questo task adesso.
pub fn is_running(task: &Path, paths: &Paths) -> bool {
    let task = fs::canonicalize(task).unwrap_or_else(|_| task.to_path_buf());
    matches!(try_lock(&Job::new(&task, paths)), Ok(None))
}

/// Prende in carico il task (`status: working`), prepara il worktree, lancia Claude, aggiunge il
/// suo report al task e alla fine imposta `review` (uscita 0) o `failed`. Rifiuta, senza toccare
/// niente, file che non sono task di un progetto in `root`, task non assegnati ad AI e task su cui sta
/// già lavorando un altro `agent-run`. Ogni errore finisce anche nel log.
pub fn run(
    store: &Store,
    paths: &Paths,
    task: &Path,
    runner: &dyn Runner,
    today: NaiveDate,
) -> Result<Status, String> {
    let task = project_task(task, &paths.root)?;
    let job = Job::new(&task, paths);
    let Some(_lock) = try_lock(&job)? else {
        return Err("Claude sta già lavorando su questo task".into());
    };
    let outcome = claim(store, &job).and_then(|()| {
        let result = work(store, paths, &job, runner, today);
        add_report(store, &job, today);
        let status = match result {
            Ok(true) => Status::Review,
            _ => Status::Failed,
        };
        store
            .set_status(&job.task, Some(status))
            .map_err(|e| e.to_string())?;
        result.map(|_| status)
    });
    if let Err(e) = &outcome {
        append_log(&job.log, e);
    }
    outcome
}

/// Path canonico di `task` se è un file `.md` visibile direttamente dentro una cartella progetto
/// di `root` (quindi non una nota, non un file fuori dai progetti).
fn project_task(task: &Path, root: &Path) -> Result<PathBuf, String> {
    let task = fs::canonicalize(task)
        .map_err(|e| format!("file del task non trovato: {}: {e}", task.display()))?;
    let root = fs::canonicalize(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let project = task.parent();
    let name = task.file_name().map(|n| n.to_string_lossy().into_owned());
    let ok = project.and_then(Path::parent) == Some(root.as_path())
        && project
            .and_then(Path::file_name)
            .is_some_and(|p| p != NOTES_DIR)
        && name.is_some_and(|n| n.ends_with(".md") && !n.starts_with('.'))
        && task.is_file();
    if ok {
        Ok(task)
    } else {
        Err(format!(
            "{} non è un task di un progetto in {}",
            task.display(),
            root.display()
        ))
    }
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
        return Err(format!("il task non è assegnato a {AI_ASSIGNEE}"));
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
    let task_text = store.read_task(&job.task).map_err(|e| e.to_string())?;
    add_worktree(runner, job, &cfg)?;
    let _ = fs::remove_file(&job.report);
    let prompt = build_prompt(&agents_md, job, &task_text, today);
    runner.run(
        "claude",
        &claude_args(&prompt, &cfg),
        &job.worktree,
        &job.log,
        Some(&job.report),
    )
}

/// Aggiunge al task la risposta finale di Claude, se c'è.
fn add_report(store: &Store, job: &Job, today: NaiveDate) {
    let Ok(report) = fs::read_to_string(&job.report) else {
        return;
    };
    if report.trim().is_empty() {
        return;
    }
    if let Err(e) = store.append_report(&job.task, today, &report) {
        append_log(&job.log, &format!("report non aggiunto al task: {e}"));
    }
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
        None,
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
    if runner.run("git", &new_branch, &cfg.repo, &job.log, None)? {
        return Ok(());
    }
    let existing: Vec<String> = vec!["worktree".into(), "add".into(), wt, job.branch.clone()];
    if runner.run("git", &existing, &cfg.repo, &job.log, None)? {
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

    const REPORT: &str = "Fatto tutto.\n";

    /// Registra i comandi (tranne `git worktree prune`) e il contenuto del task in quel momento;
    /// risponde con `results` (poi `Ok(true)`) e scrive `REPORT` come output di Claude.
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
            out: Option<&Path>,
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
            if let Some(out) = out {
                fs::write(out, REPORT).unwrap();
            }
            self.results.borrow_mut().pop_front().unwrap_or(Ok(true))
        }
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
            out: Option<&Path>,
        ) -> Result<bool, String> {
            match program {
                "git" => ProcessRunner.run(program, args, cwd, log, out),
                _ => Ok(true),
            }
        }
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// root/Gatto/<file> assegnato ad AI, progetto configurato; cache accanto a root.
    /// Il path del task è canonico, come lo usa `run`.
    fn setup(file: &str) -> (tempfile::TempDir, Paths, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let root = base.join("todos");
        let project = root.join("Gatto");
        let repo = configure_project(&project);
        let task = project.join(file);
        write(
            &task,
            "---\ntitle: Sfamare gatto\nassigned: [AI]\n---\nCrocchette alle 8.\n",
        );
        let paths = Paths {
            root,
            cache: base.join("cache"),
        };
        (dir, paths, task, repo)
    }

    fn worktree(paths: &Paths) -> PathBuf {
        paths.cache.join("worktrees/gatto/sfamare-gatto")
    }

    #[test]
    fn successful_run_claims_task_then_appends_report_and_moves_it_to_review() {
        let (_dir, paths, task, repo) = setup("sfamare-gatto.md");
        let runner = FakeRunner::new(&task, vec![]);
        let store = test_store(&paths.root);
        assert_eq!(
            run(&store, &paths, &task, &runner, today()),
            Ok(Status::Review)
        );

        let content = fs::read_to_string(&task).unwrap();
        assert_eq!(
            content,
            "---\ntitle: Sfamare gatto\nassigned: [AI]\nstatus: review\nai_branch: ai/sfamare-gatto\n---\nCrocchette alle 8.\n\n## Report AI (2026-12-10)\n\nFatto tutto.\n"
        );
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
        let prompt = &args[1];
        assert!(!prompt.starts_with('-'), "{prompt}");
        assert!(
            prompt.contains("# Istruzioni per gli agenti AI"),
            "{prompt}"
        );
        assert!(prompt.contains("Crocchette alle 8.") && prompt.contains("ai/sfamare-gatto"));
        assert!(
            !prompt.contains(paths.root.to_str().unwrap()),
            "Claude non riceve la cartella dei task:\n{prompt}"
        );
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
    fn task_not_assigned_to_ai_is_refused_untouched() {
        let (_dir, paths, task, _repo) = setup("sfamare-gatto.md");
        let original = "---\ntitle: Sfamare gatto\ntags: [gatto, AI]\nassigned: [pippo]\n---\n";
        write(&task, original);
        let runner = FakeRunner::new(&task, vec![]);
        let err = run(&test_store(&paths.root), &paths, &task, &runner, today()).unwrap_err();
        assert!(err.contains("non è assegnato a AI"), "{err}");
        assert_eq!(fs::read_to_string(&task).unwrap(), original);
        assert!(runner.calls.borrow().is_empty());
    }

    #[test]
    fn only_tasks_of_a_project_in_root_are_accepted() {
        let (dir, paths, task, _repo) = setup("sfamare-gatto.md");
        let ai = "---\ntitle: x\nassigned: [AI]\n---\n";
        let note = paths.root.join("Gatto/NOTES/nota.md");
        let outside = dir.path().join("altrove/x.md");
        let loose = paths.root.join("sciolto.md");
        for path in [&note, &outside, &loose] {
            write(path, ai);
            let runner = FakeRunner::new(&task, vec![]);
            let err = run(&test_store(&paths.root), &paths, path, &runner, today()).unwrap_err();
            assert!(err.contains("non è un task"), "{path:?}: {err}");
            assert_eq!(fs::read_to_string(path).unwrap(), ai);
            assert!(runner.calls.borrow().is_empty());
        }
        let missing = paths.root.join("Gatto/manca.md");
        let runner = FakeRunner::new(&task, vec![]);
        let err = run(&test_store(&paths.root), &paths, &missing, &runner, today()).unwrap_err();
        assert!(err.contains("non trovato"), "{err}");
    }

    #[test]
    fn relative_task_path_is_resolved() {
        let (_dir, paths, task, _repo) = setup("sfamare-gatto.md");
        let runner = FakeRunner::new(&task, vec![]);
        let relative = task
            .strip_prefix(std::env::current_dir().unwrap())
            .map(Path::to_path_buf);
        // Il tempdir sta quasi sempre fuori dalla cartella corrente: si usa un path con `..`.
        let via_dots = paths.root.join("Gatto/../Gatto/sfamare-gatto.md");
        let path = relative.unwrap_or(via_dots);
        assert_eq!(
            run(&test_store(&paths.root), &paths, &path, &runner, today()),
            Ok(Status::Review)
        );
    }

    #[test]
    fn second_run_is_refused_while_the_first_holds_the_lock() {
        let (_dir, paths, task, _repo) = setup("sfamare-gatto.md");
        let job = Job::new(&task, &paths);
        assert!(!is_running(&task, &paths));
        let held = try_lock(&job).unwrap().expect("lock libero");
        assert!(is_running(&task, &paths));
        let runner = FakeRunner::new(&task, vec![]);
        let store = test_store(&paths.root);
        let err = run(&store, &paths, &task, &runner, today()).unwrap_err();
        assert!(err.contains("sta già lavorando"), "{err}");
        assert!(runner.calls.borrow().is_empty());
        assert!(!fs::read_to_string(&task).unwrap().contains("status:"));
        drop(held);
        assert!(!is_running(&task, &paths));
        assert_eq!(
            run(&store, &paths, &task, &runner, today()),
            Ok(Status::Review)
        );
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
    fn custom_agents_md_is_kept_and_used_even_if_it_starts_with_a_dash() {
        let (_dir, paths, task, _repo) = setup("sfamare-gatto.md");
        write(&paths.root.join(AGENTS_FILE), "---\n- mie regole\n");
        let runner = FakeRunner::new(&task, vec![]);
        run(&test_store(&paths.root), &paths, &task, &runner, today()).unwrap();
        let prompt = runner.calls.borrow()[1].1[1].clone();
        assert!(
            prompt.contains("- mie regole") && !prompt.starts_with('-'),
            "{prompt}"
        );
        assert_eq!(
            fs::read_to_string(paths.root.join(AGENTS_FILE)).unwrap(),
            "---\n- mie regole\n"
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
    fn claude_runs_isolated_in_the_worktree_within_budget() {
        let (_dir, _paths, _task, repo) = setup("sfamare-gatto.md");
        let cfg = ProjectConfig {
            repo,
            base: None,
            max_budget_usd: DEFAULT_BUDGET_USD,
            allowed_tools: vec!["Bash(cargo:*)".into()],
        };
        let args = claude_args("fai", &cfg);
        let mut expected = strings(&[
            "-p",
            "fai",
            "--permission-mode",
            "acceptEdits",
            "--setting-sources",
            "project",
            "--strict-mcp-config",
            "--max-budget-usd",
            "5",
            "--disallowedTools",
        ]);
        expected.extend(strings(&DENIED_TOOLS));
        expected.push("--allowedTools".into());
        expected.extend(strings(&BASE_TOOLS));
        expected.push("Bash(cargo:*)".into());
        assert_eq!(args, expected);
        assert!(!args.iter().any(|a| a == "--add-dir"));
        assert!(DENIED_TOOLS.contains(&"Bash(git push:*)"));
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
