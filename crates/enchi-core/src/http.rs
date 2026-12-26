// ./crates/enchi-core/src/http.rs
//! Shared blocking HTTP client construction for Enchi.
//!
//! Purpose: centralize reqwest client setup so install, metadata, and self-update
//! flows use one TLS configuration policy.
//! How to use: call `build_blocking_client()` anywhere a blocking reqwest client
//! is needed.
//! Inputs: none; the helper derives the user agent from Cargo package metadata.
//! Outputs/side effects: returns a ready-to-build blocking HTTP client using
//! reqwest's rustls configuration.
//! Notes: desktop systems verify certificates with the platform verifier. On Android that
//! verifier needs a Java VM, which a terminal program does not have: it panics on the first
//! HTTPS request. Android builds therefore trust an explicit root list (see `roots`), and so does a
//! Linux system without any CA certificates (a fresh container), where the verifier cannot start.

use reqwest::blocking::{Client, ClientBuilder};
use reqwest::redirect::Policy;

pub(crate) fn build_blocking_client() -> Result<Client, reqwest::Error> {
    blocking_client_builder().build()
}

pub(crate) fn blocking_client_builder() -> ClientBuilder {
    // Unit tests use mockito on loopback HTTP. Production clients refuse http://.
    let builder = Client::builder()
        .user_agent(user_agent())
        .https_only(!cfg!(test))
        .redirect(Policy::limited(10));
    #[cfg(target_os = "android")]
    let builder = builder.tls_certs_only(roots::load().iter().cloned());
    #[cfg(target_os = "linux")]
    let builder = match roots::when_system_has_none() {
        Some(roots) => builder.tls_certs_only(roots.iter().cloned()),
        None => builder,
    };
    builder
}

fn user_agent() -> String {
    format!("{}/{}", crate::brand::CLI, env!("CARGO_PKG_VERSION"))
}

/// Root certificates for systems whose own cannot be used.
#[cfg(any(target_os = "android", target_os = "linux", test))]
mod roots {
    #[cfg(any(target_os = "android", test))]
    use std::path::{Path, PathBuf};

    use reqwest::Certificate;
    use reqwest::blocking::Client;

    /// The built-in roots, only if the system has no certificates at all. Any it does have,
    /// including a company's own, stay in charge.
    #[cfg(target_os = "linux")]
    pub(super) fn when_system_has_none() -> Option<&'static [Certificate]> {
        static ROOTS: std::sync::OnceLock<Option<Vec<Certificate>>> = std::sync::OnceLock::new();
        ROOTS
            .get_or_init(|| Client::builder().build().is_err().then(bundled))
            .as_deref()
    }

    /// Termux has no JVM to ask for the phone's certificates.
    #[cfg(target_os = "android")]
    pub(super) fn load() -> &'static [Certificate] {
        static ROOTS: std::sync::OnceLock<Vec<Certificate>> = std::sync::OnceLock::new();
        ROOTS.get_or_init(|| {
            select(&candidates(
                std::env::var_os("SSL_CERT_FILE").map(PathBuf::from),
                crate::preflight::resolve_termux_prefix(),
            ))
        })
    }

    #[cfg(any(target_os = "android", test))]
    /// PEM bundles in order of preference: an explicit `SSL_CERT_FILE`, then the one Termux's
    /// `ca-certificates` package keeps current.
    pub(super) fn candidates(explicit: Option<PathBuf>, prefix: Option<PathBuf>) -> Vec<PathBuf> {
        explicit
            .into_iter()
            .chain(prefix.map(|prefix| prefix.join("etc/tls/cert.pem")))
            .collect()
    }

    #[cfg(any(target_os = "android", test))]
    /// The first usable bundle, or the Mozilla roots compiled into the binary.
    pub(super) fn select(bundles: &[PathBuf]) -> Vec<Certificate> {
        bundles
            .iter()
            .find_map(|path| read_bundle(path))
            .unwrap_or_else(bundled)
    }

    #[cfg(any(target_os = "android", test))]
    fn read_bundle(path: &Path) -> Option<Vec<Certificate>> {
        let certificates = Certificate::from_pem_bundle(&std::fs::read(path).ok()?).ok()?;
        (!certificates.is_empty() && usable(&certificates)).then_some(certificates)
    }

    #[cfg(any(target_os = "android", test))]
    /// rustls rejects a whole root list when one entry is malformed, so check before trusting it.
    fn usable(certificates: &[Certificate]) -> bool {
        Client::builder()
            .tls_certs_only(certificates.iter().cloned())
            .build()
            .is_ok()
    }

    fn bundled() -> Vec<Certificate> {
        webpki_root_certs::TLS_SERVER_ROOT_CERTS
            .iter()
            .filter_map(|der| Certificate::from_der(der).ok())
            .collect()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn explicit_bundle_comes_before_the_termux_one() {
            assert_eq!(
                candidates(Some("/a.pem".into()), Some("/usr".into())),
                [
                    PathBuf::from("/a.pem"),
                    PathBuf::from("/usr").join("etc/tls/cert.pem")
                ]
            );
            assert!(candidates(None, None).is_empty());
        }

        #[test]
        fn missing_or_broken_bundles_fall_back_to_the_built_in_roots() {
            let dir = tempfile::tempdir().unwrap();
            let broken = dir.path().join("cert.pem");
            std::fs::write(
                &broken,
                "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
            )
            .unwrap();
            let roots = select(&[dir.path().join("absent.pem"), broken]);
            assert!(roots.len() > 50, "{}", roots.len());
            assert!(usable(&roots));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::build_blocking_client;

    #[test]
    fn blocking_client_builds() {
        build_blocking_client().expect("blocking client");
    }
}
