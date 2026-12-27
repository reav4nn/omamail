use rustls::crypto::CryptoProvider;
use rustls::crypto::aws_lc_rs::{cipher_suite, default_provider};
use rustls::ClientConfig;
use rustls::version::{TLS12, TLS13};
use rustls_platform_verifier::Verifier;
use std::sync::Arc;

/// Post-quantum-first provider restricted to 256-bit AEAD suites for mail
/// connections (IMAP/SMTP). The TLS 1.2 ones, all with forward secrecy, are
/// only for the accounts whose servers know nothing newer.
pub fn mail_provider() -> CryptoProvider {
    let mut provider = default_provider();
    provider.cipher_suites = vec![
        cipher_suite::TLS13_AES_256_GCM_SHA384,
        cipher_suite::TLS13_CHACHA20_POLY1305_SHA256,
        cipher_suite::TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384,
        cipher_suite::TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256,
        cipher_suite::TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384,
        cipher_suite::TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256,
    ];
    provider
}

/// Installs [`mail_provider`] as the process-wide `rustls` default so libraries
/// without explicit provider wiring (e.g. `lettre`) inherit it.
pub fn install_default_provider() {
    let _ = CryptoProvider::install_default(mail_provider());
}

/// Whether a connection failed because the server does not know TLS 1.3. Most
/// say so; some just answer with what they know.
pub fn is_too_old(error: &str) -> bool {
    ["ProtocolVersion", "HandshakeFailure", "ServerTlsVersionIsDisabledByOurConfig"].iter().any(|e| error.contains(e))
}

/// Builds a `rustls` client configuration using the OS trust store and
/// [`mail_provider`]: TLS 1.3 only, or 1.2 as well with `tls12`.
pub fn mail_client_config(tls12: bool) -> Result<Arc<ClientConfig>, rustls::Error> {
    const NEWEST: &[&rustls::SupportedProtocolVersion] = &[&TLS13];
    const BOTH: &[&rustls::SupportedProtocolVersion] = &[&TLS13, &TLS12];
    let mut provider = mail_provider();
    if !tls12 {
        provider.cipher_suites.retain(|suite| suite.tls13().is_some());
    }
    let provider = Arc::new(provider);
    let verifier = Arc::new(Verifier::new(Arc::clone(&provider))?);
    let config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(if tls12 { BOTH } else { NEWEST })?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// Returns the default `aws-lc-rs` provider for remote image fetches: TLS 1.2+
/// AEAD only, prioritizing `X25519MLKEM768` and 256-bit suites.
pub fn image_provider() -> Arc<CryptoProvider> {
    Arc::new(default_provider())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::{CipherSuite, NamedGroup};

    #[test]
    fn mail_provider_prefers_pqc_and_256bit_only() {
        let provider = mail_provider();
        assert_eq!(provider.kx_groups[0].name(), NamedGroup::X25519MLKEM768);
        let suites: Vec<CipherSuite> = provider.cipher_suites.iter().map(|s| s.suite()).collect();
        assert_eq!(
            suites,
            vec![
                CipherSuite::TLS13_AES_256_GCM_SHA384,
                CipherSuite::TLS13_CHACHA20_POLY1305_SHA256,
                CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384,
                CipherSuite::TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256,
                CipherSuite::TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384,
                CipherSuite::TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256,
            ]
        );
    }

    #[test]
    fn image_provider_prefers_pqc_and_aead_only() {
        let provider = image_provider();
        assert_eq!(provider.kx_groups[0].name(), NamedGroup::X25519MLKEM768);
        assert_eq!(
            provider.cipher_suites[0].suite(),
            CipherSuite::TLS13_AES_256_GCM_SHA384
        );
        assert!(provider.cipher_suites.iter().all(|s| matches!(
            s.suite(),
            CipherSuite::TLS13_AES_256_GCM_SHA384
                | CipherSuite::TLS13_AES_128_GCM_SHA256
                | CipherSuite::TLS13_CHACHA20_POLY1305_SHA256
                | CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384
                | CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256
                | CipherSuite::TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256
                | CipherSuite::TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384
                | CipherSuite::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256
                | CipherSuite::TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256
        )));
    }

    #[test]
    fn mail_client_config_builds() {
        let suites = |tls12| mail_client_config(tls12).unwrap().crypto_provider().cipher_suites.len();
        assert_eq!((suites(false), suites(true)), (2, 6));
    }

    #[test]
    fn a_server_without_tls13_is_recognised() {
        use rustls::{AlertDescription, Error, PeerIncompatible};
        for error in [Error::AlertReceived(AlertDescription::ProtocolVersion), Error::AlertReceived(AlertDescription::HandshakeFailure),
            Error::PeerIncompatible(PeerIncompatible::ServerTlsVersionIsDisabledByOurConfig)] {
            assert!(is_too_old(&error.to_string()), "{error}");
        }
        assert!(!is_too_old(&Error::AlertReceived(AlertDescription::UnknownCA).to_string()));
    }
}
