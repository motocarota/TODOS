//! Non-interactive `todos ai …` commands, used by AI agents (for example the Claude Code `/todos`
//! skill) to read the AI queue and record status and reports in the task files.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use chrono::NaiveDate;
use serde_yaml_ng::{Mapping, Value};

use crate::store::{AiTask, Store};
use crate::task::{ListField, Priority, Status};

pub const USAGE: &str = "\
usage:
  todos                                      opens the UI
  todos ai projects                          lists the projects
  todos ai list <project>                    AI-assigned tasks still to do, as YAML
  todos ai status <file> <working|review|failed|none>
                                             sets the task's `status:`
  todos ai report <file>                     appends stdin to the task as \"## AI Report (date)\"
  todos ai body <file>                       replaces the task body (after the frontmatter)
                                             with stdin
  todos ai set <file> <field> <value>        sets a frontmatter field: title, priority
                                             (high|medium|low), status (as above), tags,
                                             assigned, depends_on (comma-separated lists,
                                             \"\" = empty; depends_on takes file names of
                                             tasks in the same project)
  todos ai create <project> <title> [--description <text>] [--parent <file>]
                                             creates a task with `author: AI` (a subtask of
                                             <file>, a path or a file name in <project>,
                                             with --parent); prints its path
";

/// Runs `args` (without the program name) and returns the exit code:
/// 0 = ok, 1 = error, 2 = wrong usage.
pub fn run(
    store: &Store,
    args: &[String],
    today: NaiveDate,
    input: &mut impl Read,
    out: &mut impl Write,
    err: &mut impl Write,
) -> u8 {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["ai", "projects"] => projects(store, out),
        ["ai", "list", project] => list(store, project, out, err),
        ["ai", "status", file, status] => set_status(store, file, status),
        ["ai", "report", file] => report(store, file, today, input),
        ["ai", "body", file] => body(store, file, input),
        ["ai", "set", file, field, value] => set_field(store, file, field, value),
        ["ai", "create", project, title, opts @ ..] => match CreateOpts::parse(opts) {
            Some(opts) => create(store, project, title, &opts, today, out),
            None => {
                let _ = err.write_all(USAGE.as_bytes());
                return 2;
            }
        },
        _ => {
            let _ = err.write_all(USAGE.as_bytes());
            return 2;
        }
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            let _ = writeln!(err, "todos: {e}");
            1
        }
    }
}

type CliResult = Result<(), Box<dyn std::error::Error>>;

fn projects(store: &Store, out: &mut impl Write) -> CliResult {
    for p in store.projects()? {
        writeln!(out, "{}", p.name)?;
    }
    Ok(())
}

fn list(store: &Store, name: &str, out: &mut impl Write, err: &mut impl Write) -> CliResult {
    let project = store
        .find_project(name)?
        .ok_or_else(|| format!("no such project: {name:?} (see `todos ai projects`)"))?;
    let queue = store.ai_queue(&project)?;
    for path in &queue.invalid {
        writeln!(err, "todos: invalid YAML, skipped: {}", path.display())?;
    }
    let mut doc = Mapping::new();
    doc.insert("project".into(), file_name(&project).into());
    doc.insert("root".into(), project.display().to_string().into());
    doc.insert(
        "tasks".into(),
        Value::Sequence(queue.tasks.iter().map(task_yaml).collect()),
    );
    out.write_all(serde_yaml_ng::to_string(&doc)?.as_bytes())?;
    Ok(())
}

fn task_yaml(t: &AiTask) -> Value {
    let e = &t.entry;
    let names = |paths: &[std::path::PathBuf]| {
        Value::Sequence(paths.iter().map(|p| file_name(p).into()).collect())
    };
    let mut m = Mapping::new();
    m.insert("file".into(), e.path.display().to_string().into());
    m.insert("title".into(), e.title.clone().into());
    m.insert("priority".into(), e.priority.label().to_lowercase().into());
    m.insert(
        "status".into(),
        e.status.map_or(Value::Null, |s| s.as_yaml().into()),
    );
    m.insert("depends_on".into(), names(&e.depends_on));
    m.insert("blocked_by".into(), names(&t.blocked_by));
    Value::Mapping(m)
}

