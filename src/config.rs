//! Configurazione di un progetto per gli agenti AI: il file nascosto `<progetto>/.project.yml`.
//!
//! ```yaml
//! repo: ~/projects/TODOS           # obbligatorio
//! base: main                       # opzionale: da dove parte il branch del task (default HEAD)
//! max_budget_usd: 5                # opzionale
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
        assert_eq!(
            parse("repo: /r\nmax_budget_usd: 2\n", None)
                .unwrap()
                .max_budget_usd,
            2.0
        );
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
