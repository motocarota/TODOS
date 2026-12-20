//! Parsing and editing of a single task file: YAML frontmatter + markdown body.
//! Pure functions on strings: `store` does the I/O.

use chrono::NaiveDate;
use serde_yaml_ng::{Mapping, Value};

/// Metadata read from the frontmatter. Missing fields stay `None`/empty:
/// defaults (file name, file date) are applied by `store`, which knows the file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Meta {
    pub title: Option<String>,
    pub created: Option<NaiveDate>,
    pub completed: bool,
    pub tags: Vec<String>,
    /// Assignees (`assigned:`), a list or comma-separated text like `tags`.
    pub assigned: Vec<String>,
    pub priority: Priority,
    /// File names (in the same project) of the required tasks, as written in the file.
    pub depends_on: Vec<String>,
    /// AI work status (`status:`).
    pub status: Option<Status>,
}

/// Priority of a task. Optional `priority:` field; missing or unknown = `Medium`.
/// The variant order is the display order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    High,
    #[default]
    Medium,
    Low,
}

impl Priority {
    /// Reads a value like `high`/`HIGH`/` Low `; any other value = `None`.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "high" => Some(Self::High),
            "medium" => Some(Self::Medium),
            "low" => Some(Self::Low),
            _ => None,
        }
    }

    /// Cycle of the `p` key: MEDIUM → HIGH → LOW → MEDIUM.
    pub fn next(self) -> Self {
        match self {
            Self::Medium => Self::High,
            Self::High => Self::Low,
            Self::Low => Self::Medium,
        }
    }

    /// Label for the UI.
    pub fn label(self) -> &'static str {
        match self {
            Self::High => "HIGH",
            Self::Medium => "MEDIUM",
            Self::Low => "LOW",
        }
    }

    /// Value written to the file.
    fn as_yaml(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }
}

/// Work status (`status:`), written by whoever works on the task outside the app (for example
/// an AI agent). The app only reads it. Missing, empty or unknown = no status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    /// An agent is working on it.
    Working,
    /// The agent is done: to be tested and approved.
    Review,
    /// The agent stopped with an error.
    Failed,
}

impl Status {
    /// Value read from the file (case-insensitive); unknown = `None`.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "working" => Some(Self::Working),
            "review" => Some(Self::Review),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }

    /// Value written to the file.
    pub fn as_yaml(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Review => "review",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed {
    Valid(Meta),
    /// Frontmatter present but the YAML is invalid, or not a mapping.
    Invalid,
}

/// Byte positions of the frontmatter inside the content.
struct Frontmatter {
    /// Start of the YAML (right after the opening `---` line).
    yaml_start: usize,
    /// Start of the closing `---` line.
    close_start: usize,
    /// Line terminator of the opening line ("\n" or "\r\n").
    eol: &'static str,
}

/// Lines with their start offset; each line includes its own terminator.
fn lines_with_offsets(s: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut start = 0;
    s.split_inclusive('\n').map(move |line| {
        let at = start;
        start += line.len();
        (at, line)
    })
}

fn is_fence(line: &str) -> bool {
    line.trim_end() == "---"
}

const BOM: char = '\u{feff}';

/// Byte length of the leading UTF-8 BOM (0 if absent).
fn bom_len(content: &str) -> usize {
    if content.starts_with(BOM) {
        BOM.len_utf8()
    } else {
        0
    }
}

fn locate_frontmatter(content: &str) -> Option<Frontmatter> {
    let skip = bom_len(content);
    let mut lines = lines_with_offsets(&content[skip..]);
    let (_, first) = lines.next()?;
    if !is_fence(first) || !first.ends_with('\n') {
        return None;
    }
    let eol = if first.ends_with("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let yaml_start = skip + first.len();
    lines
        .find(|(_, line)| is_fence(line))
        .map(|(at, _)| Frontmatter {
            yaml_start,
            close_start: skip + at,
            eol,
        })
}

pub fn parse_meta(content: &str) -> Parsed {
    let Some(fm) = locate_frontmatter(content) else {
        return Parsed::Valid(Meta::default());
    };
    let yaml = &content[fm.yaml_start..fm.close_start];
    if yaml.trim().is_empty() {
        return Parsed::Valid(Meta::default());
    }
    match serde_yaml_ng::from_str::<Value>(yaml) {
        Ok(Value::Null) => Parsed::Valid(Meta::default()),
        Ok(Value::Mapping(map)) => Parsed::Valid(meta_from_mapping(&map)),
        _ => Parsed::Invalid,
    }
}

fn meta_from_mapping(map: &Mapping) -> Meta {
    Meta {
        title: map.get("title").and_then(scalar_to_string),
        created: map
            .get("created")
            .and_then(scalar_to_string)
            .and_then(|s| parse_date(&s)),
        completed: map.get("completed").is_some_and(is_truthy),
        tags: map.get("tags").map(string_list).unwrap_or_default(),
        assigned: map.get("assigned").map(string_list).unwrap_or_default(),
        priority: map
            .get("priority")
            .and_then(scalar_to_string)
            .and_then(|s| Priority::parse(&s))
            .unwrap_or_default(),
        depends_on: map
            .get("depends_on")
            .or_else(|| map.get("depends on"))
            .map(string_list)
            .unwrap_or_default(),
        status: map
            .get("status")
            .and_then(scalar_to_string)
            .and_then(|s| Status::parse(&s)),
    }
}

fn scalar_to_string(v: &Value) -> Option<String> {
    let s = match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => return None,
    };
    (!s.is_empty()).then_some(s)
}

fn parse_date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok()
}

