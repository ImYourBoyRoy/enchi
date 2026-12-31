// ./crates/enchi-core/src/install/tests/source_patch_tests.rs
//! The changes made to CPython sources before a build.

use std::fs;

use tempfile::TempDir;

use super::super::source_patches::{patch_math_sinpi, patch_ssl_for_openssl4};

const OLD_SSL_C: &str = "\
/* OpenSSL API 1.1.0+ does not include version methods */
#ifndef OPENSSL_NO_SSL3_METHOD
extern const SSL_METHOD *SSLv3_method(void);
#endif
";

fn source_tree(ssl_c: &str) -> TempDir {
    let temp = TempDir::new().unwrap();
    fs::create_dir_all(temp.path().join("Modules")).unwrap();
    fs::write(temp.path().join("Modules/_ssl.c"), ssl_c).unwrap();
    temp
}

fn ssl_c(temp: &TempDir) -> String {
    fs::read_to_string(temp.path().join("Modules/_ssl.c")).unwrap()
}

#[test]
fn removed_methods_are_switched_off_before_they_are_declared() {
    let temp = source_tree(OLD_SSL_C);
    assert!(patch_ssl_for_openssl4(temp.path()).unwrap());

    let patched = ssl_c(&temp);
    let guard = patched
        .find("#if OPENSSL_VERSION_NUMBER >= 0x40000000L")
        .unwrap();
    let declaration = patched.find("extern const SSL_METHOD").unwrap();
    assert!(guard < declaration);
    for name in [
        "SSL3",
        "SSL3_METHOD",
        "TLS1_METHOD",
        "TLS1_1_METHOD",
        "TLS1_2_METHOD",
    ] {
        assert!(patched.contains(&format!("#    define OPENSSL_NO_{name}\n")));
    }

    // A second run leaves it alone.
    assert!(!patch_ssl_for_openssl4(temp.path()).unwrap());
    assert_eq!(ssl_c(&temp), patched);
}

#[test]
fn releases_with_their_own_fix_and_unknown_sources_stay_untouched() {
    let fixed = format!("#if (OPENSSL_VERSION_NUMBER >= 0x40000000L)\n#endif\n{OLD_SSL_C}");
    for source in [fixed.as_str(), "int main(void) { return 0; }\n"] {
        let temp = source_tree(source);
        assert!(!patch_ssl_for_openssl4(temp.path()).unwrap());
        assert_eq!(ssl_c(&temp), source);
    }
    assert!(!patch_ssl_for_openssl4(TempDir::new().unwrap().path()).unwrap());
}

#[test]
fn fields_that_became_private_are_read_through_accessors() {
    let direct = "\
                if (name->d.ip->length == 4) {
                    unsigned char *p = name->d.ip->data;
        ostr = PyUnicode_FromStringAndSize((char *)uri->data,
                                           uri->length);
";
    let temp = source_tree(direct);
    assert!(patch_ssl_for_openssl4(temp.path()).unwrap());
    assert_eq!(
        ssl_c(&temp),
        "\
                if (ASN1_STRING_length(name->d.ip) == 4) {
                    const unsigned char *p = ASN1_STRING_get0_data(name->d.ip);
        ostr = PyUnicode_FromStringAndSize((const char *)ASN1_STRING_get0_data(uri),
                                           ASN1_STRING_length(uri));
"
    );
}

#[test]
fn an_old_math_module_stops_clashing_with_the_c_library_over_sinpi() {
    let temp = TempDir::new().unwrap();
    fs::create_dir_all(temp.path().join("Modules")).unwrap();
    let path = temp.path().join("Modules/mathmodule.c");
    fs::write(
        &path,
        "static double\nsinpi(double x)\n{\n}\nstatic double f(double x) { return sinpi(x); }\n",
    )
    .unwrap();

    assert!(patch_math_sinpi(temp.path()).unwrap());
    let patched = fs::read_to_string(&path).unwrap();
    assert!(patched.contains("static double\nm_sinpi(double x)"));
    assert!(patched.contains("return m_sinpi(x);"));

    // Releases that already renamed it, and a second run, are left alone.
    assert!(!patch_math_sinpi(temp.path()).unwrap());
    assert_eq!(fs::read_to_string(&path).unwrap(), patched);
}

/// CPython 3.4 and 3.5.2 build against OpenSSL 1.0, which has no `ASN1_STRING_get0_data`.
#[test]
fn the_new_accessor_keeps_working_with_openssl_1_0() {
    let temp = TempDir::new().unwrap();
    let modules = temp.path().join("Modules");
    std::fs::create_dir_all(&modules).unwrap();
    let path = modules.join("_ssl.c");
    std::fs::write(
        &path,
        "#include \"openssl/err.h\"\n#include \"openssl/rand.h\"\n\nuse((char *)uri->data, uri->length);\n",
    )
    .unwrap();

    assert!(patch_ssl_for_openssl4(temp.path()).unwrap());

    let patched = std::fs::read_to_string(&path).unwrap();
    let define = patched
        .find("#  define ASN1_STRING_get0_data(x)")
        .expect("define");
    assert!(
        patched.find("openssl/rand.h").unwrap() < define,
        "{patched}"
    );
    assert!(define < patched.find("use(").unwrap(), "{patched}");
}
