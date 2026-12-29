# ./locales/ru/errors.ftl
# Structured enchi-core errors. Placeholders are data, never translated tokens.

error-missing-home = enchi: не удалось определить домашний каталог для ENCHI_ROOT
error-invalid-directory = enchi: не удалось сменить рабочий каталог на `{ $path }`
error-invalid-version = enchi: недопустимая версия `{ $version }` проигнорирована в `{ $path }`
error-no-local-version = enchi: для этого каталога не настроена локальная версия
error-version-not-installed =
    enchi: версия `{ $version }` не установлена (задана { $origin })
    подсказка: выполните `enchi install { $version }`, чтобы установить её, или `enchi versions`, чтобы увидеть установленные версии
error-unknown-config-key = enchi: неизвестный ключ конфигурации `{ $key }`
error-invalid-config-value = enchi: недопустимое значение `{ $value }` для ключа конфигурации `{ $key }`
error-version-already-installed = enchi: версия `{ $version }` уже установлена
error-unknown-version = enchi: нет известных версий, соответствующих `{ $version }`
error-unsupported-install-target = enchi: не удаётся установить `{ $version }` на этой платформе; Enchi устанавливает CPython и PyPy
error-missing-install-version = enchi: для установки нужен хотя бы один аргумент версии
error-checksum-mismatch =
    enchi: несовпадение контрольной суммы для `{ $url }` ({ $algorithm }): ожидалось { $expected }, получено { $actual }
    подсказка: ничего не установлено. Повторите один раз; если ошибка повторится, выберите другой выпуск из `enchi install --list` (для многих выпусков до 3.3 контрольные суммы python.org не совпадают с файлами)
error-missing-checksum =
    enchi: не удалось получить контрольную сумму издателя для `{ $source }`
    подсказка: Enchi не устанавливает загрузку, которую не может проверить; выберите другой выпуск из `enchi install --list`
error-io = { $message }
error-self-update-portable = enchi: самообновление поддерживает только переносимые установки, запущенные из `{ $expected }`; текущий файл — `{ $current }`
error-self-update-managed = enchi: эта установка управляется менеджером пакетов ({ $source }); обновите её командой: { $command }
