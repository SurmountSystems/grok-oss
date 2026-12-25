// The bare builder panics when ring and aws-lc-rs are both compiled in.
#[test]
fn ensure_is_idempotent_and_bare_client_config_builder_does_not_panic() {
    xai_grok_extra_ca::ensure_default_crypto_provider();
    xai_grok_extra_ca::ensure_default_crypto_provider();
    let provider = rustls::crypto::CryptoProvider::get_default()
        .cloned()
        .expect("ensure installed a process default");
    let _ = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("safe protocol versions")
        .with_root_certificates(rustls::RootCertStore::empty())
        .with_no_client_auth();
}

#[test]
fn rustls_client_config_builds_and_is_shared() {
    let a = xai_grok_extra_ca::rustls_client_config();
    let b = xai_grok_extra_ca::rustls_client_config();
    assert!(std::sync::Arc::ptr_eq(&a, &b));
}

#[test]
fn rustls_client_config_uses_the_process_default_provider() {
    let config = xai_grok_extra_ca::rustls_client_config();
    let default =
        rustls::crypto::CryptoProvider::get_default().expect("ensure installed a default");
    assert!(std::sync::Arc::ptr_eq(config.crypto_provider(), default));
}
