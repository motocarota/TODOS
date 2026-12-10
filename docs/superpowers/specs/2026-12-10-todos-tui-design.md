# TODOS — TUI per gestire i TODO di più progetti

Data: 2026-12-10
Stato: approvato in brainstorming, in attesa di revisione della spec

## Obiettivo

Uno strumento locale per macOS, scritto in Rust, per gestire i TODO di più progetti.
I dati sono file markdown in `~/.TODOS`, modificabili sia dall'app sia a mano
(Finder, Sublime Text, shell). Il disco è l'unica fonte di verità.

### Criteri di successo

- All'avvio si vede l'elenco dei progetti con il numero di task.
- Si entra in un progetto, si spunta un task come completato, si apre il task in Sublime Text.
- Si creano ed eliminano progetti e task dall'app.
- File e cartelle creati o modificati a mano compaiono nell'app senza riavviarla.
- L'app non corrompe mai un file scritto a mano.

### Fuori scope (v1)

Filtri o ricerca per tag, ordinamento configurabile, sincronizzazione, priorità/scadenze,
sottocartelle dentro un progetto, editor configurabile, impacchettamento `.app`.

## Modello dati su disco

```
~/.TODOS/
  General/
    torta-margherita.md
  DNNR/
    ...
```

- **Progetto** = ogni cartella non nascosta direttamente sotto `~/.TODOS`.
- **Task** = ogni file `*.md` non nascosto direttamente dentro la cartella di un progetto.
  Le sottocartelle e gli altri file vengono ignorati.
- Al primo avvio vengono create `~/.TODOS` e `~/.TODOS/General`, se mancano.

### Formato del task

```markdown
---
title: Torta margherita
created: 2026-12-10
completed:
tags: []
---

Corpo libero in markdown.
```

| Campo | Tipo | Se manca / è vuoto |
|---|---|---|
| `title` | stringa | nome del file senza `.md` |
| `created` | data `YYYY-MM-DD` | data di creazione del file (fallback: mtime) |
| `completed` | data `YYYY-MM-DD` o vuoto | non completato; qualunque valore non vuoto = completato |
| `tags` | lista di stringhe | lista vuota |
| `priority` | `high` / `medium` / `low` (maiuscole indifferenti) | `medium`; anche se vuoto o sconosciuto |

Altri campi YAML sono ammessi: ignorati in lettura, preservati in scrittura.

Il frontmatter è presente se il file inizia con una riga `---` e ha una seconda riga `---`
di chiusura. Altrimenti l'intero file è corpo.

### Lettura tollerante

- **Nessun frontmatter:** si applicano tutti i default della tabella.
- **YAML non valido:** il task viene mostrato col nome del file e un marcatore `⚠`.
  La spunta è disabilitata su quel task (la riga di stato spiega il motivo). L'apertura
  in Sublime e l'eliminazione funzionano.

### Scrittura chirurgica

- **Priorità (tasto `p`):** sostituisce solo la riga `priority:` con `priority: high|medium|low`
  (in minuscolo), oppure la aggiunge prima del `---` di chiusura. Valgono le stesse regole della spunta.
  I task creati dall'app non hanno la riga `priority:`, perché il campo è implicito.
- **Spunta come completato:** imposta `completed: <oggi>`. **Rimuovi la spunta:** imposta `completed:`.
- Si modifica solo la riga `completed:` del frontmatter. Se manca, viene aggiunta prima
  del `---` di chiusura. Se il frontmatter non esiste, viene aggiunto in testa al file
  (`title` dal nome del file, `created` da default, `completed`, `tags: []`) e il corpo
  esistente rimane invariato.
- Ogni byte fuori dalla riga `completed:` resta identico.
- Le scritture sono atomiche: file temporaneo nella stessa cartella, poi `rename`.

### Creazione

- **Task:** lo slug deriva dal titolo. Si passa in minuscolo, si traslitterano gli accenti
  in ASCII (`è→e`) e ogni sequenza di caratteri non `[a-z0-9]` diventa `-`; poi si tolgono
  i `-` iniziali e finali. Se lo slug è vuoto, il titolo viene rifiutato. Se il file esiste
  già, si aggiunge `-2`, `-3`, … Il file contiene il frontmatter con `title` (titolo
  originale), `created` (oggi), `completed` vuoto, `tags: []` e nessun corpo.
- **Progetto:** il nome della cartella è il testo inserito, dopo il trim. Vengono rifiutati
  i nomi vuoti, quelli che contengono `/`, quelli che iniziano con `.` e quelli già esistenti.

### Eliminazione

Task e progetti vengono spostati nel Cestino di macOS (crate `trash`), mai cancellati
definitivamente. Serve sempre una conferma `y/n`.

## Interfaccia (TUI)

Il terminale funziona a schermo intero (ratatui + crossterm). In ogni vista c'è una riga
di aiuto con i tasti e una riga di stato per conferme ed errori, che si svuota al tasto successivo.

### Vista Progetti (iniziale)

```
 TODOS

 > General        2/4 task
   DNNR           5/13 task
   HACCP          0/9 task

 ↑↓/jk muovi  ⏎ apri  n nuovo  d elimina  q esci
```

