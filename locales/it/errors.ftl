# ./locales/it/errors.ftl
# Structured enchi-core errors. Placeholders are data, never translated tokens.

error-missing-home = enchi: impossibile determinare la directory home per ENCHI_ROOT
error-invalid-directory = enchi: impossibile cambiare la directory di lavoro in `{ $path }`
error-invalid-version = enchi: versione non valida `{ $version }` ignorata in `{ $path }`
error-no-local-version = enchi: nessuna versione locale configurata per questa directory
error-version-not-installed =
    enchi: la versione `{ $version }` non è installata (impostata da { $origin })
    suggerimento: eseguire `enchi install { $version }` per installarla, oppure `enchi versions` per vedere le versioni installate
error-unknown-config-key = enchi: chiave di configurazione sconosciuta `{ $key }`
error-invalid-config-value = enchi: valore non valido `{ $value }` per la chiave di configurazione `{ $key }`
error-version-already-installed = enchi: la versione `{ $version }` è già installata
error-unknown-version = enchi: nessuna versione nota corrisponde a `{ $version }`
error-unsupported-install-target = enchi: impossibile installare `{ $version }` su questa piattaforma; Enchi installa CPython e PyPy
error-missing-install-version = enchi: l’operazione di installazione richiede almeno un argomento di versione
error-checksum-mismatch =
    enchi: checksum non corrispondente per `{ $url }` ({ $algorithm }): previsto { $expected }, ottenuto { $actual }
    suggerimento: non è stato installato nulla. Riprova una volta; se succede ancora, scegli un’altra versione da `enchi install --list` (per molte versioni fino alla 3.3 i checksum di python.org non corrispondono ai file)
error-missing-checksum =
    enchi: impossibile ottenere un checksum dell’editore per `{ $source }`
    suggerimento: Enchi non installa mai un download che non può verificare; scegli un’altra versione da `enchi install --list`
error-io = { $message }
error-self-update-portable = enchi: l’auto-aggiornamento supporta solo installazioni portatili avviate da `{ $expected }`; l’eseguibile attuale è `{ $current }`
error-self-update-managed = enchi: questa installazione è gestita da un gestore di pacchetti ({ $source }); aggiornarla con: { $command }
