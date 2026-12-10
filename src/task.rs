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
    /// Assegnatari (`assigned:`), lista o testo separato da virgole come `tags`.
    pub assigned: Vec<String>,
    pub priority: Priority,
    /// Nomi dei file (nello stesso progetto) dei task richiesti, così come scritti nel file.
    pub depends_on: Vec<String>,
    /// Stato di lavorazione AI (`status:`).
    pub status: Option<Status>,
    /// Branch git su cui lavora l'agente (`ai_branch:`), scritto da `todos agent-run`.
    pub ai_branch: Option<String>,
}

/// Priorità di un task. Campo opzionale `priority:`; assente o sconosciuto = `Medium`.
/// L'ordine delle varianti è l'ordine di visualizzazione.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    High,
    #[default]
    Medium,
    Low,
}

impl Priority {
    /// Legge un valore come `high`/`HIGH`/` Low `; qualunque altro valore = `None`.
    fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "high" => Some(Self::High),
            "medium" => Some(Self::Medium),
            "low" => Some(Self::Low),
            _ => None,
        }
    }

    /// Rotazione del tasto `p`: MEDIUM → HIGH → LOW → MEDIUM.
    pub fn next(self) -> Self {
        match self {
            Self::Medium => Self::High,
            Self::High => Self::Low,
            Self::Low => Self::Medium,
        }
    }

    /// Etichetta per l'interfaccia.
    pub fn label(self) -> &'static str {
        match self {
            Self::High => "HIGH",
            Self::Medium => "MEDIUM",
            Self::Low => "LOW",
        }
    }

    /// Valore scritto nel file.
    fn as_yaml(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }
}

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

const BOM: char = '\u{feff}';

/// Lunghezza in byte del BOM UTF-8 iniziale (0 se assente).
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
        ai_branch: map.get("ai_branch").and_then(scalar_to_string),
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

/// Lista di stringhe: sequenza YAML o stringa separata da virgole.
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

/// Contenuto di un task appena creato: solo frontmatter, nessun corpo.
/// Un sottotask ha in più `depends_on` con il nome del file del task genitore.
pub fn render_new(title: &str, created: NaiveDate, parent: Option<&str>) -> String {
    render_frontmatter(title, created, None, parent, "\n")
}

/// Contenuto di una nota appena creata: come un task, ma senza `completed:` perché una nota
/// non si completa.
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
        // Sempre tra apici singoli: valido in YAML qualunque sia il nome del file.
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
    #[error("⚠ YAML non valido: correggi il file in Sublime prima di modificarlo dall'app")]
    InvalidFrontmatter,
    #[error("non riesco a modificare `completed:` senza rischiare di rovinare il file")]
    UnsafeEdit,
}

/// Imposta (`Some(data)`) o svuota (`None`) `completed:` modificando solo quella riga.
/// `fallback_title` e `fallback_created` servono solo se il file non ha frontmatter:
/// in quel caso il frontmatter viene aggiunto in testa e il corpo resta invariato.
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

/// Imposta `priority:` modificando solo quella riga (stesse regole di `set_completed`).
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

/// Imposta `title:` modificando solo quella riga (stesse regole di `set_completed`).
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
    set_field(
        content,
        "status",
        &line,
        fallback_title,
        fallback_created,
        |m| m.status == status,
    )
}

/// Imposta `ai_branch:` (il branch git su cui lavora l'agente) modificando solo quella riga.
pub fn set_ai_branch(
    content: &str,
    branch: &str,
    fallback_title: &str,
    fallback_created: NaiveDate,
) -> Result<String, EditError> {
    let line = format!("ai_branch: {}", yaml_scalar(branch));
    set_field(
        content,
        "ai_branch",
        &line,
        fallback_title,
        fallback_created,
        |m| m.ai_branch.as_deref() == Some(branch),
    )
}

/// Campo del frontmatter con una lista di testi, riscrivibile dall'app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListField {
    Tags,
    Assigned,
}

impl ListField {
    pub fn key(self) -> &'static str {
        match self {
            Self::Tags => "tags",
            Self::Assigned => "assigned",
        }
    }

    pub fn of(self, meta: &Meta) -> &[String] {
        match self {
            Self::Tags => &meta.tags,
            Self::Assigned => &meta.assigned,
        }
    }
}

