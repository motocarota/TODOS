# TODOS — TUI per gestire i TODO di più progetti

Data: 2026-12-10
Stato: approvato in brainstorming, in attesa di revisione della spec

## Obiettivo

Uno strumento locale per macOS, scritto in Rust, per gestire i TODO di più progetti.
I dati sono file markdown in `~/.TODOS`, modificabili sia dall'app sia a mano
(Finder, Sublime Text, shell). Il disco è l'unica fonte di verità.

### Criteri di successo

- All'avvio si vede l'elenco dei progetti con il numero di task.
- Si seleziona un progetto, si legge un task nell'anteprima, lo si spunta come completato e lo si apre in Sublime Text.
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
  Le sottocartelle (tranne `NOTES`) e gli altri file vengono ignorati.
- **Nota** = ogni file `*.md` non nascosto direttamente dentro `<progetto>/NOTES/`. Ha lo stesso
  formato di un task, ma non si completa: `completed`, `priority` e `depends_on` vengono ignorati.
  Le note non contano nei conteggi `aperti/totali` dei progetti.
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
| `depends_on` (anche `depends on`) | lista di nomi di file dello stesso progetto (`.md` facoltativo), o stringa separata da virgole | nessun requisito; i nomi con `/`, che iniziano con `.` o di file inesistenti sono ignorati |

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
- **Rinomina (tasto `r`):** sostituisce solo la riga `title:` (con gli apici se servono), oppure la
  aggiunge. Valgono le stesse regole della spunta. Il nome del file non cambia, così i `depends_on`
  che lo citano restano validi.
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
- **Nota (tasto `A`):** stesso slug e stesse regole dei task, nella cartella `<progetto>/NOTES/`,
  creata se manca. Il frontmatter ha `title`, `created` e `tags: []`, senza `completed:`.
- **Progetto:** il nome della cartella è il testo inserito, dopo il trim. Vengono rifiutati
  i nomi vuoti, quelli che contengono `/`, quelli che iniziano con `.` e quelli già esistenti.

### Eliminazione

Task e progetti vengono spostati nel Cestino di macOS (crate `trash`), mai cancellati
definitivamente. Serve sempre una conferma `y/n`.

## Interfaccia (TUI)

Il terminale funziona a schermo intero (ratatui + crossterm). C'è un'unica vista a tre pannelli.
In fondo stanno una riga di stato per conferme ed errori, che si svuota al tasto successivo, e una
riga di aiuto con i tasti del pannello attivo.

```
┌ Progetti ──────┐┌ General ──────────────────────────────┐
│> General  2/3  ││  HIGH                                 │   40% dell'altezza
│  DNNR     5/13 ││> [ ] Torta margherita  #casa          │   colonne 30% / 70%
│  HACCP    0/9  ││  MEDIUM                               │
│                ││  [ ] comprare le crocchette  #gatto   │
└────────────────┘└───────────────────────────────────────┘
┌ torta-margherita.md ────────────────────────────────────┐
│---                                                      │
│title: Torta margherita                                  │   60% dell'altezza
│...                                                      │
└─────────────────────────────────────────────────────────┘
 riga di stato
 hjkl naviga  ␣ completa  p priorità  r rinomina  ⏎ apri  n nuovo  N sottotask  d elimina  c nascondi completati  q esci
```

### Focus e navigazione

- Il focus è sempre su un pannello, che ha il bordo evidenziato. All'avvio è su Progetti.
- `l`/`→` sposta il focus in avanti (Progetti → Task → Anteprima). `h`/`←` lo riporta indietro.
  Anche `esc`/`backspace` tornano indietro di un pannello. L'Anteprima prende il focus solo
  se c'è un task selezionato.
- `j`/`k` e `↓`/`↑` muovono la selezione nella lista che ha il focus. Nell'Anteprima scorrono
  il testo, che si ferma quando l'ultima riga del file arriva in cima al pannello.
- Ogni pannello mostra sempre la selezione (`> `), ma è in negativo solo dove c'è il focus.
- `c` mostra o nasconde i completati, da qualunque pannello. Vale solo per la sessione; all'avvio
  i completati sono visibili.
- `a` mostra o nasconde le note, da qualunque pannello, con le stesse regole di `c`. All'avvio le
  note sono visibili.
- `A` (shift-a) apre l'input inline `Nuova nota:`, da qualunque pannello, e crea una nota nel progetto
  selezionato. La selezione va sulla nuova nota; se le note erano nascoste tornano visibili.
- `q` esce.

### Pannello Progetti

- Ogni riga mostra il nome e il conteggio `aperti/totali`.
- L'ordine è alfabetico, senza distinzione di maiuscole, con `General` sempre primo.
- Spostando la selezione, il pannello Task mostra subito i task del progetto evidenziato.
- `⏎` equivale a `l`.
- `n` apre l'input inline "Nuovo progetto:". `⏎` conferma, `esc` annulla.
- `d` chiede `Spostare "<nome>" e N task nel Cestino? y/n`.

### Pannello Task

Il titolo del pannello è il nome del progetto selezionato.

- I task aperti sono raggruppati per priorità sotto le intestazioni `HIGH`, `MEDIUM` e `LOW`.
  I completati vanno tutti in fondo, sotto `COMPLETATI`, qualunque sia la loro priorità. Dentro ogni
  gruppo l'ordine è per `created` crescente, poi per nome del file. I gruppi vuoti non compaiono e le
  intestazioni non si possono selezionare.