/// Any non-empty value counts as completed; an explicit `false` does not.
fn is_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.trim().is_empty(),
        Value::Sequence(s) => !s.is_empty(),
        Value::Mapping(m) => !m.is_empty(),
        _ => true,
    }
}

/// List of strings: a YAML sequence or a comma-separated string.
fn string_list(v: &Value) -> Vec<String> {
    match v {
        Value::Sequence(items) => items.iter().filter_map(scalar_to_string).collect(),
        Value::String(s) => s
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(String::from)
            .collect(),
        _ => Vec::new(),
    }
}

/// Content of a newly created task: frontmatter only, no body.
/// A subtask additionally has `depends_on` with the file name of the parent task.
pub fn render_new(title: &str, created: NaiveDate, parent: Option<&str>) -> String {
    render_frontmatter(title, created, None, parent, "\n")
}

/// Content of a task created by an AI agent (`todos ai create`): like `render_new` (subtask of
/// `parent` if given), plus `author: AI`, followed by `body` (blank lines around it trimmed;
/// omitted if empty).
pub fn render_ai_task(title: &str, created: NaiveDate, parent: Option<&str>, body: &str) -> String {
    let mut out = render_new(title, created, parent);
    let close = out.len() - "---\n".len();
    out.insert_str(close, "author: AI\n");
    let body = body.trim_start_matches(['\r', '\n']).trim_end();
    if !body.is_empty() {
        out.push('\n');
        out.push_str(body);
        out.push('\n');
    }
    out
}

/// Content of a newly created note: like a task, but without `completed:` because a note
/// cannot be completed.
pub fn render_note(title: &str, created: NaiveDate) -> String {
    format!(
        "---\ntitle: {}\ncreated: {}\ntags: []\n---\n",
        yaml_scalar(title),
        created.format("%Y-%m-%d")
    )
}

fn render_frontmatter(
    title: &str,
    created: NaiveDate,
    completed: Option<NaiveDate>,
    parent: Option<&str>,
    eol: &str,
) -> String {
    let mut lines = vec![
        "---".to_string(),
        format!("title: {}", yaml_scalar(title)),
        format!("created: {}", created.format("%Y-%m-%d")),
        completed_line(completed),
        "tags: []".to_string(),
    ];
    if let Some(parent) = parent {
        // Always in single quotes: valid YAML whatever the file name is.
        lines.push(format!("depends_on: ['{}']", parent.replace('\'', "''")));
    }
    lines.push("---".to_string());
    let mut out = lines.join(eol);
    out.push_str(eol);
    out
}