- Il conteggio è `aperti/totali`.
- L'ordine è alfabetico, senza distinzione di maiuscole, con `General` sempre primo.
- `⏎` apre la vista Task del progetto selezionato.
- `n` apre l'input inline "Nuovo progetto:". `⏎` conferma, `esc` annulla.
- `d` chiede `Spostare "<nome>" e N task nel Cestino? y/n`.
- `q` esce.

### Vista Task

```
 General

 > [ ] mandare la fattura a tizio  #lavoro
   [ ] comprare le crocchette     #gatto
   [x] comprare un gatto          #gatto

 ␣ completa  p priorità  ⏎ apri  n nuovo  d elimina  h nascondi completati  esc indietro  q esci
```

- I task aperti sono raggruppati per priorità sotto le intestazioni `HIGH`, `MEDIUM` e `LOW`.
  I completati vanno tutti in fondo, sotto `COMPLETATI`, qualunque sia la loro priorità. Dentro ogni
  gruppo l'ordine è per `created` crescente, poi per nome del file. I gruppi vuoti non compaiono e le
  intestazioni non si possono selezionare.
- I tag compaiono come `#tag` dopo il titolo, solo in visualizzazione.
- `spazio` alterna lo stato completato (scrittura chirurgica). Il cursore resta sulla stessa riga.
- `p` cambia la priorità a rotazione: MEDIUM → HIGH → LOW → MEDIUM. Il cursore segue il task nel
  nuovo gruppo. È disabilitato sui task con `⚠`.
- `⏎` esegue `open -a "Sublime Text" <path>`. La TUI resta attiva. Se il comando fallisce,
  compare un errore nella riga di stato.
- `n` apre l'input inline "Nuovo task:". `⏎` crea il file e si resta nella lista, con la
  selezione sul nuovo task. `esc` annulla.
- `d` chiede `Spostare "<titolo>" nel Cestino? y/n`.
- `h` mostra o nasconde i completati. Vale solo per la sessione; all'avvio i completati sono visibili.
- `esc` o `backspace` torna alla vista Progetti.
- `q` esce.

### Ricarica automatica

Un watcher (`notify` + debouncer, ~200 ms) osserva `~/.TODOS` in modo ricorsivo.
A ogni evento la vista corrente viene ricaricata dal disco. La selezione resta sullo
stesso progetto o file (per path), anche se l'ordine cambia. Se l'elemento selezionato
non esiste più, la selezione si sposta all'indice più vicino. Se il progetto aperto
viene eliminato, si torna alla vista Progetti.

## Architettura

Un unico crate binario `todos`.

| Modulo | Responsabilità | Dipende da |
|---|---|---|
| `task` | Parsing di un file task (frontmatter + corpo) in `Task`; toggle chirurgico di `completed`; rendering del file per un nuovo task; slug. Funzioni pure su stringhe dove possibile. | `serde`, crate YAML |
| `store` | Accesso al filesystem con radice parametrica: elenco progetti e conteggi, caricamento dei task di un progetto, creazione progetto/task, toggle (lettura → `task` → scrittura atomica), eliminazione nel Cestino. | `task`, `trash` |
| `app` | Stato della UI senza I/O di terminale: vista, selezione, modalità (normale / input / conferma), filtro dei completati, messaggio di stato. `handle_key(KeyEvent) -> Vec<Action>` più l'applicazione delle azioni tramite `store`. | `store` |
| `ui` | Funzioni di rendering ratatui da `&App` a frame. | `app`, `ratatui` |
| `main` | Setup e ripristino del terminale (anche nel panic hook), event loop su un canale che unisce tasti ed eventi del watcher, esecuzione di `open`. | tutto |

L'apertura in Sublime passa da una piccola astrazione (`Opener`), così che i test di
`app` non avviino processi.

### Gestione errori

- Non ci sono `unwrap`/`expect` sull'I/O. Gli errori di `store` (tipo `thiserror`) vengono
  mostrati nella riga di stato e l'app continua.
- Errori fatali solo all'avvio (impossibile creare `~/.TODOS`, terminale non disponibile):
  messaggio su stderr e codice di uscita ≠ 0.
- Il terminale viene sempre ripristinato all'uscita, anche in caso di panic.

## Test

- **`task`:** parsing con, senza e con frontmatter rotto; default; toggle avanti e indietro
  con verifica che il resto del file sia identico byte per byte; aggiunta di `completed:`
  quando manca; aggiunta del frontmatter a un file che non ne ha; conservazione dei campi
  extra; slug (accenti, simboli, vuoto).
- **`store`:** su directory temporanea (`tempfile`): elenco e ordinamento dei progetti,
  conteggi, file e cartelle ignorati, creazione con collisioni, nomi di progetto non validi,
  ordinamento dei task.
- **`app`:** sequenze di tasti → vista, selezione, modalità e azioni attese; mantenimento
  della selezione dopo il reload.
- **`ui`:** rendering delle due viste con `ratatui::backend::TestBackend`.

## Prerequisiti

Rust non è installato sulla macchina: installarlo con `rustup` (Homebrew è disponibile).
Il binario finale si installa con `cargo install --path .` e si lancia con `todos`.