/// Riscrive il campo come lista su una riga. Una lista in stile blocco (più righe) non si può
/// riscrivere toccando una riga sola: il controllo di rilettura la rifiuta con `UnsafeEdit`.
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

/// Il valore attuale di `key:` si riscrive senza perdere niente: assente, vuoto, testo, o lista
/// di testi (senza spazi ai bordi), numeri e booleani. Il resto (un numero da solo, una mappa,
/// elementi vuoti o annidati) letto come lista andrebbe perso. Il YAML non valido lo segnala
/// `set_field`.
fn list_rewritable(content: &str, key: &str) -> bool {
    let Some(fm) = locate_frontmatter(content) else {
        return true;
    };
    let Ok(Value::Mapping(map)) =
        serde_yaml_ng::from_str::<Value>(&content[fm.yaml_start..fm.close_start])
    else {
        return true;
    };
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

/// Elemento di una lista YAML su una riga: così com'è se fatto solo di lettere, cifre, `_` e `-`
/// (e non inizia con `-` né è `null`), altrimenti tra apici singoli.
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

/// Sostituisce (o aggiunge prima del `---` di chiusura) la riga `<key>:` con `line`.
/// Se il file non ha frontmatter, ne aggiunge uno di default prima di farlo.
/// `check` verifica che il risultato si rilegga con lo stato voluto: altrimenti `UnsafeEdit`.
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
            // Il BOM, se c'è, resta in testa al file; il frontmatter va subito dopo.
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
    // Rete di sicurezza: il risultato deve rileggersi con lo stato richiesto.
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
                assigned: vec![],
                priority: Priority::Medium,
                depends_on: vec![],
                status: None,
                ai_branch: None,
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
        assert_eq!(
            parse_meta("---\ntitle: [non chiuso\n---\n"),
            Parsed::Invalid
        );
        assert_eq!(parse_meta("---\n- una\n- lista\n---\n"), Parsed::Invalid);
    }

    #[test]
    fn render_new_has_expected_layout() {
        assert_eq!(
            render_new("Torta margherita", d(2026, 12, 10), None),
            "---\ntitle: Torta margherita\ncreated: 2026-12-10\ncompleted:\ntags: []\n---\n"
        );
    }

    #[test]
    fn render_new_round_trips_yaml_special_titles() {
        for title in [
            "fattura: tizio",
            "#urgente",
            "2026",
            "l'apice \"doppio\"",
            "- trattino",
            "yes",
        ] {
            let m = valid(&render_new(title, d(2026, 12, 10), None));
            assert_eq!(m.title.as_deref(), Some(title), "titolo {title:?}");
            assert_eq!(m.created, Some(d(2026, 12, 10)));
            assert!(!m.completed);
        }
    }

    #[test]
    fn render_note_has_no_completed_line() {
        assert_eq!(
            render_note("Razze di gatti", d(2026, 12, 10)),
            "---\ntitle: Razze di gatti\ncreated: 2026-12-10\ntags: []\n---\n"
        );
        let m = valid(&render_note("nota: con due punti", d(2026, 12, 10)));
        assert_eq!(m.title.as_deref(), Some("nota: con due punti"));
    }

    #[test]
    fn render_new_subtask_depends_on_parent_file() {
        assert_eq!(
            render_new("Sfamare gatto", d(2026, 12, 10), Some("comprare-gatto.md")),
            "---\ntitle: Sfamare gatto\ncreated: 2026-12-10\ncompleted:\ntags: []\ndepends_on: ['comprare-gatto.md']\n---\n"
        );
        for parent in ["l'apice.md", "a, b.md", "[x] #1.md", "yes.md"] {
            let m = valid(&render_new("figlio", d(2026, 12, 10), Some(parent)));
            assert_eq!(
                m.depends_on,
                vec![parent.to_string()],
                "genitore {parent:?}"
            );
        }
    }

    #[test]
    fn slugify_cases() {
        assert_eq!(
            slugify("Torta Margherita").as_deref(),
            Some("torta-margherita")
        );
        assert_eq!(
            slugify("Caffè & cornetto!").as_deref(),
            Some("caffe-cornetto")
        );
        assert_eq!(slugify("  Città 2  ").as_deref(), Some("citta-2"));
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
        let original = "---\n# nota\ntitle: Torta\ncompleted:\npriorita: alta\ntags: [a]\n---\n\ncorpo *libero*\n";
        let done = set(original, true).unwrap();
        assert_eq!(
            done,
            original.replace("completed:\n", "completed: 2026-12-10\n")
        );
        assert_eq!(set(&done, false).unwrap(), original);
    }

    #[test]
    fn toggle_preserves_crlf_and_extra_fields() {
        let original = "---\r\ntitle: x\r\ncompleted:\r\nfoo: bar # commento\r\n---\r\ncorpo\r\n";
        let done = set(original, true).unwrap();
        assert_eq!(
            done,
            "---\r\ntitle: x\r\ncompleted: 2026-12-10\r\nfoo: bar # commento\r\n---\r\ncorpo\r\n"
        );
        assert_eq!(set(&done, false).unwrap(), original);
    }

    #[test]
    fn missing_completed_line_is_inserted_before_closing_fence() {
        let done = set("---\ntitle: x\n---\ncorpo\n", true).unwrap();
        assert_eq!(done, "---\ntitle: x\ncompleted: 2026-12-10\n---\ncorpo\n");
        let done = set("---\n---\n", true).unwrap();
        assert_eq!(done, "---\ncompleted: 2026-12-10\n---\n");
    }

    #[test]
    fn file_without_frontmatter_gets_one_and_keeps_body() {
        let done = set("comprare:\n- latte\n", true).unwrap();
        assert_eq!(
            done,
            "---\ntitle: fallback\ncreated: 2026-01-01\ncompleted: 2026-12-10\ntags: []\n---\ncomprare:\n- latte\n"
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
        // `completed:` seguito da una lista su più righe: svuotare solo la prima riga
        // non toglie la spunta, quindi la rete di sicurezza deve rifiutare la modifica.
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
        let done = set("\u{feff}solo corpo\n", true).unwrap();
        assert!(
            done.starts_with("\u{feff}---\ntitle: fallback\n"),
            "{done:?}"
        );
        assert!(done.ends_with("---\nsolo corpo\n"), "{done:?}");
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
            valid("---\npriority: urgente\n---\n").priority,
            Priority::Medium
        );
        assert_eq!(valid("---\ntitle: x\n---\n").priority, Priority::Medium);
        assert_eq!(valid("niente frontmatter\n").priority, Priority::Medium);
    }

    #[test]
    fn depends_on_accepts_both_key_spellings_lists_and_strings() {
        assert_eq!(
            valid("---\ndepends_on: ['comprare-gatto.md', cuccia]\n---\n").depends_on,
            vec!["comprare-gatto.md".to_string(), "cuccia".to_string()]
        );
        assert_eq!(
            valid("---\ndepends on: ['comprare-gatto.md']\n---\n").depends_on,
            vec!["comprare-gatto.md".to_string()]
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
        let original = "---\n# nota\ntitle: x\npriority: HIGH\ncompleted:\n---\ncorpo\n";
        let low = set_prio(original, Priority::Low).unwrap();
        assert_eq!(low, original.replace("priority: HIGH\n", "priority: low\n"));
    }

    #[test]
    fn set_priority_inserts_missing_line_and_keeps_crlf() {
        let done = set_prio("---\r\ntitle: x\r\n---\r\ncorpo\r\n", Priority::High).unwrap();
        assert_eq!(
            done,
            "---\r\ntitle: x\r\npriority: high\r\n---\r\ncorpo\r\n"
        );
    }

    #[test]
    fn set_priority_adds_frontmatter_when_missing() {
        let done = set_prio("solo corpo\n", Priority::High).unwrap();
        assert_eq!(
            done,
            "---\ntitle: fallback\ncreated: 2026-01-01\ncompleted:\ntags: []\npriority: high\n---\nsolo corpo\n"
        );
        assert!(!valid(&done).completed);
    }

    #[test]
    fn set_title_only_touches_title_line_and_quotes_when_needed() {
        let original = "---\ntitle: x\ncreated: 2026-01-01\n---\ncorpo\n";
        let done = set_title(original, "nuovo: titolo", "f", d(2026, 1, 1)).unwrap();
        assert_eq!(
            done,
            "---\ntitle: 'nuovo: titolo'\ncreated: 2026-01-01\n---\ncorpo\n"
        );
        assert_eq!(valid(&done).title.as_deref(), Some("nuovo: titolo"));
    }

    #[test]
    fn set_title_adds_frontmatter_when_missing() {
        let done = set_title("solo corpo\n", "nuovo", "f", d(2026, 1, 1)).unwrap();
        assert_eq!(
            done,
            "---\ntitle: nuovo\ncreated: 2026-01-01\ncompleted:\ntags: []\n---\nsolo corpo\n"
        );
    }

    #[test]
    fn set_title_refuses_invalid_yaml_and_multiline_titles() {
        assert_eq!(
            set_title("---\ntitle: [x\n---\n", "y", "f", d(2026, 1, 1)),
            Err(EditError::InvalidFrontmatter)
        );
        // Titolo su più righe: sostituire solo la prima lascerebbe il resto appeso.
        assert_eq!(
            set_title(
                "---\ntitle: >\n  lungo\n  titolo\n---\n",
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
            valid("---\nassigned: [pippo, AI]\n---\n").assigned,
            vec!["pippo".to_string(), "AI".to_string()]
        );
        assert_eq!(
            valid("---\nassigned: pippo, pluto\n---\n").assigned,
            vec!["pippo".to_string(), "pluto".to_string()]
        );
        assert!(valid("---\nassigned:\n---\n").assigned.is_empty());
    }

    #[test]
    fn parses_status_and_ai_branch() {
        let m = valid("---\nstatus: Working\nai_branch: ai/torta\n---\n");
        assert_eq!(m.status, Some(Status::Working));
        assert_eq!(m.ai_branch.as_deref(), Some("ai/torta"));
        assert_eq!(
            valid("---\nstatus: review\n---\n").status,
            Some(Status::Review)
        );
        assert_eq!(
            valid("---\nstatus: FAILED\n---\n").status,
            Some(Status::Failed)
        );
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
        let out = set_ai_branch(
            "---\ntitle: T\n---\ncorpo\n",
            "ai/torta",
            "f",
            d(2026, 1, 1),
        );
        assert_eq!(
            out.unwrap(),
            "---\ntitle: T\nai_branch: ai/torta\n---\ncorpo\n"
        );
    }

    #[test]
    fn set_tags_rewrites_flow_list_and_quotes_odd_tags() {
        let original = "---\ntitle: T\ntags: [gatto]\n---\ncorpo\n";
        let tags = vec!["gatto".to_string(), "AI".to_string()];
        assert_eq!(
            set_list(original, ListField::Tags, &tags, "f", d(2026, 1, 1)).unwrap(),
            "---\ntitle: T\ntags: [gatto, AI]\n---\ncorpo\n"
        );
        assert_eq!(
            set_list(original, ListField::Tags, &[], "f", d(2026, 1, 1)).unwrap(),
            "---\ntitle: T\ntags: []\n---\ncorpo\n"
        );
        let odd: Vec<String> = ["a, b", "l'apice", "#x", "null", "2026", "città", "-x"]
            .map(String::from)
            .to_vec();
        let out = set_list(original, ListField::Tags, &odd, "f", d(2026, 1, 1)).unwrap();
        assert_eq!(valid(&out).tags, odd, "{out}");
        assert!(out.ends_with("---\ncorpo\n"));
    }

    #[test]
    fn set_list_writes_assigned_without_touching_tags() {
        let original = "---\ntitle: T\ntags: [gatto]\nassigned: [pippo]\n---\n";
        let who = vec!["pippo".to_string(), "AI".to_string()];
        assert_eq!(
            set_list(original, ListField::Assigned, &who, "f", d(2026, 1, 1)).unwrap(),
            "---\ntitle: T\ntags: [gatto]\nassigned: [pippo, AI]\n---\n"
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
        let original = "---\ntitle: T\ntags:\n  - gatto\n---\n";
        let tags = vec!["gatto".to_string(), "AI".to_string()];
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
}