fn completed_line(completed: Option<NaiveDate>) -> String {
    match completed {
        Some(d) => format!("completed: {}", d.format("%Y-%m-%d")),
        None => "completed:".to_string(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EditError {
    #[error("⚠ invalid YAML: fix the file in Sublime before editing it from the app")]
    InvalidFrontmatter,
    #[error("can't edit `completed:` without risking corrupting the file")]
    UnsafeEdit,
}

/// Sets (`Some(date)`) or clears (`None`) `completed:` by editing only that line.
/// `fallback_title` and `fallback_created` are used only if the file has no frontmatter:
/// in that case the frontmatter is prepended and the body is left unchanged.
pub fn set_completed(
    content: &str,
    completed: Option<NaiveDate>,
    fallback_title: &str,
    fallback_created: NaiveDate,
) -> Result<String, EditError> {
    let line = completed_line(completed);
    set_field(
        content,
        "completed",
        &line,
        fallback_title,
        fallback_created,
        |m| m.completed == completed.is_some(),
    )
}

/// Sets `priority:` by editing only that line (same rules as `set_completed`).
pub fn set_priority(
    content: &str,
    priority: Priority,
    fallback_title: &str,
    fallback_created: NaiveDate,
) -> Result<String, EditError> {
    let line = format!("priority: {}", priority.as_yaml());
    set_field(
        content,
        "priority",
        &line,
        fallback_title,
        fallback_created,
        |m| m.priority == priority,
    )
}

/// Sets `title:` by editing only that line (same rules as `set_completed`).
pub fn set_title(
    content: &str,
    title: &str,
    fallback_title: &str,
    fallback_created: NaiveDate,
) -> Result<String, EditError> {
    let line = format!("title: {}", yaml_scalar(title));
    set_field(
        content,
        "title",
        &line,
        fallback_title,
        fallback_created,
        |m| m.title.as_deref() == Some(title),
    )
}

/// Sets (`Some`) or clears (`None`) `status:` by editing only that line (same rules as
/// `set_completed`).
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
    set_field(
        content,
        "status",
        &line,
        fallback_title,
        fallback_created,
        |m| m.status == status,
    )
}

/// Appends `## AI Report (<date>)` followed by `text` to the end of the body, separated by a
/// blank line from what comes before. The rest of the file (frontmatter included) is unchanged.
pub fn append_report(content: &str, date: NaiveDate, text: &str) -> String {
    let eol = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut out = content.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push_str(eol);
    }
    if !out.is_empty() {
        out.push_str(eol);
    }
    out.push_str(&format!(
        "## AI Report ({}){eol}{eol}",
        date.format("%Y-%m-%d")
    ));
    let body = text.trim_matches(['\r', '\n']);
    for line in body.lines() {
        out.push_str(line);
        out.push_str(eol);
    }
    out
}

/// Replaces the body (everything after the frontmatter) with `body` (blank lines around it
/// trimmed), separated from the frontmatter by a blank line; an empty `body` leaves only the
/// frontmatter. Without frontmatter the whole content is replaced (a leading BOM is kept).
/// Line endings follow the file's.
pub fn replace_body(content: &str, body: &str) -> String {
    let eol = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let bom = bom_len(content);
    let head_end = match locate_frontmatter(content) {
        Some(fm) => {
            let close = &content[fm.close_start..];
            fm.close_start + close.find('\n').map_or(close.len(), |i| i + 1)
        }
        None => bom,
    };
    let mut out = content[..head_end].to_string();
    let has_frontmatter = head_end > bom;
    if has_frontmatter && !out.ends_with('\n') {
        out.push_str(eol);
    }
    let body = body.trim_start_matches(['\r', '\n']).trim_end();
    if !body.is_empty() {
        if has_frontmatter {
            out.push_str(eol);
        }
        for line in body.lines() {
            out.push_str(line);
            out.push_str(eol);
        }
    }
    out
}

/// Frontmatter field holding a list of strings, rewritable by the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListField {
    Tags,
    Assigned,
    /// `depends_on`: file names of required tasks in the same project.
    DependsOn,
}

impl ListField {
    pub fn key(self) -> &'static str {
        match self {
            Self::Tags => "tags",
            Self::Assigned => "assigned",
            Self::DependsOn => "depends_on",
        }
    }

    pub fn of(self, meta: &Meta) -> &[String] {
        match self {
            Self::Tags => &meta.tags,
            Self::Assigned => &meta.assigned,
            Self::DependsOn => &meta.depends_on,
        }
    }
}

/// Rewrites the field as a single-line list. A block-style list (several lines) can't be
/// rewritten by touching a single line: the re-read check rejects it with `UnsafeEdit`.
pub fn set_list(
    content: &str,
    field: ListField,
    items: &[String],
    fallback_title: &str,
    fallback_created: NaiveDate,
) -> Result<String, EditError> {
    if !list_rewritable(content, field.key()) {
        return Err(EditError::UnsafeEdit);
    }
    let quoted: Vec<String> = items.iter().map(|t| flow_item(t)).collect();
    let line = format!("{}: [{}]", field.key(), quoted.join(", "));
    set_field(
        content,
        field.key(),
        &line,
        fallback_title,
        fallback_created,
        |m| field.of(m) == items,
    )
}

/// The current value of `key:` can be rewritten without losing anything: missing, empty, text, or
/// a list of strings (without surrounding spaces), numbers and booleans. Anything else (a lone
/// number, a mapping, empty or nested items) would be lost when read as a list. Invalid YAML is
/// reported by `set_field`.
fn list_rewritable(content: &str, key: &str) -> bool {
    let Some(fm) = locate_frontmatter(content) else {
        return true;
    };
    let Ok(Value::Mapping(map)) =
        serde_yaml_ng::from_str::<Value>(&content[fm.yaml_start..fm.close_start])
    else {
        return true;
    };
    // The legacy `depends on` spelling would stay behind next to the rewritten `depends_on`.
    if key == "depends_on" && map.contains_key("depends on") {
        return false;
    }
    match map.get(key) {
        None | Some(Value::Null | Value::String(_)) => true,
        Some(Value::Sequence(items)) => items.iter().all(|v| match v {
            Value::String(s) => !s.is_empty() && s.trim() == s,
            Value::Number(_) | Value::Bool(_) => true,
            _ => false,
        }),
        Some(_) => false,
    }
}

/// Item of a single-line YAML list: as is if made only of letters, digits, `_` and `-`
/// (and it doesn't start with `-` and isn't `null`), otherwise in single quotes.
fn flow_item(s: &str) -> String {
    let plain = !s.is_empty()
        && !s.starts_with('-')
        && !s.eq_ignore_ascii_case("null")
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-');
    if plain {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "''"))
    }
}

