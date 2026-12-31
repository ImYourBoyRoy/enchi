// ./crates/enchi-core/src/install/source_patches.rs
//! Changes made to an extracted CPython source tree before it is configured.

use std::fs;
use std::io;
use std::path::Path;

/// Present in `Modules/_ssl.c` of releases that already build with OpenSSL 4.
const UPSTREAM_OPENSSL4_CHECK: &str = "OPENSSL_VERSION_NUMBER >= 0x40000000L";
/// The first declaration of the removed methods, in every release since 3.10.
const SSL_METHODS_START: &str = "#ifndef OPENSSL_NO_SSL3_METHOD\n";
const OPENSSL4_DEFINES: &str = "\
/* Added by Enchi: OpenSSL 4 removed SSLv3 and the version-specific TLS methods.
   The same change as CPython's own fix, python/cpython#163379. */
#if OPENSSL_VERSION_NUMBER >= 0x40000000L
#  ifndef OPENSSL_NO_SSL3
#    define OPENSSL_NO_SSL3
#  endif
#  ifndef OPENSSL_NO_SSL3_METHOD
#    define OPENSSL_NO_SSL3_METHOD
#  endif
#  ifndef OPENSSL_NO_TLS1_METHOD
#    define OPENSSL_NO_TLS1_METHOD
#  endif
#  ifndef OPENSSL_NO_TLS1_1_METHOD
#    define OPENSSL_NO_TLS1_1_METHOD
#  endif
#  ifndef OPENSSL_NO_TLS1_2_METHOD
#    define OPENSSL_NO_TLS1_2_METHOD
#  endif
#endif

";

/// Fields OpenSSL 4 made private, and the accessors CPython itself moved to (3.13.10, 3.14.1).
/// The accessors exist in every OpenSSL that CPython 3.10 and later supports.
const ASN1_ACCESSORS: &[(&str, &str)] = &[
    ("name->d.ip->length", "ASN1_STRING_length(name->d.ip)"),
    (
        "unsigned char *p = name->d.ip->data;",
        "const unsigned char *p = ASN1_STRING_get0_data(name->d.ip);",
    ),
    (
        "(char *)uri->data",
        "(const char *)ASN1_STRING_get0_data(uri)",
    ),
    ("uri->length", "ASN1_STRING_length(uri)"),
];

/// The accessor the replacements above use is new in OpenSSL 1.1, and releases back to 2.7 can be
/// built with 1.0.
const ASN1_GET0_DATA_FOR_1_0: &str = "\
/* Added by Enchi: OpenSSL 1.0 only has the older name of this accessor. */
#if OPENSSL_VERSION_NUMBER < 0x10100000L
#  define ASN1_STRING_get0_data(x) ((const unsigned char *)ASN1_STRING_data(x))
#endif
";

/// Puts the OpenSSL 1.0 spelling after the last header every release includes unconditionally.
fn define_get0_data_for_1_0(source: &mut String) {
    let Some(header) = source.find("openssl/rand.h") else {
        return;
    };
    let Some(end) = source[header..].find('\n') else {
        return;
    };
    source.insert_str(header + end + 1, ASN1_GET0_DATA_FOR_1_0);
}

/// Makes `Modules/_ssl.c` of older releases work with OpenSSL 4, where they either do not
/// compile, or compile and then fail to import with `undefined symbol: TLSv1_method`.
/// Older OpenSSL versions are unaffected: the compiler decides what applies, whichever OpenSSL
/// `configure` picked. Returns whether the file changed.
pub(super) fn patch_ssl_for_openssl4(source_dir: &Path) -> io::Result<bool> {
    let path = source_dir.join("Modules/_ssl.c");
    let source = match fs::read_to_string(&path) {
        Ok(source) => source,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };

    let mut patched = source.clone();
    for (field, accessor) in ASN1_ACCESSORS {
        patched = patched.replace(field, accessor);
    }
    if !patched.contains(UPSTREAM_OPENSSL4_CHECK)
        && let Some(at) = patched.find(SSL_METHODS_START)
    {
        patched.insert_str(at, OPENSSL4_DEFINES);
    }

    if patched == source {
        return Ok(false);
    }
    if patched.contains("ASN1_STRING_get0_data(") {
        define_get0_data_for_1_0(&mut patched);
    }
    fs::write(&path, patched)?;
    Ok(true)
}

/// C23 added `sinpi` to `math.h`, which older releases use as the name of their own function, so
/// their `math` module no longer compiles. CPython renamed it to `m_sinpi`. Returns whether the
/// file changed.
pub(super) fn patch_math_sinpi(source_dir: &Path) -> io::Result<bool> {
    let path = source_dir.join("Modules/mathmodule.c");
    let source = match fs::read_to_string(&path) {
        Ok(source) => source,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if !source.contains("static double\nsinpi(") {
        return Ok(false);
    }
    fs::write(&path, source.replace("sinpi(", "m_sinpi("))?;
    Ok(true)
}
