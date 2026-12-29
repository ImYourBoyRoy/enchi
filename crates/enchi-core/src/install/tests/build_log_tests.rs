// ./crates/enchi-core/src/install/tests/build_log_tests.rs
//! What a failed source build reports.

use super::super::build_log::{failed_modules, failure_excerpt, ssl_module_problem};

/// From a CPython 3.14.10 build against OpenSSL 4.0.3, shortened.
const MAKE_STDOUT: &str = "\
gcc -c -Werror=implicit-function-declaration -o Modules/_ssl.o ../Modules/_ssl.c
Following modules built successfully but were removed because they could not be imported:
_ssl
Could not build the ssl module!
Python requires a OpenSSL 1.1.1 or newer
";
const MAKE_STDERR: &str = "\
../Modules/_ssl.c:1195:15: warning: assignment discards \u{2018}const\u{2019} qualifier
[ERROR] _ssl failed to import: /build/_ssl.cpython-314.so: undefined symbol: TLSv1_method
";

#[test]
fn a_module_that_does_not_import_is_reported_with_its_reason() {
    let reason = ssl_module_problem(MAKE_STDOUT.as_bytes(), MAKE_STDERR.as_bytes()).unwrap();
    assert!(
        reason.ends_with("undefined symbol: TLSv1_method"),
        "{reason}"
    );
}

#[test]
fn a_module_that_was_never_configured_is_reported_too() {
    let reason = ssl_module_problem(b"Could not build the ssl module!\n", b"").unwrap();
    assert_eq!(reason, "its `ssl` module was not built");
    assert_eq!(ssl_module_problem(b"Checked 114 modules\n", b""), None);
}

#[test]
fn the_excerpt_keeps_the_lines_that_name_the_problem() {
    let stdout = "installing a.py\n".repeat(500);
    let stderr = "install: cannot stat 'Modules/_ssl.so': No such file or directory\n\
                  make: *** [Makefile:2572: sharedinstall] Error 1\n";
    assert_eq!(
        failure_excerpt(stdout.as_bytes(), stderr.as_bytes()),
        [
            "install: cannot stat 'Modules/_ssl.so': No such file or directory",
            "make: *** [Makefile:2572: sharedinstall] Error 1",
        ]
    );
}

#[test]
fn without_a_known_marker_the_end_of_the_output_is_shown() {
    let stdout: String = (1..=20).map(|line| format!("line {line}\n")).collect();
    let excerpt = failure_excerpt(stdout.as_bytes(), b"");
    assert_eq!(excerpt.len(), 8);
    assert_eq!(excerpt[0], "line 13");
    assert_eq!(excerpt[7], "line 20");
}

#[test]
fn long_lines_and_curly_quotes_are_cut_between_characters() {
    let line = format!("error: {}end", "\u{2018}".repeat(400));
    let excerpt = failure_excerpt(b"", line.as_bytes());
    assert!(excerpt[0].starts_with("..."));
    assert!(excerpt[0].ends_with("end"));
}

#[test]
fn releases_up_to_3_9_report_a_missing_ssl_module_in_a_list() {
    let failed = b"\nFailed to build these modules:\n_hashlib      _ssl\n\nrunning build_scripts\n";
    assert!(ssl_module_problem(failed, b"").is_some());

    let not_found = b"Python build finished, but the necessary bits to build these modules were not found:\n_bsddb  dl  _ssl\nTo find the necessary bits, look in setup.py\n";
    assert!(ssl_module_problem(not_found, b"").is_some());

    let other =
        b"Failed to build these modules:\n_curses  _curses_panel\n\nrunning build_scripts _ssl\n";
    assert_eq!(ssl_module_problem(other, b""), None);
}

#[test]
fn modules_that_did_not_build_are_named_but_skipped_ones_are_not() {
    let output = b"necessary bits to build these optional modules were not found:\n_dbm  nis\n\nFailed to build these modules:\n_curses      _ctypes\nreadline\n\nrunning build_scripts\n";
    assert_eq!(
        failed_modules(output, b""),
        ["_ctypes", "_curses", "readline"]
    );
}