/// Replaces (or inserts before the closing `---`) the `<key>:` line with `line`.
/// If the file has no frontmatter, a default one is added first.
/// `check` verifies that the result re-reads with the desired state: otherwise `UnsafeEdit`.
fn set_field(
    content: &str,
    key: &str,
    line: &str,
    fallback_title: &str,
    fallback_created: NaiveDate,
    check: impl Fn(&Meta) -> bool,
) -> Result<String, EditError> {
    let with_frontmatter;
    let content = match locate_frontmatter(content) {
        Some(_) if parse_meta(content) == Parsed::Invalid => {
            return Err(EditError::InvalidFrontmatter);
        }
        Some(_) => content,
        None => {
            // The BOM, if present, stays at the start of the file; the frontmatter goes right after it.
            let (bom, body) = content.split_at(bom_len(content));
            let mut out = bom.to_string();
            out.push_str(&render_frontmatter(
                fallback_title,
                fallback_created,
                None,
                None,
                "\n",
            ));
            out.push_str(body);
            with_frontmatter = out;
            &with_frontmatter
        }
    };
    let fm = locate_frontmatter(content).ok_or(EditError::UnsafeEdit)?;
    let updated = replace_line(content, &fm, key, line);
    // Safety net: the result must re-read with the requested state.
    match parse_meta(&updated) {
        Parsed::Valid(meta) if check(&meta) => Ok(updated),
        _ => Err(EditError::UnsafeEdit),
    }
}

fn replace_line(content: &str, fm: &Frontmatter, key: &str, new_line: &str) -> String {
    let prefix = format!("{key}:");
    let yaml = &content[fm.yaml_start..fm.close_start];
    let mut out = String::with_capacity(content.len() + new_line.len() + 2);
    match lines_with_offsets(yaml).find(|(_, l)| l.starts_with(&prefix)) {
        Some((offset, l)) => {
            let start = fm.yaml_start + offset;
            let end = start + l.trim_end_matches(['\r', '\n']).len();
            out.push_str(&content[..start]);
            out.push_str(new_line);
            out.push_str(&content[end..]);
        }
        None => {
            out.push_str(&content[..fm.close_start]);
            out.push_str(new_line);
            out.push_str(fm.eol);
            out.push_str(&content[fm.close_start..]);
        }
    }
    out
}

/// Serializes a string as a single-line YAML scalar, quoted if needed.
fn yaml_scalar(s: &str) -> String {
    serde_yaml_ng::to_string(s)
        .map(|y| y.trim_end().to_string())
        .unwrap_or_else(|_| format!("{s:?}"))
}

