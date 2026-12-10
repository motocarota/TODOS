//! Vista ad albero dei task: chi richiede altri task (`depends_on`) compare annidato sotto
//! ognuno dei suoi requisiti invece che al livello principale.

use crate::store::TaskEntry;

/// Una riga del pannello task: il task e il suo livello di annidamento (0 = principale).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRow {
    pub task: TaskEntry,
    pub depth: usize,
}

/// Costruisce le righe a partire dai task già ordinati per la vista piatta.
///
/// - Un task che richiede un altro task della lista non sta al livello principale ma sotto
///   ognuno dei suoi requisiti (anche più volte), qualunque sia lo stato del requisito.
///   I figli sono in ordine di `created` e poi di path.
/// - Le dipendenze verso task fuori dalla lista vengono ignorate.
/// - Un task già presente tra i propri antenati non viene ripetuto, così i cicli si fermano.
/// - Ogni task compare almeno una volta: quelli rimasti fuori (solo nei cicli) diventano radici.
pub fn nest(tasks: Vec<TaskEntry>) -> Vec<TaskRow> {
    let index_of = |path: &std::path::Path| tasks.iter().position(|t| t.path == path);
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); tasks.len()];
    let mut has_parent = vec![false; tasks.len()];
    for (i, t) in tasks.iter().enumerate() {
        for k in t.depends_on.iter().filter_map(|p| index_of(p)) {
            if k != i {
                children[k].push(i);
                has_parent[i] = true;
            }
        }
    }
    for kids in &mut children {
        kids.sort_by(|&a, &b| {
            (tasks[a].created, &tasks[a].path).cmp(&(tasks[b].created, &tasks[b].path))
        });
        kids.dedup();
    }

    let mut order = Vec::new();
    let mut shown = vec![false; tasks.len()];
    let mut ancestors = Vec::new();
    for root in (0..tasks.len()).filter(|&i| !has_parent[i]) {
        walk(root, &children, &mut ancestors, &mut shown, &mut order);
    }
    for root in 0..tasks.len() {
        if !shown[root] {
            walk(root, &children, &mut ancestors, &mut shown, &mut order);
        }
    }
    order
        .into_iter()
        .map(|(i, depth)| TaskRow {
            task: tasks[i].clone(),
            depth,
        })
        .collect()
}

/// Visita in profondità: aggiunge `(indice, livello)` per `node` e poi per i suoi figli.
fn walk(
    node: usize,
    children: &[Vec<usize>],
    ancestors: &mut Vec<usize>,
    shown: &mut [bool],
    order: &mut Vec<(usize, usize)>,
) {
    order.push((node, ancestors.len()));
    shown[node] = true;
    ancestors.push(node);
    for &kid in &children[node] {
        if !ancestors.contains(&kid) {
            walk(kid, children, ancestors, shown, order);
        }
    }
    ancestors.pop();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task::Priority;
    use chrono::NaiveDate;
    use std::path::PathBuf;

    fn t(name: &str, day: u32, deps: &[&str]) -> TaskEntry {
        TaskEntry {
            path: PathBuf::from(format!("/p/{name}.md")),
            title: name.to_string(),
            created: NaiveDate::from_ymd_opt(2026, 1, day).unwrap(),
            completed: false,
            tags: Vec::new(),
            assigned: Vec::new(),
            priority: Priority::Medium,
            invalid: false,
            depends_on: deps
                .iter()
                .map(|d| PathBuf::from(format!("/p/{d}.md")))
                .collect(),
            note: false,
            status: None,
        }
    }

    fn shape(rows: &[TaskRow]) -> Vec<String> {
        rows.iter()
            .map(|r| format!("{}{}", "  ".repeat(r.depth), r.task.title))
            .collect()
    }

    #[test]
    fn without_dependencies_order_is_unchanged() {
        let rows = nest(vec![t("a", 1, &[]), t("b", 2, &[])]);
        assert_eq!(shape(&rows), ["a", "b"]);
    }

    #[test]
    fn dependents_move_under_their_requirement() {
        let rows = nest(vec![
            t("comprare", 1, &[]),
            t("coccolare", 2, &["comprare"]),
            t("torta", 3, &[]),
            t("sfamare", 4, &["comprare"]),
        ]);
        assert_eq!(
            shape(&rows),
            ["comprare", "  coccolare", "  sfamare", "torta"]
        );
    }

    #[test]
    fn chains_nest_on_multiple_levels_and_children_sort_by_created() {
        let rows = nest(vec![t("c", 1, &[]), t("b", 2, &["c"]), t("a", 3, &["b"])]);
        assert_eq!(shape(&rows), ["c", "  b", "    a"]);
        // Figli di `p` per `created`: `x` (2) prima di `y` (3), anche se arrivano al contrario.
        let rows = nest(vec![t("p", 1, &[]), t("y", 3, &["p"]), t("x", 2, &["p"])]);
        assert_eq!(shape(&rows), ["p", "  x", "  y"]);
    }

    #[test]
    fn task_with_two_requirements_appears_under_both() {
        let rows = nest(vec![
            t("x", 1, &[]),
            t("y", 2, &[]),
            t("comune", 3, &["x", "y"]),
        ]);
        assert_eq!(shape(&rows), ["x", "  comune", "y", "  comune"]);
    }

    #[test]
    fn cycles_are_cut_and_every_task_still_appears() {
        let rows = nest(vec![t("a", 1, &["b"]), t("b", 2, &["a"])]);
        assert_eq!(shape(&rows), ["a", "  b"]);
        let rows = nest(vec![t("a", 1, &["a"])]);
        assert_eq!(shape(&rows), ["a"]);
    }

    #[test]
    fn dependencies_outside_the_list_are_ignored() {
        // Il requisito non è nella lista (es. completato e nascosto): il dipendente è una radice.
        let rows = nest(vec![t("accarezzare", 1, &["comprare"])]);
        assert_eq!(shape(&rows), ["accarezzare"]);
    }
}
