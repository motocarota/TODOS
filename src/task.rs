//! Parsing e modifica di un singolo file task: frontmatter YAML + corpo markdown.
//! Funzioni pure su stringhe: l'I/O lo fa `store`.

use chrono::NaiveDate;
use serde_yaml_ng::{Mapping, Value};

/// Metadati letti dal frontmatter. I campi assenti restano `None`/vuoti:
/// i default (nome file, data del file) li applica `store`, che conosce il file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Meta {
    pub title: Option<String>,
    pub created: Option<NaiveDate>,
    pub completed: bool,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed {
    Valid(Meta),
    /// Frontmatter presente ma YAML non valido, o non è una mappa.
    Invalid,
}

/// Posizioni in byte del frontmatter dentro il contenuto.
struct Frontmatter {
    /// Inizio del YAML (subito dopo la riga `---` di apertura).
    yaml_start: usize,
    /// Inizio della riga `---` di chiusura.
    close_start: usize,
    /// Terminatore di riga della riga di apertura ("\n" o "\r\n").
    eol: &'static str,
}

/// Righe con il loro offset iniziale; ogni riga include il proprio terminatore.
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

fn locate_frontmatter(content: &str) -> Option<Frontmatter> {
    let mut lines = lines_with_offsets(content);
    let (_, first) = lines.next()?;
    if !is_fence(first) || !first.ends_with('\n') {
        return None;
    }
    let eol = if first.ends_with("\r\n") { "\r\n" } else { "\n" };
    let yaml_start = first.len();
    lines
        .find(|(_, line)| is_fence(line))
        .map(|(close_start, _)| Frontmatter { yaml_start, close_start, eol })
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
        tags: map.get("tags").map(tags_from).unwrap_or_default(),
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

/// Qualunque valore non vuoto conta come completato; un `false` esplicito no.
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

fn tags_from(v: &Value) -> Vec<String> {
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

/// Contenuto di un task appena creato: solo frontmatter, nessun corpo.
pub fn render_new(title: &str, created: NaiveDate) -> String {
    render_frontmatter(title, created, None, "\n")
}

fn render_frontmatter(title: &str, created: NaiveDate, completed: Option<NaiveDate>, eol: &str) -> String {
    let lines = [
        "---".to_string(),
        format!("title: {}", yaml_scalar(title)),
        format!("created: {}", created.format("%Y-%m-%d")),
        completed_line(completed),
        "tags: []".to_string(),
        "---".to_string(),
    ];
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

/// Serializza una stringa come scalare YAML su una riga, con le virgolette se servono.
fn yaml_scalar(s: &str) -> String {
    serde_yaml_ng::to_string(s)
        .map(|y| y.trim_end().to_string())
        .unwrap_or_else(|_| format!("{s:?}"))
}

/// Nome file per un titolo: minuscolo, ASCII, `[a-z0-9]` separati da `-`.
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
            Parsed::Invalid => panic!("atteso Valid per {content:?}"),
        }
    }

    #[test]
    fn no_frontmatter_gives_defaults() {
        assert_eq!(valid("solo testo\n"), Meta::default());
        assert_eq!(valid(""), Meta::default());
    }

    #[test]
    fn unclosed_fence_is_body() {
        assert_eq!(valid("---\ntitle: x\nniente chiusura\n"), Meta::default());
    }

    #[test]
    fn parses_full_frontmatter() {
        let m = valid("---\ntitle: Torta margherita\ncreated: 2026-12-10\ncompleted: 2026-12-11\ntags: [dolci, sabato]\n---\ncorpo\n");
        assert_eq!(
            m,
            Meta {
                title: Some("Torta margherita".into()),
                created: Some(d(2026, 12, 10)),
                completed: true,
                tags: vec!["dolci".into(), "sabato".into()],
            }
        );
    }

    #[test]
    fn empty_frontmatter_gives_defaults() {
        assert_eq!(valid("---\n---\ncorpo\n"), Meta::default());
    }

    #[test]
    fn completed_variants() {
        assert!(!valid("---\ncompleted:\n---\n").completed);
        assert!(!valid("---\ncompleted: ''\n---\n").completed);
        assert!(!valid("---\ncompleted: false\n---\n").completed);
        assert!(valid("---\ncompleted: 2026-01-02\n---\n").completed);
        assert!(valid("---\ncompleted: si\n---\n").completed);
    }

    #[test]
    fn tolerant_fields() {
        let m = valid("---\ntitle: '  '\ncreated: boh\ntags: a, b ,\nextra: 1\n---\n");
        assert_eq!(m.title, None);
        assert_eq!(m.created, None);
        assert_eq!(m.tags, vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn invalid_yaml_is_invalid() {
        assert_eq!(parse_meta("---\ntitle: [non chiuso\n---\n"), Parsed::Invalid);
        assert_eq!(parse_meta("---\n- una\n- lista\n---\n"), Parsed::Invalid);
    }

    #[test]
    fn render_new_has_expected_layout() {
        assert_eq!(
            render_new("Torta margherita", d(2026, 12, 10)),
            "---\ntitle: Torta margherita\ncreated: 2026-12-10\ncompleted:\ntags: []\n---\n"
        );
    }

    #[test]
    fn render_new_round_trips_yaml_special_titles() {
        for title in ["fattura: tizio", "#urgente", "2026", "l'apice \"doppio\"", "- trattino", "yes"] {
            let m = valid(&render_new(title, d(2026, 12, 10)));
            assert_eq!(m.title.as_deref(), Some(title), "titolo {title:?}");
            assert_eq!(m.created, Some(d(2026, 12, 10)));
            assert!(!m.completed);
        }
    }

    #[test]
    fn slugify_cases() {
        assert_eq!(slugify("Torta Margherita").as_deref(), Some("torta-margherita"));
        assert_eq!(slugify("Caffè & cornetto!").as_deref(), Some("caffe-cornetto"));
        assert_eq!(slugify("  Città 2  ").as_deref(), Some("citta-2"));
        assert_eq!(slugify("a/b"), Some("a-b".to_string()));
        assert_eq!(slugify("  --  "), None);
        assert_eq!(slugify("!!!"), None);
        assert_eq!(slugify(""), None);
    }
}
