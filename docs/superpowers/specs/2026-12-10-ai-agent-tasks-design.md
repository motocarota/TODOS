# Claude lavora in autonomia sui task con tag `AI`

## Context

Il task `~/.TODOS/TODOS/tasto-per-assegnare-a-claude-un-task.md` chiede che Claude possa prendere
e portare a termine da solo i task marcati `AI`, lasciando un report e mettendo il task in
"da testare" in attesa dell'approvazione umana. Le code (lavoro di Claude, approvazione umana)
devono essere visibili nella TUI.

Decisioni prese con l'utente:
- **Trigger dalla TUI**: `x` aggiunge/toglie il tag `AI` (= coda), `X` avvia Claude.
- **Isolamento**: ogni task gira in un git worktree su branch `ai/<slug>`; merge a cura dell'umano.
- **Repo del progetto**: file nascosto `~/.TODOS/<progetto>/.project.yml` con `repo:`.
- **Stato**: nuovo campo `status:` (`working` | `review` | `failed`); `completed:` resta
  l'approvazione umana. Risolve anche il task "tag da testare".

## Design

### Flusso
```
x  → tags: [..., AI]                         (CODA AI)
X  → spawn detached `todos agent-run <task>`  
       ├─ status: working, ai_branch: ai/<slug>   (IN LAVORAZIONE)
       ├─ git worktree add ~/.cache/todos/worktrees/<progetto>/<slug> -b ai/<slug>  (riusa se esiste)
       ├─ claude -p <prompt> (cwd = worktree) > ~/.cache/todos/logs/<progetto>-<slug>.log
       │    Claude: riceve AGENTS.md + il testo del task nel prompt, implementa, committa sul
       │    branch; la sua risposta finale (il report) la aggiunge agent-run al task
       │    (aggiornamento: Claude non ha accesso a ~/.TODOS, lock per un solo agente per task)
       └─ exit 0 → status: review (DA TESTARE)  |  exit ≠ 0 → status: failed
space → completed: <data>  (approvazione umana, come oggi)
```
Il watcher esistente ricarica la TUI a ogni cambio del file (stato e report live). `agent-run`
è un processo separato: sopravvive alla chiusura della TUI, e se la TUI è chiusa lo stato si
aggiorna lo stesso. Solo `agent-run` scrive il frontmatter, Claude scrive solo nel corpo.

### Componenti

1. **`src/task.rs`**: `Status` enum (`Working`/`Review`/`Failed`, parse case-insensitive,
   sconosciuto = nessuno) in `Meta.status`; `set_status(content, Option<Status>, ..)`,
   `set_tags(content, &[String], ..)` e `set_ai_branch` costruiti sul `set_field` esistente
   (modifica di una sola riga e controllo di rilettura). I tag in stile blocco multiriga
   finiscono in `UnsafeEdit`, che viene mostrato come errore: accettabile.
2. **`src/store.rs`**: `toggle_tag(path, "AI")`, `set_status`, `set_ai_branch` (come
   `set_priority`, con `write_atomic`); `project_config(project) -> Result<ProjectConfig>` che
   legge `.project.yml`:
   ```yaml
   repo: ~/projects/TODOS          # obbligatorio per X
   base: main                      # opzionale, default = HEAD del repo
   max_budget_usd: 5               # opzionale, default 5
   allowed_tools: ["Bash(cargo:*)", "Bash(git:*)"]   # opzionale, si aggiunge ai default
   ```
   `TaskEntry` riceve `status` e `ai_branch`.
3. **`src/agent.rs`** (nuovo): logica di `agent-run`, con parti pure testabili:
   `build_prompt(task, config, paths)`, `claude_args(config, paths)` (`-p`,
   `--permission-mode acceptEdits`, `--add-dir <dir progetto>`, `--allowedTools ...`,
   `--max-budget-usd`), `worktree_path/branch_name(slug)`, e `run(store, task, runner)` con un
   trait `Runner` (git + claude) per poterlo testare con un fake. Crea `~/.TODOS/AGENTS.md` dal
   default incorporato (`include_str!("../assets/AGENTS.md")`) se manca e non lo sovrascrive
   mai: l'utente lo può personalizzare.
4. **`assets/AGENTS.md`** (nuovo): istruzioni per l'agente. Lavora solo su questo task, nel
   worktree. Esegue i test del progetto. Committa sul branch. Appende al task
   `## Report AI (YYYY-MM-DD)` con le sezioni *Implementazione*, *Parti mancanti*,
   *Decisioni prese* e *Branch*. Non modifica il frontmatter e non fa merge né push. Se è
   bloccato scrive il report con le parti mancanti ed esce normalmente.
5. **`src/main.rs`**: se `args[1] == "agent-run"` → `agent::run(...)`, senza TUI. `X` avvia
   `current_exe() agent-run <path>` con `process_group(0)` e stdio null.
6. **`src/app.rs`**: `x` → toggle del tag `AI`. `X` → senza `.project.yml`/`repo` mostra un
   errore di stato; se il task è `working` chiede conferma `y` ("già in lavorazione,
   rilanciare?", per i run interrotti); altrimenti avvia. Lo spawn passa da un trait iniettato
   come `Opener` (es. `Launcher`), così i test non lanciano processi.
7. **`src/ui.rs`** + ordinamento: una funzione `group(task)` condivisa da sort e rendering.
   Ordine: `HIGH`, `MEDIUM`, `LOW`, `CODA AI` (tag AI, senza status, aperti), `IN LAVORAZIONE`,
   `DA TESTARE` (`review`, più `failed` con marcatore `✗`), `NOTE`, `COMPLETATI` (completed
   vince su status). L'annidamento per `depends_on` resta com'è. Aggiornare l'help di `x`/`X`.
8. **README**: campo `status`, `.project.yml`, tasti `x`/`X`, AGENTS.md, flusso di review/merge.

### Errori
- Manca il config/repo, oppure il repo non è un repo git → messaggio nella status line, nessuno
  spawn.
- `git worktree add` fallisce → `status: failed`, con l'errore nel log.
- `agent-run` ucciso (reboot) → il task resta `working`: `X` chiede conferma e rilancia, il
  worktree viene riusato.

## Implementazione

0. Salvare questo design come spec in `docs/superpowers/specs/2026-12-10-ai-agent-tasks-design.md`
   e committarlo; poi piano dettagliato con writing-plans.
1. TDD per gli step 1→7 sopra, nell'ordine (`task` → `store` → `agent` → `app`/`ui` → `main`).

File principali: `src/task.rs`, `src/store.rs`, `src/agent.rs` (nuovo), `src/app.rs`,
`src/ui.rs`, `src/main.rs`, `src/lib.rs`, `assets/AGENTS.md` (nuovo), `README.md`.
Riusare: `task::set_field`/`replace_line`, `store::write_atomic`, `store::load_task`,
il pattern di iniezione di `Opener`, `testutil.rs`.

## Verifica

- `cargo test`: parsing di `status`, `set_status`/`set_tags` (round-trip, byte invariati),
  raggruppamento/ordine dei gruppi nuovi, `x`/`X` con un launcher fake, `agent::run` con un
  runner fake (exit 0 → review, ≠0 → failed, worktree già esistente).
- E2E manuale: `TODOS_DIR=/tmp/td`, un progetto con `.project.yml` che punta a un repo git
  di prova, un task "aggiungi un file hello.txt". `x` → CODA AI, `X` → IN LAVORAZIONE →
  DA TESTARE, report nel preview, branch `ai/<slug>` con il commit, log in
  `~/.cache/todos/logs/`. Usare `max_budget_usd: 1`.