- Le note del progetto stanno sotto l'intestazione `NOTE`, tra i task aperti e `COMPLETATI` (in fondo
  se i completati sono nascosti), in ordine alfabetico di titolo. Non hanno la casella `[ ]`, non si
  annidano e non hanno sottotask. `spazio`, `p` e `N` su una nota non fanno nulla e la riga di stato
  spiega perché; `r`, `⏎` e `d` funzionano come sui task.
- I tag compaiono come `#tag` dopo il titolo, solo in visualizzazione.
- **Requisiti (`depends_on`):** un task che richiede un altro task visibile non compare al livello
  principale ma annidato sotto ognuno dei suoi requisiti (anche più volte), rientrato di due spazi
  per livello; le catene si annidano su più livelli. Solo i task di primo livello decidono il gruppo:
  quelli annidati seguono il genitore qualunque sia la loro priorità o il loro stato, anche quando il
  requisito è completato e sta in `COMPLETATI`. I figli sono in ordine di `created` e poi di nome del
  file. Un task già presente tra i propri antenati non si ripete (cicli); se un task è solo in un ciclo,
  il primo nell'ordine normale diventa radice. L'albero si calcola sui task visibili: con `c`, un
  requisito completato nascosto libera i suoi dipendenti, che tornano nel loro gruppo. Le righe
  annidate si selezionano e accettano tutti i tasti; la spunta non è mai bloccata dai requisiti.
  L'app scrive `depends_on` solo nei sottotask creati con `N`; per il resto si modifica a mano.
  I conteggi dei progetti non cambiano.
- Spostando la selezione, l'Anteprima mostra subito il file del task evidenziato.
- `spazio` alterna lo stato completato (scrittura chirurgica). Il cursore resta sulla stessa riga.
- `p` cambia la priorità a rotazione: MEDIUM → HIGH → LOW → MEDIUM. Il cursore segue il task nel
  nuovo gruppo. È disabilitato sui task con `⚠`.
- `r` apre l'input inline `Rinomina:` già riempito con il titolo attuale. `⏎` salva e la selezione
  resta sul task; un titolo vuoto viene rifiutato e l'input resta aperto. `esc` annulla. È
  disabilitato sui task con `⚠`.
- `⏎` esegue `open -a "Sublime Text" <path>`. La TUI resta attiva. Se il comando fallisce,
  compare un errore nella riga di stato.
- `n` apre l'input inline "Nuovo task:". `⏎` crea il file e si resta nella lista, con la
  selezione sul nuovo task. `esc` annulla.
- `N` (shift-n) apre l'input inline `Nuovo sottotask di "<titolo>":` e crea un sottotask del task
  selezionato: un nuovo task come con `n`, con in più `depends_on: ['<file del genitore>']`
  (sempre tra apici singoli). Compare annidato sotto il genitore, con la selezione su di lui
  (sulla prima occorrenza, se il genitore compare più volte). Funziona anche sui task con `⚠`.
- `d` chiede `Spostare "<titolo>" nel Cestino? y/n`.

### Pannello Anteprima

- Il titolo è il nome del file (`NOTES/<file>` per le note). Il contenuto è il file grezzo, frontmatter incluso, con a capo
  automatico. I byte non UTF-8 compaiono come `�`.
- Lo scroll riparte da zero quando cambia il task selezionato.
- `spazio`, `p`, `r`, `⏎`, `n`, `N` e `d` agiscono sul task mostrato, come nel pannello Task. Dopo la spunta
  la selezione resta su quel task, invece che sulla stessa riga.
- Se non c'è nessun task il pannello mostra "Nessun task selezionato". Se il task mostrato sparisce
  e il progetto non ha più task, il focus torna al pannello Task.

### Ricarica automatica

Un watcher (`notify` + debouncer, ~200 ms) osserva `~/.TODOS` in modo ricorsivo.
A ogni evento si ricaricano dal disco progetti, task e anteprima. La selezione resta sullo
stesso progetto e sullo stesso file (per path), anche se l'ordine cambia, e anche lo scroll
dell'anteprima resta dov'era. Se l'elemento selezionato non esiste più, la selezione si sposta
all'indice più vicino. Se il progetto aperto viene eliminato mentre il focus è su Task o
Anteprima, il focus torna su Progetti.

## Architettura

Un unico crate binario `todos`.

| Modulo | Responsabilità | Dipende da |
|---|---|---|
| `task` | Parsing di un file task (frontmatter + corpo) in `Task`; toggle chirurgico di `completed`; rendering del file per un nuovo task; slug. Funzioni pure su stringhe dove possibile. | `serde`, crate YAML |
| `store` | Accesso al filesystem con radice parametrica: elenco progetti e conteggi, caricamento dei task di un progetto, creazione progetto/task, toggle (lettura → `task` → scrittura atomica), eliminazione nel Cestino. | `task`, `trash` |
| `tree` | Funzione pura `nest`: dai task ordinati alle righe ad albero (`TaskRow` con livello), con i dipendenti sotto i loro requisiti (`depends_on`). | `store` |
| `app` | Stato della UI senza I/O di terminale: pannello con il focus, selezione di progetto e task, contenuto e scroll dell'anteprima, modalità (normale / input / conferma), filtro dei completati, messaggio di stato. `handle_key(KeyEvent) -> Vec<Action>` più l'applicazione delle azioni tramite `store`. | `store` |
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
- **`app`:** sequenze di tasti → focus, selezione, modalità e azioni attese; mantenimento
  della selezione dopo il reload.
- **`ui`:** rendering dei tre pannelli con `ratatui::backend::TestBackend`.

## Prerequisiti

Rust non è installato sulla macchina: installarlo con `rustup` (Homebrew è disponibile).
Il binario finale si installa con `cargo install --path .` e si lancia con `todos`.
