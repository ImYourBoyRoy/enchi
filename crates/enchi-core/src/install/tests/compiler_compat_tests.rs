// ./crates/enchi-core/src/install/tests/compiler_compat_tests.rs
//! Rebuilding older releases when this system's compiler rejects them.

use super::super::compiler_compat::{compiler_command, fixes_for, flags};

/// What GCC 15 says about CPython 2.7.18.
const C23_ERRORS: &str = "\
Include/asdl.h:9:15: error: cannot use keyword 'false' as enumeration constant
Include/asdl.h:9:28: error: expected ';', identifier or '(' before 'bool'
make: *** [Makefile:1382: Python/asdl.o] Error 1
";

#[test]
fn c23_keyword_errors_call_for_the_older_standard() {
    assert_eq!(flags(&fixes_for(C23_ERRORS, &[])), "-std=gnu17");
}

#[test]
fn a_setting_that_is_already_in_use_is_not_tried_again() {
    let used = fixes_for(C23_ERRORS, &[]);
    assert!(fixes_for(C23_ERRORS, &used).is_empty());
}

#[test]
fn every_complaint_in_one_build_is_answered_at_once() {
    let output = "\
a.c:1:2: error: implicit declaration of function 'x' [-Wimplicit-function-declaration]
b.c:3:4: error: passing argument 1 from incompatible pointer type [-Wincompatible-pointer-types]
/usr/bin/ld: c.o:(.bss+0x0): multiple definition of `y'; d.o:(.bss+0x0): first defined here
";
    assert_eq!(
        flags(&fixes_for(output, &[])),
        "-std=gnu17 -fcommon -Wno-error=implicit-function-declaration \
         -Wno-error=incompatible-pointer-types"
    );
}

#[test]
fn a_crash_during_the_build_turns_off_the_optimizations_old_code_cannot_take() {
    // CPython 3.3 with GCC 15: the interpreter it just built crashes.
    let output = "make: *** [Makefile:502: pybuilddir.txt] Segmentation fault\n";
    assert_eq!(
        flags(&fixes_for(output, &[])),
        "-std=gnu17 -fno-strict-aliasing -fwrapv -fno-tree-vectorize"
    );
}

#[test]
fn warnings_and_unrelated_errors_change_nothing() {
    let output = "\
a.c:1:2: warning: implicit declaration of function 'x' [-Wimplicit-function-declaration]
Modules/_ssl.c:9:1: error: invalid use of incomplete typedef 'SSL'
";
    assert!(fixes_for(output, &[]).is_empty());
}

#[test]
fn errors_in_a_file_that_no_setting_can_save_do_not_cause_a_rebuild() {
    let output = "\
src/Modules/_ssl.c:5:1: error: implicit declaration of function 'ERR_get_state' [-Wimplicit-function-declaration]
src/Modules/_ssl.c:9:1: error: invalid use of incomplete typedef 'ASN1_OCTET_STRING'
";
    assert!(fixes_for(output, &[]).is_empty());
}

#[test]
fn the_fixes_are_added_to_the_compiler_the_user_chose() {
    let fixes = fixes_for(C23_ERRORS, &[]);
    assert_eq!(compiler_command(None, &fixes), "cc -std=gnu17");
    assert_eq!(
        compiler_command(Some("clang-19"), &fixes),
        "clang-19 -std=gnu17"
    );
}

/// Runs a whole build of a stand-in for CPython, whose `configure` is the given script, and
/// returns the progress steps, the result, and the compiler `make install` ran with.
#[cfg(unix)]
fn build_stand_in(configure: &str) -> (Vec<String>, Result<(), String>, String) {
    build_stand_in_with(configure, |_, _| {})
}

/// `prepare` gets the source folder and the Enchi root, to put more into either.
#[cfg(unix)]
fn build_stand_in_with(
    configure: &str,
    prepare: impl FnOnce(&std::path::Path, &std::path::Path),
) -> (Vec<String>, Result<(), String>, String) {
    use std::fs;

    use super::super::runtime_support::{Libraries, build_cpython_source_install};
    use super::archive_tests::unverifiable_plan;

    let temp = tempfile::tempdir().expect("tempdir");
    let source = temp.path().join("source");
    let build = temp.path().join("build");
    fs::create_dir_all(&source).expect("source");
    fs::create_dir_all(&build).expect("build");
    fs::write(source.join("configure"), configure).expect("configure");
    let plan = unverifiable_plan(temp.path());
    let root = temp.path().join("root");
    prepare(&source, &root);

    let mut steps = Vec::new();
    let mut record = |step: &str| steps.push(step.to_string());
    let result = build_cpython_source_install(
        &plan,
        &source,
        &build,
        &temp.path().join("logs"),
        &Libraries {
            root,
            cache_dir: temp.path().join("cache"),
        },
        Some(&mut record),
    )
    .map_err(|error| error.to_string());
    let installed_with = fs::read_to_string(build.join("installed-with")).unwrap_or_default();
    (steps, result, installed_with)
}

#[cfg(unix)]
const WRITE_MAKEFILE: &str = "printf 'all:\\n\\t@echo compiled\\ninstall:\\n\\t@echo \"$(CC)\" > installed-with\\n' > Makefile\n";

#[cfg(unix)]
#[test]
fn a_rejected_build_is_run_again_until_the_compiler_accepts_it() {
    let (steps, result, installed_with) = build_stand_in(&format!(
        r#"case "$CC" in
  *-std=gnu17*) ;;
  *) echo "asdl.h:9:15: error: cannot use keyword 'false' as enumeration constant" >&2; exit 1 ;;
esac
{WRITE_MAKEFILE}"#
    ));

    result.expect("build");
    assert!(
        steps
            .iter()
            .any(|step| step.starts_with("compatibility:") && step.ends_with("-std=gnu17")),
        "{steps:?}"
    );
    assert!(installed_with.contains("-std=gnu17"), "{installed_with}");
}

/// CPython 3.1: the second failure does not say what is wrong, because `configure` got it wrong.
#[cfg(unix)]
#[test]
fn a_rejected_release_that_then_fails_without_saying_why_gets_every_fix() {
    let (_, result, installed_with) = build_stand_in(&format!(
        r#"case "$CC" in
  *-Wno-error=implicit-int*) ;;
  *-std=gnu17*) echo "_iomodule.h:105:3: error: #error off_t does not match" >&2; exit 1 ;;
  *) echo "a.c:1:2: error: implicit declaration [-Wimplicit-function-declaration]" >&2; exit 1 ;;
esac
{WRITE_MAKEFILE}"#
    ));

    result.expect("build");
    assert!(
        installed_with.contains("-Wno-error=implicit-int"),
        "{installed_with}"
    );
}

/// CPython 3.5 with GCC 15: `make` succeeds and the interpreter crashes in `make install`.
#[cfg(unix)]
#[test]
fn a_crash_while_installing_is_retried_too() {
    let (_, result, installed_with) = build_stand_in(
        r#"printf 'all:\n\t@echo compiled\ninstall:\n\t@case "$(CC)" in *-fwrapv*) echo "$(CC)" > installed-with;; *) echo "Segmentation fault"; exit 139;; esac\n' > Makefile
"#,
    );

    result.expect("build");
    assert!(installed_with.contains("-fwrapv"), "{installed_with}");
}

/// CPython 3.5 with GCC 15: everything builds, and the interpreter crashes when it is used.
#[cfg(unix)]
#[test]
fn a_build_whose_interpreter_crashes_is_run_again() {
    // `build_stand_in` installs into `versions`, next to the build folder.
    let (steps, result, installed_with) = build_stand_in(
        r#"cat > Makefile <<'MAKE'
all:
	@echo compiled
install:
	@mkdir -p ../versions/bin
	@case "$(CC)" in *-fwrapv*) printf '#!/bin/sh\nexit 0\n';; *) printf '#!/bin/sh\nkill -SEGV $$$$\n';; esac > ../versions/bin/python3
	@chmod +x ../versions/bin/python3
	@echo "$(CC)" > installed-with
MAKE
"#,
    );

    result.expect("build");
    assert!(
        steps.iter().any(|step| step.starts_with("compatibility:")),
        "{steps:?}"
    );
    assert!(installed_with.contains("-fwrapv"), "{installed_with}");
}

/// CPython 3.5.2 with GCC 15: `import pip` works and `python -m pip` crashes.
#[cfg(unix)]
#[test]
fn a_crash_that_only_running_pip_shows_is_retried_too() {
    let (_, result, installed_with) = build_stand_in(
        r#"cat > Makefile <<'MAKE'
all:
	@echo compiled
install:
	@mkdir -p ../versions/bin
	@case "$(CC)" in *-fwrapv*) printf '#!/bin/sh\nexit 0\n';; *) printf '#!/bin/sh\n[ "$$1" = -m ] && kill -SEGV $$$$\nexit 0\n';; esac > ../versions/bin/python3
	@chmod +x ../versions/bin/python3
	@echo "$(CC)" > installed-with
MAKE
"#,
    );

    result.expect("build");
    assert!(installed_with.contains("-fwrapv"), "{installed_with}");
}

#[cfg(unix)]
#[test]
fn a_failure_the_compiler_did_not_cause_is_not_retried() {
    let (steps, result, _) = build_stand_in("echo 'error: no space left on device' >&2; exit 1\n");

    let error = result.expect_err("fails");
    assert!(error.contains("no space left"), "{error}");
    assert!(
        !steps.iter().any(|step| step.starts_with("compatibility:")),
        "{steps:?}"
    );
}

/// CPython 3.4 where the system's OpenSSL is 3 or 4: `make` succeeds without `ssl`. The library
/// Enchi would build is already there, so nothing is downloaded.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_build_without_ssl_is_run_again_with_enchis_own_openssl() {
    use std::fs;

    let (steps, result, built_with) = build_stand_in_with(
        r#"cat > Makefile <<'MAKE'
all:
	@case "$$LDFLAGS" in */libraries/openssl-1.0.2/lib*) echo compiled;; *) printf 'Failed to build these modules:\n_ssl\n';; esac
install:
	@echo "$$CPPFLAGS|$$LDFLAGS" > installed-with
MAKE
"#,
        |source, root| {
            fs::create_dir_all(source.join("Modules")).expect("modules");
            fs::write(source.join("Modules/_ssl.c"), "#include <openssl/ssl.h>\n").expect("ssl");
            let library = root.join("libraries/openssl-1.0.2");
            fs::create_dir_all(library.join("lib")).expect("lib");
            fs::write(library.join(".enchi-library"), "1.0.2u\n").expect("version");
        },
    );

    result.expect("build");
    assert!(
        steps
            .iter()
            .any(|step| step.starts_with("openssl:") && step.ends_with("1.0.2u")),
        "{steps:?}"
    );
    assert!(
        steps
            .iter()
            .any(|step| step.starts_with("warning:") && step.contains("since 2019")),
        "{steps:?}"
    );
    // macOS libraries name their own path, and `-rpath` breaks old releases' `configure` there.
    assert_eq!(
        built_with.contains("-rpath,"),
        !cfg!(target_os = "macos"),
        "{built_with}"
    );
    assert!(
        built_with.contains("/libraries/openssl-1.0.2/include"),
        "{built_with}"
    );
}