fn set_status(store: &Store, file: &str, status: &str) -> CliResult {
    let status = match status.trim().to_ascii_lowercase().as_str() {
        "none" => None,
        s => Some(Status::parse(s).ok_or_else(|| {
            format!("invalid status: {status:?} (working, review, failed or none)")
        })?),
    };
    let path = store.task_file(Path::new(file))?;
    store.set_status(&path, status)?;
    Ok(())
}

fn report(store: &Store, file: &str, today: NaiveDate, input: &mut impl Read) -> CliResult {
    let path = store.task_file(Path::new(file))?;
    let mut text = String::new();
    input.read_to_string(&mut text)?;
    if text.trim().is_empty() {
        return Err("empty report: write it on stdin".into());
    }
    store.append_report(&path, today, &text)?;
    Ok(())
}

fn body(store: &Store, file: &str, input: &mut impl Read) -> CliResult {
    let path = store.task_file(Path::new(file))?;
    let mut text = String::new();
    input.read_to_string(&mut text)?;
    if text.trim().is_empty() {
        return Err("empty body: write the new body on stdin".into());
    }
    store.replace_body(&path, &text)?;
    Ok(())
}

fn set_field(store: &Store, file: &str, field: &str, value: &str) -> CliResult {
    let path = store.task_file(Path::new(file))?;
    let list = |value: &str| -> Vec<String> {
        let mut items: Vec<String> = Vec::new();
        for item in value.split(',').map(str::trim).filter(|i| !i.is_empty()) {
            if !items.iter().any(|i| i.eq_ignore_ascii_case(item)) {
                items.push(item.to_string());
            }
        }
        items
    };
    match field.trim().to_ascii_lowercase().as_str() {
        "title" => store.set_title(&path, value)?,
        "priority" => {
            let priority = Priority::parse(value)
                .ok_or_else(|| format!("invalid priority: {value:?} (high, medium or low)"))?;
            store.set_priority(&path, priority)?;
        }
        "status" => return set_status(store, file, value),
        "tags" => store.set_list(&path, ListField::Tags, &list(value))?,
        "assigned" => store.set_list(&path, ListField::Assigned, &list(value))?,
        "depends_on" | "depends-on" => {
            let project = path.parent().ok_or("task without a project")?;
            let mut deps = Vec::new();
            for name in list(value) {
                let dep = project_task(store, project, &name, "dependency")?;
                if dep == path {
                    return Err(format!(
                        "invalid dependency {name:?}: a task can't depend on itself"
                    )
                    .into());
                }
                deps.push(file_name(&dep));
            }
            store.set_list(&path, ListField::DependsOn, &deps)?;
        }
        "completed" => return Err(
            "`completed` is not editable from `todos ai`: completing a task is the user's approval"
                .into(),
        ),
        _ => {
            return Err(format!(
                "unknown field: {field:?} (title, priority, status, tags, assigned, depends_on)"
            )
            .into())
        }
    }
    Ok(())
}

/// Options of `todos ai create`, each at most once.
#[derive(Default)]
struct CreateOpts<'a> {
    description: Option<&'a str>,
    parent: Option<&'a str>,
}

