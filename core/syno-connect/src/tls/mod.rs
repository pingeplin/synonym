mod verifier;

use std::sync::Arc;
use std::time::Duration;

use rustls::client::danger::ServerCertVerifier;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::CertificateDer;

use crate::model::TlsPolicy;
use crate::relay::RelayEndpoint;
pub(crate) use verifier::CertObserver;
use verifier::PolicyVerifier;

pub(crate) struct TlsSetup {
    pub config: rustls::ClientConfig,
    pub observer: CertObserver,
}

pub(crate) fn client_config(policy: &TlsPolicy, extra_roots: &[Vec<u8>]) -> TlsSetup {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let system = policy
        .uses_system_roots()
        .then(|| system_verifier(extra_roots, provider.clone()));
    let observer = CertObserver::default();
    let verifier = PolicyVerifier::new(system, policy.pins().to_vec(), provider.clone(), observer.clone());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("aws-lc-rs provider supports the default TLS versions")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    TlsSetup { config, observer }
}

fn system_verifier(extra_roots: &[Vec<u8>], provider: Arc<CryptoProvider>) -> Arc<dyn ServerCertVerifier> {
    let roots = extra_roots.iter().map(|der| CertificateDer::from(der.clone()));
    let verifier = rustls_platform_verifier::Verifier::new_with_extra_roots(roots, provider.clone())
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, "ignoring extra roots that are not valid DER certificates");
            rustls_platform_verifier::Verifier::new(provider).expect("platform verifier without extra roots")
        });
    Arc::new(verifier)
}

/// Options for a `reqwest::Client`. `total` bounds the whole request; `read_idle`
/// bounds the time between two successful reads. Every client is HTTPS-only.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ClientOptions {
    pub total: Option<Duration>,
    pub read_idle: Option<Duration>,
    pub follow_redirects: bool,
}

/// With `relay`, every connection is a CONNECT tunnel through the HostApp's loopback relay;
/// TLS still runs here, inside the tunnel, with the URL host as server name.
pub(crate) fn observed_http_client(
    policy: &TlsPolicy,
    extra_roots: &[Vec<u8>],
    options: ClientOptions,
    relay: Option<&RelayEndpoint>,
) -> (reqwest::Client, CertObserver) {
    let TlsSetup { config, observer } = client_config(policy, extra_roots);
    let mut builder = reqwest::Client::builder().tls_backend_preconfigured(config).https_only(true);
    if let Some(relay) = relay {
        let proxy = reqwest::Proxy::all(relay.proxy_url())
            .expect("a loopback URL is a valid proxy")
            .custom_http_auth(relay.authorization());
        builder = builder.proxy(proxy);
    }
    if let Some(total) = options.total {
        builder = builder.timeout(total);
    }
    if let Some(read_idle) = options.read_idle {
        builder = builder.read_timeout(read_idle);
    }
    if !options.follow_redirects {
        builder = builder.redirect(reqwest::redirect::Policy::none());
    }
    let client = builder
        .build()
        .expect("reqwest accepts a ClientConfig from the rustls version it links");
    (client, observer)
}

pub(crate) fn http_client(
    policy: &TlsPolicy,
    extra_roots: &[Vec<u8>],
    options: ClientOptions,
    relay: Option<&RelayEndpoint>,
) -> reqwest::Client {
    observed_http_client(policy, extra_roots, options, relay).0
}
