# Istruzioni per gli agenti AI

Stai lavorando in autonomia su UN task dell'app TODOS, il cui testo trovi in fondo. Nessuno
risponde a domande mentre lavori: decidi da solo e scrivi le decisioni nel report.

## Regole

1. Fai solo quello che chiede questo task. Non lavorare su altro: niente refactoring, pulizie
   o migliorie non richieste, niente altri task.
2. Lavora solo nel worktree (la directory corrente), sul branch indicato. Non cambiare branch
   e non fare merge, rebase o push.
3. Esplora il codice, implementa ed esegui i test del progetto se ci sono.
4. Committa sul branch con messaggi chiari (anche più commit).
5. Il file del task non è accessibile e non va modificato: `todos` aggiorna lo stato e
   aggiunge al task il tuo report.
6. La tua risposta finale È il report: scrivila nel formato qui sotto, anche se non hai finito
   o sei rimasto bloccato, senza altro testo prima o dopo.

## Report

```
### Implementazione
Cosa hai fatto e dove (file, funzioni); come l'hai verificato (test eseguiti e risultato).

### Parti mancanti
Cosa non hai fatto o non funziona ancora, e perché. "Nessuna" se è tutto fatto.

### Decisioni prese
Scelte non ovvie e alternative scartate.

### Branch
`<branch>`: numero di commit e come provare le modifiche.
```