impl<'a> CreateOpts<'a> {
    /// `None` on an unknown option, a missing value or a repeated option.
    fn parse(mut args: &[&'a str]) -> Option<Self> {
        let mut opts = Self::default();
        while let [flag, value, rest @ ..] = args {
            let slot = match *flag {
                "--description" => &mut opts.description,
                "--parent" => &mut opts.parent,
                _ => return None,
            };
            if slot.replace(value).is_some() {
                return None;
            }
            args = rest;
        }
        args.is_empty().then_some(opts)
    }
}

fn create(
    store: &Store,
    project: &str,
    title: &str,
    opts: &CreateOpts,
    today: NaiveDate,
    out: &mut impl Write,
) -> CliResult {
    let project = store
        .find_project(project)?
        .ok_or_else(|| format!("no such project: {project:?} (see `todos ai projects`)"))?;
    let parent = opts
        .parent
        .map(|p| project_task(store, &project, p, "parent"))
        .transpose()?;
    let body = opts.description.unwrap_or_default();
    let path = store.create_ai_task(&project, title, today, parent.as_deref(), body)?;
    writeln!(out, "{}", path.display())?;
    Ok(())
}

/// A task referenced by another one (`what`: "parent", "dependency"): `name` is a path, or a
/// bare file name inside `project`. It must be a task of the same project, since `depends_on`
/// holds only its file name.
fn project_task(store: &Store, project: &Path, name: &str, what: &str) -> Result<PathBuf, String> {
    let given = Path::new(name);
    let candidate = if given.components().count() == 1 {
        project.join(given)
    } else {
        given.to_path_buf()
    };
    let invalid = |why: String| format!("invalid {what} {name:?}: {why}");
    let path = store
        .task_file(&candidate)
        .map_err(|e| invalid(e.to_string()))?;
    let project = std::fs::canonicalize(project).map_err(|e| invalid(e.to_string()))?;
    if path.parent() != Some(project.as_path()) {
        return Err(invalid(format!(
            "not a task of project {}",
            file_name(&project)
        )));
    }
    Ok(path)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{fixture_root, test_store, today, write};
    use std::fs;

    /// (exit code, stdout, stderr)
    fn cli(root: &Path, args: &[&str], stdin: &str) -> (u8, String, String) {
        let store = test_store(root);
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(
            &store,
            &args,
            today(),
            &mut stdin.as_bytes(),
            &mut out,
            &mut err,
        );
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    #[test]
    fn projects_lists_names() {
        let dir = fixture_root();
        assert_eq!(
            cli(dir.path(), &["ai", "projects"], ""),
            (0, "General\nShopping\n".into(), String::new())
        );
    }

    #[test]
    fn list_prints_the_ai_queue_as_yaml() {
        let dir = fixture_root();
        let root = dir.path();
        write(
            &root.join("General/c.md"),
            "---\ntitle: C\npriority: high\nassigned: [AI]\nstatus: failed\ndepends_on: [a]\n---\n",
        );
        write(
            &root.join("General/d.md"),
            "---\ntitle: D\nassigned: [alice]\n---\n",
        );
        let (code, out, err) = cli(root, &["ai", "list", "general"], "");
        assert_eq!(code, 0, "{err}");
        let c = root.join("General/c.md");
        let general = root.join("General");
        assert_eq!(
            out,
            format!(
                "project: General\nroot: {}\ntasks:\n- file: {}\n  title: C\n  priority: high\n  status: failed\n  depends_on:\n  - a.md\n  blocked_by:\n  - a.md\n",
                general.display(),
                c.display()
            )
        );
        // `broken.md` has invalid YAML.
        assert!(err.contains("broken.md"), "{err}");
    }

    #[test]
    fn list_of_a_missing_project_fails() {
        let dir = fixture_root();
        let (code, _, err) = cli(dir.path(), &["ai", "list", "Nope"], "");
        assert_eq!(code, 1);
        assert!(err.contains("no such project"), "{err}");
    }

    #[test]
    fn status_and_report_update_the_task() {
        let dir = fixture_root();
        let a = dir.path().join("General/a.md");
        let a_str = a.to_str().unwrap();
        assert_eq!(
            cli(dir.path(), &["ai", "status", a_str, "Working"], "").0,
            0
        );
        assert_eq!(cli(dir.path(), &["ai", "report", a_str], "done\n").0, 0);
        assert_eq!(cli(dir.path(), &["ai", "status", a_str, "review"], "").0, 0);
        let content = fs::read_to_string(&a).unwrap();
        assert!(content.contains("\nstatus: review\n---\n"), "{content}");
        assert!(
            content.ends_with("\n## AI Report (2026-12-10)\n\ndone\n"),
            "{content}"
        );
        assert_eq!(cli(dir.path(), &["ai", "status", a_str, "none"], "").0, 0);
        assert!(fs::read_to_string(&a).unwrap().contains("\nstatus:\n"));
    }

    #[test]
    fn rejects_bad_status_empty_report_and_files_outside_tasks() {
        let dir = fixture_root();
        let root = dir.path();
        write(&root.join("General/NOTES/n.md"), "note\n");
        let a = root.join("General/a.md");
        let before = fs::read_to_string(&a).unwrap();
        let (code, _, err) = cli(root, &["ai", "status", a.to_str().unwrap(), "nope"], "");
        assert_eq!(code, 1);
        assert!(err.contains("invalid status"), "{err}");
        assert_eq!(
            cli(root, &["ai", "report", a.to_str().unwrap()], " \n").0,
            1
        );
        assert_eq!(fs::read_to_string(&a).unwrap(), before);
        let note = root.join("General/NOTES/n.md");
        assert_eq!(
            cli(
                root,
                &["ai", "status", note.to_str().unwrap(), "working"],
                ""
            )
            .0,
            1
        );
        assert_eq!(fs::read_to_string(&note).unwrap(), "note\n");
    }

    #[test]
    fn create_writes_an_ai_authored_task_and_prints_its_path() {
        let dir = fixture_root();
        let root = dir.path();
        // stdin is never read: the description comes only from `--description`.
        let (code, out, err) = cli(
            root,
            &[
                "ai",
                "create",
                "general",
                "Add tests",
                "--description",
                "Cover the parser.\n\nEdge cases too.",
            ],
            "ignored",
        );
        assert_eq!(code, 0, "{err}");
        let path = root.join("General/add-tests.md");
        assert_eq!(out, format!("{}\n", path.display()));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "---\ntitle: Add tests\ncreated: 2026-12-10\ncompleted:\ntags: []\nauthor: AI\n---\n\nCover the parser.\n\nEdge cases too.\n"
        );
        // Without a description.
        let (code, out, _) = cli(root, &["ai", "create", "General", "Add tests"], "");
        assert_eq!(code, 0);
        let second = root.join("General/add-tests-2.md");
        assert_eq!(out, format!("{}\n", second.display()));
        assert!(fs::read_to_string(&second)
            .unwrap()
            .ends_with("author: AI\n---\n"));
    }

    #[test]
    fn create_child_task_by_file_name_or_path() {
        let dir = fixture_root();
        let root = dir.path();
        let a = root.join("General/a.md");
        let by_path = [
            "ai",
            "create",
            "General",
            "Child one",
            "--parent",
            a.to_str().unwrap(),
        ];
        let by_name = [
            "ai",
            "create",
            "General",
            "Child two",
            "--description",
            "d",
            "--parent",
            "a.md",
        ];
        for (args, file) in [
            (&by_path[..], "child-one.md"),
            (&by_name[..], "child-two.md"),
        ] {
            let (code, _, err) = cli(root, args, "");
            assert_eq!(code, 0, "{err}");
            let text = fs::read_to_string(root.join("General").join(file)).unwrap();
            assert!(
                text.contains("\ndepends_on: ['a.md']\nauthor: AI\n"),
                "{text}"
            );
        }
    }

    #[test]
    fn create_rejects_bad_project_title_parent_and_options() {
        let dir = fixture_root();
        let root = dir.path();
        write(&root.join("General/NOTES/n.md"), "note\n");
        let (code, _, err) = cli(root, &["ai", "create", "Nope", "x"], "");
        assert_eq!(code, 1);
        assert!(err.contains("no such project"), "{err}");
        let (code, _, err) = cli(root, &["ai", "create", "General", " ?? "], "");
        assert_eq!(code, 1);
        assert!(err.contains("Invalid title"), "{err}");
        let milk = root.join("Shopping/milk.md");
        let note = root.join("General/NOTES/n.md");
        for parent in ["missing.md", milk.to_str().unwrap(), note.to_str().unwrap()] {
            let (code, _, err) = cli(
                root,
                &["ai", "create", "General", "x", "--parent", parent],
                "",
            );
            assert_eq!(code, 1, "parent {parent}");
            assert!(err.contains("parent"), "{err}");
        }
        assert!(!root.join("General/x.md").exists());
        for args in [
            &["ai", "create", "General", "x", "--parent"][..],
            &["ai", "create", "General", "x", "--nope", "1"],
            &["ai", "create", "General"],
        ] {
            assert_eq!(cli(root, args, "").0, 2, "{args:?}");
        }
    }

    #[test]
    fn body_replaces_only_the_body() {
        let dir = fixture_root();
        let root = dir.path();
        let a = root.join("General/a.md");
        let a_str = a.to_str().unwrap();
        assert_eq!(cli(root, &["ai", "report", a_str], "old report").0, 0);
        let (code, _, err) = cli(root, &["ai", "body", a_str], "New spec.\n\n- item\n");
        assert_eq!(code, 0, "{err}");
        assert_eq!(
            fs::read_to_string(&a).unwrap(),
            "---\ntitle: buy cat food\ncreated: 2026-01-01\ncompleted:\ntags: [cat]\n---\n\nNew spec.\n\n- item\n"
        );
        let before = fs::read_to_string(&a).unwrap();
        let (code, _, err) = cli(root, &["ai", "body", a_str], " \n");
        assert_eq!(code, 1);
        assert!(err.contains("empty body"), "{err}");
        assert_eq!(fs::read_to_string(&a).unwrap(), before);
    }

    #[test]
    fn set_edits_frontmatter_fields() {
        let dir = fixture_root();
        let root = dir.path();
        let a = root.join("General/a.md");
        let a_str = a.to_str().unwrap();
        for (field, value) in [
            ("title", "buy dog food"),
            ("priority", "HIGH"),
            ("status", "working"),
            ("tags", "pets, urgent, Pets,"),
            ("assigned", "AI,alice"),
            ("depends_on", "b.md"),
        ] {
            let (code, _, err) = cli(root, &["ai", "set", a_str, field, value], "");
            assert_eq!(code, 0, "{field}: {err}");
        }
        assert_eq!(
            fs::read_to_string(&a).unwrap(),
            "---\ntitle: buy dog food\ncreated: 2026-01-01\ncompleted:\ntags: [pets, urgent]\npriority: high\nstatus: working\nassigned: [AI, alice]\ndepends_on: ['b.md']\n---\n"
        );
        // An empty value clears a list.
        assert_eq!(cli(root, &["ai", "set", a_str, "depends_on", ""], "").0, 0);
        assert!(fs::read_to_string(&a)
            .unwrap()
            .contains("\ndepends_on: []\n"));
    }

    #[test]
    fn set_rejects_bad_fields_and_values() {
        let dir = fixture_root();
        let root = dir.path();
        let a = root.join("General/a.md");
        let a_str = a.to_str().unwrap();
        let milk = root.join("Shopping/milk.md");
        let before = fs::read_to_string(&a).unwrap();
        for (field, value, msg) in [
            ("completed", "2026-12-10", "user's approval"),
            ("nope", "x", "unknown field"),
            ("priority", "urgent", "invalid priority"),
            ("status", "done", "invalid status"),
            ("title", "  ", "can't be empty"),
            ("depends_on", "missing.md", "invalid dependency"),
            ("depends_on", milk.to_str().unwrap(), "invalid dependency"),
            ("depends_on", "a.md", "itself"),
        ] {
            let (code, _, err) = cli(root, &["ai", "set", a_str, field, value], "");
            assert_eq!(code, 1, "{field} {value}");
            assert!(err.contains(msg), "{field} {value}: {err}");
        }
        assert_eq!(fs::read_to_string(&a).unwrap(), before);
        let broken = root.join("General/broken.md");
        let (code, _, err) = cli(
            root,
            &["ai", "set", broken.to_str().unwrap(), "tags", "x"],
            "",
        );
        assert_eq!(code, 1);
        assert!(err.contains("invalid YAML"), "{err}");
        assert_eq!(cli(root, &["ai", "set", a_str, "tags"], "").0, 2);
    }

    #[test]
    fn unknown_command_prints_usage() {
        let dir = fixture_root();
        let (code, out, err) = cli(dir.path(), &["ai", "nope"], "");
        assert_eq!((code, out.as_str()), (2, ""));
        assert!(err.starts_with("usage:"), "{err}");
    }
}
