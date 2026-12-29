# ./locales/de/errors.ftl
# Structured enchi-core errors. Placeholders are data, never translated tokens.

error-missing-home = enchi: Home-Verzeichnis für ENCHI_ROOT kann nicht ermittelt werden
error-invalid-directory = enchi: Wechsel des Arbeitsverzeichnisses zu `{ $path }` nicht möglich
error-invalid-version = enchi: ungültige Version `{ $version }` in `{ $path }` ignoriert
error-no-local-version = enchi: keine lokale Version für dieses Verzeichnis konfiguriert
error-version-not-installed =
    enchi: Version `{ $version }` ist nicht installiert (gesetzt von { $origin })
    Hinweis: mit `enchi install { $version }` installieren oder mit `enchi versions` installierte Versionen anzeigen
error-unknown-config-key = enchi: unbekannter Konfigurationsschlüssel `{ $key }`
error-invalid-config-value = enchi: ungültiger Wert `{ $value }` für Konfigurationsschlüssel `{ $key }`
error-version-already-installed = enchi: Version `{ $version }` ist bereits installiert
error-unknown-version = enchi: keine bekannte Version passt zu `{ $version }`
error-unsupported-install-target = enchi: `{ $version }` kann auf dieser Plattform nicht installiert werden; Enchi installiert CPython und PyPy
error-missing-install-version = enchi: Installationsvorgang erfordert mindestens ein Versionsargument
error-checksum-mismatch =
    enchi: Prüfsummenabweichung für `{ $url }` ({ $algorithm }): erwartet { $expected }, erhalten { $actual }
    Hinweis: Es wurde nichts installiert. Versuchen Sie es einmal erneut; passiert es wieder, wählen Sie eine andere Version aus `enchi install --list` (bei vielen Versionen bis 3.3 passen die Prüfsummen von python.org nicht zu den Dateien)
error-missing-checksum =
    enchi: vom Herausgeber bereitgestellte Prüfsumme für `{ $source }` konnte nicht ermittelt werden
    Hinweis: Enchi installiert nie einen Download, den es nicht prüfen kann; wählen Sie eine andere Version aus `enchi install --list`
error-io = { $message }
error-self-update-portable = enchi: Selbstupdate unterstützt nur portable Installationen, die von `{ $expected }` gestartet wurden; aktuelle Datei ist `{ $current }`
error-self-update-managed = enchi: Diese Installation wird von einem Paketmanager ({ $source }) verwaltet; Aktualisierung mit: { $command }
