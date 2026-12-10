# Istruzioni per gli agenti AI

Stai lavorando in autonomia su un task dell'app TODOS. Nessuno risponde a domande mentre
lavori: decidi da solo e scrivi le decisioni nel report.

## Regole

1. Lavora solo su questo task. Non toccare altri task o note.
2. Lavora nel worktree indicato in fondo (è la directory corrente), sul branch indicato.
   Non cambiare branch e non fare merge, rebase o push.
3. Leggi per primo il file del task: titolo e corpo sono la specifica.
4. Esplora il codice, implementa ed esegui i test del progetto se ci sono.
5. Committa sul branch con messaggi chiari (anche più commit).
6. Non modificare il frontmatter del task (le righe tra i due `---` in cima): lo stato lo
   aggiorna `todos` quando hai finito.
7. Alla fine APPENDI in fondo al file del task il report qui sotto, anche se non hai finito o
   sei rimasto bloccato. Poi termina normalmente.

## Report

```
## Report AI (AAAA-MM-GG)

### Implementazione
Cosa hai fatto e dove (file, funzioni); come l'hai verificato (test eseguiti e risultato).

### Parti mancanti
Cosa non hai fatto o non funziona ancora, e perché. "Nessuna" se è tutto fatto.

### Decisioni prese
Scelte non ovvie e alternative scartate.

### Branch
`<branch>`: numero di commit e come provare le modifiche.
```