/// File name for a title: lowercase, ASCII, `[a-z0-9]` separated by `-`.
pub fn slugify(title: &str) -> Option<String> {
    let ascii = deunicode::deunicode(title).to_lowercase();
    let mut slug = String::with_capacity(ascii.len());
    for ch in ascii.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');
    (!slug.is_empty()).then(|| slug.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn valid(content: &str) -> Meta {
        match parse_meta(content) {
            Parsed::Valid(m) => m,
            Parsed::Invalid => panic!("expected Valid for {content:?}"),
        }
    }

    #[test]
    fn no_frontmatter_gives_defaults() {
        assert_eq!(valid("just text\n"), Meta::default());
        assert_eq!(valid(""), Meta::default());
    }

    #[test]
    fn unclosed_fence_is_body() {
        assert_eq!(valid("---\ntitle: x\nno closing\n"), Meta::default());
    }

    #[test]
    fn parses_full_frontmatter() {
        let m = valid("---\ntitle: Sponge cake\ncreated: 2026-12-10\ncompleted: 2026-12-11\ntags: [desserts, saturday]\n---\nbody\n");
        assert_eq!(
            m,
            Meta {
                title: Some("Sponge cake".into()),
                created: Some(d(2026, 12, 10)),
                completed: true,
                tags: vec!["desserts".into(), "saturday".into()],
                assigned: vec![],
                priority: Priority::Medium,
                depends_on: vec![],
                status: None,
            }
        );
    }

    #[test]
    fn empty_frontmatter_gives_defaults() {
        assert_eq!(valid("---\n---\nbody\n"), Meta::default());
    }

    #[test]
    fn completed_variants() {
        assert!(!valid("---\ncompleted:\n---\n").completed);
        assert!(!valid("---\ncompleted: ''\n---\n").completed);
        assert!(!valid("---\ncompleted: false\n---\n").completed);
        assert!(valid("---\ncompleted: 2026-01-02\n---\n").completed);
        assert!(valid("---\ncompleted: done\n---\n").completed);
    }

    #[test]
    fn tolerant_fields() {
        let m = valid("---\ntitle: '  '\ncreated: dunno\ntags: a, b ,\nextra: 1\n---\n");
        assert_eq!(m.title, None);
        assert_eq!(m.created, None);
        assert_eq!(m.tags, vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn invalid_yaml_is_invalid() {
        assert_eq!(parse_meta("---\ntitle: [unclosed\n---\n"), Parsed::Invalid);
        assert_eq!(parse_meta("---\n- a\n- list\n---\n"), Parsed::Invalid);
    }

    #[test]
    fn render_new_has_expected_layout() {
        assert_eq!(
            render_new("Sponge cake", d(2026, 12, 10), None),
            "---\ntitle: Sponge cake\ncreated: 2026-12-10\ncompleted:\ntags: []\n---\n"
        );
    }

    #[test]
    fn render_new_round_trips_yaml_special_titles() {
        for title in [
            "invoice: someone",
            "#urgent",
            "2026",
            "the quote's \"double\"",
            "- dash",
            "yes",
        ] {
            let m = valid(&render_new(title, d(2026, 12, 10), None));
            assert_eq!(m.title.as_deref(), Some(title), "title {title:?}");
            assert_eq!(m.created, Some(d(2026, 12, 10)));
            assert!(!m.completed);
        }
    }

    #[test]
    fn render_ai_task_has_author_and_body() {
        assert_eq!(
            render_ai_task("Fix bug", d(2026, 12, 10), None, "Details.\n\nMore.\n\n"),
            "---\ntitle: Fix bug\ncreated: 2026-12-10\ncompleted:\ntags: []\nauthor: AI\n---\n\nDetails.\n\nMore.\n"
        );
        assert_eq!(
            render_ai_task("Fix bug", d(2026, 12, 10), None, " \n"),
            "---\ntitle: Fix bug\ncreated: 2026-12-10\ncompleted:\ntags: []\nauthor: AI\n---\n"
        );
        let m = valid(&render_ai_task("a: b", d(2026, 12, 10), None, "body"));
        assert_eq!(m.title.as_deref(), Some("a: b"));
        assert!(!m.completed);
        assert_eq!(
            render_ai_task("Child", d(2026, 12, 10), Some("it's.md"), ""),
            "---\ntitle: Child\ncreated: 2026-12-10\ncompleted:\ntags: []\ndepends_on: ['it''s.md']\nauthor: AI\n---\n"
        );
    }

    #[test]
    fn render_note_has_no_completed_line() {
        assert_eq!(
            render_note("Cat breeds", d(2026, 12, 10)),
            "---\ntitle: Cat breeds\ncreated: 2026-12-10\ntags: []\n---\n"
        );
        let m = valid(&render_note("note: with a colon", d(2026, 12, 10)));
        assert_eq!(m.title.as_deref(), Some("note: with a colon"));
    }

    #[test]
    fn render_new_subtask_depends_on_parent_file() {
        assert_eq!(
            render_new("Feed cat", d(2026, 12, 10), Some("buy-cat.md")),
            "---\ntitle: Feed cat\ncreated: 2026-12-10\ncompleted:\ntags: []\ndepends_on: ['buy-cat.md']\n---\n"
        );
        for parent in ["it's.md", "a, b.md", "[x] #1.md", "yes.md"] {
            let m = valid(&render_new("child", d(2026, 12, 10), Some(parent)));
            assert_eq!(m.depends_on, vec![parent.to_string()], "parent {parent:?}");
        }
    }

    #[test]
    fn slugify_cases() {
        assert_eq!(slugify("Sponge Cake").as_deref(), Some("sponge-cake"));
        assert_eq!(
            slugify("Café & croissant!").as_deref(),
            Some("cafe-croissant")
        );
        assert_eq!(slugify("  Naïve 2  ").as_deref(), Some("naive-2"));
        assert_eq!(slugify("a/b"), Some("a-b".to_string()));
        assert_eq!(slugify("  --  "), None);
        assert_eq!(slugify("!!!"), None);
        assert_eq!(slugify(""), None);
    }

    const TODAY: (i32, u32, u32) = (2026, 12, 10);

    fn today() -> NaiveDate {
        d(TODAY.0, TODAY.1, TODAY.2)
    }

    fn set(content: &str, done: bool) -> Result<String, EditError> {
        set_completed(content, done.then(today), "fallback", d(2026, 1, 1))
    }

    #[test]
    fn toggle_only_touches_completed_line() {
        let original =
            "---\n# note\ntitle: Cake\ncompleted:\nurgency: high\ntags: [a]\n---\n\nfree *body*\n";
        let done = set(original, true).unwrap();
        assert_eq!(
            done,
            original.replace("completed:\n", "completed: 2026-12-10\n")
        );
        assert_eq!(set(&done, false).unwrap(), original);
    }

    #[test]
    fn toggle_preserves_crlf_and_extra_fields() {
        let original = "---\r\ntitle: x\r\ncompleted:\r\nfoo: bar # comment\r\n---\r\nbody\r\n";
        let done = set(original, true).unwrap();
        assert_eq!(
            done,
            "---\r\ntitle: x\r\ncompleted: 2026-12-10\r\nfoo: bar # comment\r\n---\r\nbody\r\n"
        );
        assert_eq!(set(&done, false).unwrap(), original);
    }

    #[test]
    fn missing_completed_line_is_inserted_before_closing_fence() {
        let done = set("---\ntitle: x\n---\nbody\n", true).unwrap();
        assert_eq!(done, "---\ntitle: x\ncompleted: 2026-12-10\n---\nbody\n");
        let done = set("---\n---\n", true).unwrap();
        assert_eq!(done, "---\ncompleted: 2026-12-10\n---\n");
    }

    #[test]
    fn file_without_frontmatter_gets_one_and_keeps_body() {
        let done = set("buy:\n- milk\n", true).unwrap();
        assert_eq!(
            done,
            "---\ntitle: fallback\ncreated: 2026-01-01\ncompleted: 2026-12-10\ntags: []\n---\nbuy:\n- milk\n"
        );
    }

    #[test]
    fn invalid_frontmatter_is_refused() {
        assert_eq!(
            set("---\ntitle: [x\n---\n", true),
            Err(EditError::InvalidFrontmatter)
        );
    }

    #[test]
    fn multiline_completed_value_is_refused_not_corrupted() {
        // `completed:` followed by a multi-line list: clearing only the first line
        // doesn't uncheck it, so the safety net must reject the edit.
        assert_eq!(
            set("---\ncompleted:\n  - x\n---\n", false),
            Err(EditError::UnsafeEdit)
        );
    }

    #[test]
    fn bom_file_frontmatter_is_recognised() {
        let m = valid("\u{feff}---\ntitle: X\ntags: [a]\n---\nbody\n");
        assert_eq!(m.title.as_deref(), Some("X"));
        assert_eq!(m.tags, vec!["a".to_string()]);
    }

    #[test]
    fn bom_file_toggle_keeps_bom_and_single_frontmatter() {
        let done = set("\u{feff}---\ntitle: X\ncompleted:\n---\nbody\n", true).unwrap();
        assert_eq!(
            done,
            "\u{feff}---\ntitle: X\ncompleted: 2026-12-10\n---\nbody\n"
        );
        let done = set("\u{feff}body only\n", true).unwrap();
        assert!(
            done.starts_with("\u{feff}---\ntitle: fallback\n"),
            "{done:?}"
        );
        assert!(done.ends_with("---\nbody only\n"), "{done:?}");
    }

    #[test]
    fn priority_is_parsed_case_insensitively_with_medium_default() {
        assert_eq!(valid("---\npriority: high\n---\n").priority, Priority::High);
        assert_eq!(valid("---\npriority: HIGH\n---\n").priority, Priority::High);
        assert_eq!(
            valid("---\npriority: ' Low '\n---\n").priority,
            Priority::Low
        );
        assert_eq!(
            valid("---\npriority: Medium\n---\n").priority,
            Priority::Medium
        );
        assert_eq!(valid("---\npriority:\n---\n").priority, Priority::Medium);
        assert_eq!(
            valid("---\npriority: urgent\n---\n").priority,
            Priority::Medium
        );
        assert_eq!(valid("---\ntitle: x\n---\n").priority, Priority::Medium);
        assert_eq!(valid("no frontmatter\n").priority, Priority::Medium);
    }

    #[test]
    fn depends_on_accepts_both_key_spellings_lists_and_strings() {
        assert_eq!(
            valid("---\ndepends_on: ['buy-cat.md', kennel]\n---\n").depends_on,
            vec!["buy-cat.md".to_string(), "kennel".to_string()]
        );
        assert_eq!(
            valid("---\ndepends on: ['buy-cat.md']\n---\n").depends_on,
            vec!["buy-cat.md".to_string()]
        );
        assert_eq!(
            valid("---\ndepends_on: a.md, b\n---\n").depends_on,
            vec!["a.md".to_string(), "b".to_string()]
        );
        assert!(valid("---\ndepends_on:\n---\n").depends_on.is_empty());
        assert!(valid("---\ntitle: x\n---\n").depends_on.is_empty());
    }

    #[test]
    fn priority_cycles_medium_high_low() {
        assert_eq!(Priority::Medium.next(), Priority::High);
        assert_eq!(Priority::High.next(), Priority::Low);
        assert_eq!(Priority::Low.next(), Priority::Medium);
        assert_eq!(Priority::High.label(), "HIGH");
    }

    fn set_prio(content: &str, p: Priority) -> Result<String, EditError> {
        set_priority(content, p, "fallback", d(2026, 1, 1))
    }

    #[test]
    fn set_priority_only_touches_priority_line() {
        let original = "---\n# note\ntitle: x\npriority: HIGH\ncompleted:\n---\nbody\n";
        let low = set_prio(original, Priority::Low).unwrap();
        assert_eq!(low, original.replace("priority: HIGH\n", "priority: low\n"));
    }

    #[test]
    fn set_priority_inserts_missing_line_and_keeps_crlf() {
        let done = set_prio("---\r\ntitle: x\r\n---\r\nbody\r\n", Priority::High).unwrap();
        assert_eq!(done, "---\r\ntitle: x\r\npriority: high\r\n---\r\nbody\r\n");
    }

    #[test]
    fn set_priority_adds_frontmatter_when_missing() {
        let done = set_prio("body only\n", Priority::High).unwrap();
        assert_eq!(
            done,
            "---\ntitle: fallback\ncreated: 2026-01-01\ncompleted:\ntags: []\npriority: high\n---\nbody only\n"
        );
        assert!(!valid(&done).completed);
    }

    #[test]
    fn set_title_only_touches_title_line_and_quotes_when_needed() {
        let original = "---\ntitle: x\ncreated: 2026-01-01\n---\nbody\n";
        let done = set_title(original, "new: title", "f", d(2026, 1, 1)).unwrap();
        assert_eq!(
            done,
            "---\ntitle: 'new: title'\ncreated: 2026-01-01\n---\nbody\n"
        );
        assert_eq!(valid(&done).title.as_deref(), Some("new: title"));
    }

    #[test]
    fn set_title_adds_frontmatter_when_missing() {
        let done = set_title("body only\n", "new", "f", d(2026, 1, 1)).unwrap();
        assert_eq!(
            done,
            "---\ntitle: new\ncreated: 2026-01-01\ncompleted:\ntags: []\n---\nbody only\n"
        );
    }

    #[test]
    fn set_title_refuses_invalid_yaml_and_multiline_titles() {
        assert_eq!(
            set_title("---\ntitle: [x\n---\n", "y", "f", d(2026, 1, 1)),
            Err(EditError::InvalidFrontmatter)
        );
        // Multi-line title: replacing only the first line would leave the rest dangling.
        assert_eq!(
            set_title(
                "---\ntitle: >\n  long\n  title\n---\n",
                "y",
                "f",
                d(2026, 1, 1)
            ),
            Err(EditError::UnsafeEdit)
        );
    }

    #[test]
    fn set_priority_refuses_invalid_yaml() {
        assert_eq!(
            set_prio("---\ntitle: [x\n---\n", Priority::High),
            Err(EditError::InvalidFrontmatter)
        );
    }

    #[test]
    fn parses_assigned_as_list_or_text() {
        assert_eq!(
            valid("---\nassigned: [alice, AI]\n---\n").assigned,
            vec!["alice".to_string(), "AI".to_string()]
        );
        assert_eq!(
            valid("---\nassigned: alice, bob\n---\n").assigned,
            vec!["alice".to_string(), "bob".to_string()]
        );
        assert!(valid("---\nassigned:\n---\n").assigned.is_empty());
    }

    #[test]
    fn parses_status() {
        let m = valid("---\nstatus: Working\n---\n");
        assert_eq!(m.status, Some(Status::Working));
        assert_eq!(
            valid("---\nstatus: review\n---\n").status,
            Some(Status::Review)
        );
        assert_eq!(
            valid("---\nstatus: FAILED\n---\n").status,
            Some(Status::Failed)
        );
        assert_eq!(valid("---\nstatus: dunno\n---\n").status, None);
        assert_eq!(valid("---\nstatus:\n---\n").status, None);
    }

    #[test]
    fn set_tags_rewrites_flow_list_and_quotes_odd_tags() {
        let original = "---\ntitle: T\ntags: [cat]\n---\nbody\n";
        let tags = vec!["cat".to_string(), "AI".to_string()];
        assert_eq!(
            set_list(original, ListField::Tags, &tags, "f", d(2026, 1, 1)).unwrap(),
            "---\ntitle: T\ntags: [cat, AI]\n---\nbody\n"
        );
        assert_eq!(
            set_list(original, ListField::Tags, &[], "f", d(2026, 1, 1)).unwrap(),
            "---\ntitle: T\ntags: []\n---\nbody\n"
        );
        let odd: Vec<String> = ["a, b", "it's", "#x", "null", "2026", "café", "-x"]
            .map(String::from)
            .to_vec();
        let out = set_list(original, ListField::Tags, &odd, "f", d(2026, 1, 1)).unwrap();
        assert_eq!(valid(&out).tags, odd, "{out}");
        assert!(out.ends_with("---\nbody\n"));
    }

    #[test]
    fn set_list_writes_assigned_without_touching_tags() {
        let original = "---\ntitle: T\ntags: [cat]\nassigned: [alice]\n---\n";
        let who = vec!["alice".to_string(), "AI".to_string()];
        assert_eq!(
            set_list(original, ListField::Assigned, &who, "f", d(2026, 1, 1)).unwrap(),
            "---\ntitle: T\ntags: [cat]\nassigned: [alice, AI]\n---\n"
        );
        assert_eq!(
            set_list(
                "---\ntitle: T\n---\n",
                ListField::Assigned,
                &who[1..],
                "f",
                d(2026, 1, 1)
            )
            .unwrap(),
            "---\ntitle: T\nassigned: [AI]\n---\n"
        );
        assert_eq!(
            set_list(
                "---\nassigned: {a: 1}\n---\n",
                ListField::Assigned,
                &who,
                "f",
                d(2026, 1, 1)
            ),
            Err(EditError::UnsafeEdit)
        );
    }

    #[test]
    fn set_tags_refuses_block_style_list() {
        let original = "---\ntitle: T\ntags:\n  - cat\n---\n";
        let tags = vec!["cat".to_string(), "AI".to_string()];
        assert_eq!(
            set_list(original, ListField::Tags, &tags, "f", d(2026, 1, 1)),
            Err(EditError::UnsafeEdit)
        );
    }

    #[test]
    fn set_tags_refuses_tag_values_it_would_lose() {
        let tags = vec!["AI".to_string()];
        for original in [
            "---\ntags: 2026\n---\n",
            "---\ntags: true\n---\n",
            "---\ntags: {a: 1}\n---\n",
            "---\ntags: [a, ~]\n---\n",
            "---\ntags: [a, [b]]\n---\n",
            "---\ntags: [' a']\n---\n",
            "---\ntags: [a, '']\n---\n",
        ] {
            assert_eq!(
                set_list(original, ListField::Tags, &tags, "f", d(2026, 1, 1)),
                Err(EditError::UnsafeEdit),
                "{original:?}"
            );
        }
        for original in [
            "---\ntitle: T\n---\n",
            "---\ntags:\n---\n",
            "---\ntags: a, b\n---\n",
            "---\ntags: [a, 2026, true]\n---\n",
        ] {
            assert!(
                set_list(original, ListField::Tags, &tags, "f", d(2026, 1, 1)).is_ok(),
                "{original:?}"
            );
        }
    }
    #[test]
    fn set_status_adds_replaces_and_clears_only_that_line() {
        let original = "---\ntitle: T\nassigned: [AI]\n---\nBody\n";
        let working = set_status(original, Some(Status::Working), "x", d(2026, 1, 1)).unwrap();
        assert_eq!(
            working,
            "---\ntitle: T\nassigned: [AI]\nstatus: working\n---\nBody\n"
        );
        let review = set_status(&working, Some(Status::Review), "x", d(2026, 1, 1)).unwrap();
        assert_eq!(
            review,
            "---\ntitle: T\nassigned: [AI]\nstatus: review\n---\nBody\n"
        );
        let cleared = set_status(&review, None, "x", d(2026, 1, 1)).unwrap();
        assert_eq!(
            cleared,
            "---\ntitle: T\nassigned: [AI]\nstatus:\n---\nBody\n"
        );
        assert_eq!(valid(&cleared).status, None);
    }

    #[test]
    fn set_status_refuses_invalid_yaml() {
        assert_eq!(
            set_status(
                "---\ntitle: [x\n---\n",
                Some(Status::Working),
                "x",
                d(2026, 1, 1)
            ),
            Err(EditError::InvalidFrontmatter)
        );
    }

    #[test]
    fn append_report_adds_heading_after_a_blank_line() {
        let out = append_report("---\ntitle: T\n---\nBody", d(2026, 12, 10), "done\n- a\n\n");
        assert_eq!(
            out,
            "---\ntitle: T\n---\nBody\n\n## AI Report (2026-12-10)\n\ndone\n- a\n"
        );
        assert_eq!(valid(&out).title.as_deref(), Some("T"));
    }

    #[test]
    fn append_report_keeps_crlf_and_works_without_frontmatter() {
        assert_eq!(
            append_report("line\r\n", d(2026, 12, 10), "ok"),
            "line\r\n\r\n## AI Report (2026-12-10)\r\n\r\nok\r\n"
        );
        assert_eq!(
            append_report("", d(2026, 12, 10), "ok"),
            "## AI Report (2026-12-10)\n\nok\n"
        );
    }

    #[test]
    fn replace_body_keeps_the_frontmatter_byte_for_byte() {
        let fm = "---\ntitle: x\nweird:   'kept'\n---\n";
        assert_eq!(
            replace_body(
                &format!("{fm}\nold\n\n## AI Report (2026-01-01)\n\nr\n"),
                "\n\nnew\n\nbody\n\n"
            ),
            format!("{fm}\nnew\n\nbody\n")
        );
        assert_eq!(replace_body(&format!("{fm}old\n"), " \n"), fm);
        // Closing fence at the end of the file without a newline.
        assert_eq!(replace_body("---\na: 1\n---", "b"), "---\na: 1\n---\n\nb\n");
        // Invalid YAML is left alone: only the body changes.
        assert_eq!(
            replace_body("---\ntitle: [x\n---\nold\n", "new"),
            "---\ntitle: [x\n---\n\nnew\n"
        );
    }

    #[test]
    fn replace_body_keeps_crlf_and_works_without_frontmatter() {
        assert_eq!(
            replace_body("---\r\na: 1\r\n---\r\nold\r\n", "x\ny"),
            "---\r\na: 1\r\n---\r\n\r\nx\r\ny\r\n"
        );
        assert_eq!(replace_body("old\n", "new"), "new\n");
        assert_eq!(replace_body("\u{feff}old\n", "new"), "\u{feff}new\n");
        assert_eq!(replace_body("", ""), "");
    }

    #[test]
    fn set_list_depends_on_refuses_the_legacy_spelling() {
        let deps = vec!["a.md".to_string(), "b c.md".to_string()];
        assert_eq!(
            set_list(
                "---\ntitle: x\n---\n",
                ListField::DependsOn,
                &deps,
                "f",
                d(2026, 1, 1)
            )
            .unwrap(),
            "---\ntitle: x\ndepends_on: ['a.md', 'b c.md']\n---\n"
        );
        assert_eq!(
            set_list(
                "---\ndepends on: [a.md]\n---\n",
                ListField::DependsOn,
                &deps,
                "f",
                d(2026, 1, 1)
            ),
            Err(EditError::UnsafeEdit)
        );
    }
}
