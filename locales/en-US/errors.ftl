# ./locales/en-US/errors.ftl
# Structured enchi-core errors. Placeholders are data, never translated tokens.

error-missing-home = enchi: cannot determine home directory for ENCHI_ROOT
error-invalid-directory = enchi: cannot change working directory to `{ $path }`
error-invalid-version = enchi: invalid version `{ $version }` ignored in `{ $path }`
error-no-local-version = enchi: no local version configured for this directory
error-version-not-installed =
    enchi: version `{ $version }` is not installed (set by { $origin })
    hint: run `enchi install { $version }` to install it, or `enchi versions` to see installed versions
error-unknown-config-key = enchi: unknown config key `{ $key }`
error-invalid-config-value = enchi: invalid value `{ $value }` for config key `{ $key }`
error-version-already-installed = enchi: version `{ $version }` is already installed
error-unknown-version = enchi: no known versions match `{ $version }`
error-unsupported-install-target = enchi: cannot install `{ $version }` on this platform; Enchi installs CPython and PyPy
error-missing-install-version = enchi: install operation requires at least one version argument
error-checksum-mismatch =
    enchi: checksum mismatch for `{ $url }` ({ $algorithm }): expected { $expected }, got { $actual }
    hint: nothing was installed. Retry once; if it happens again, pick another release from `enchi install --list` (python.org's checksums do not match the files for many releases up to 3.3)
error-missing-checksum =
    enchi: unable to obtain a publisher checksum for `{ $source }`
    hint: Enchi never installs a download it cannot verify; pick another release from `enchi install --list`
error-io = { $message }
error-self-update-portable = enchi: self-update only supports portable installs launched from `{ $expected }`; current executable is `{ $current }`
error-self-update-managed = enchi: this install is managed by a package manager ({ $source }); update it with: { $command }
