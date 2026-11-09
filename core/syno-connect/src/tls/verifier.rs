use std::sync::{Arc, Mutex};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, DigitallySignedStruct, Error, SignatureScheme};
use sha2::{Digest, Sha256 as Sha256Hasher};

use crate::model::Sha256;

pub(crate) fn sha256(data: &[u8]) -> Sha256 {
    Sha256Hasher::digest(data).into()
}

#[derive(Debug, Clone)]
pub(crate) struct PresentedCertificates {
    pub chain: Vec<Vec<u8>>,
    pub accepted: bool,
}

/// Records the certificates the server presented during the last handshake.
#[derive(Debug, Clone, Default)]
pub(crate) struct CertObserver(Arc<Mutex<Option<PresentedCertificates>>>);

impl CertObserver {
    fn record(&self, end_entity: &CertificateDer<'_>, intermediates: &[CertificateDer<'_>], accepted: bool) {
        let chain = std::iter::once(end_entity)
            .chain(intermediates)
            .map(|c| c.as_ref().to_vec())
            .collect();
        *self.0.lock().expect("observer lock") = Some(PresentedCertificates { chain, accepted });
    }

    pub(crate) fn last(&self) -> Option<PresentedCertificates> {
        self.0.lock().expect("observer lock").clone()
    }

    pub(crate) fn rejected_leaf_sha256(&self) -> Option<Sha256> {
        self.last()
            .filter(|p| !p.accepted)
            .and_then(|p| p.chain.first().map(|leaf| sha256(leaf)))
    }
}

/// Applies a `TlsPolicy`: optional system trust (with hostname and validity checks),
/// then an optional match of SHA-256(leaf DER) against pinned values.
/// Only the leaf is compared, so a pinned certificate appended to a foreign chain is
/// rejected. Handshake signatures are always checked by the crypto provider against
/// the presented leaf, so a pinned public certificate without its key is rejected.
#[derive(Debug)]
pub(crate) struct PolicyVerifier {
    system: Option<Arc<dyn ServerCertVerifier>>,
    pins: Vec<Sha256>,
    provider: Arc<CryptoProvider>,
    observer: CertObserver,
}

impl PolicyVerifier {
    pub(crate) fn new(
        system: Option<Arc<dyn ServerCertVerifier>>,
        pins: Vec<Sha256>,
        provider: Arc<CryptoProvider>,
        observer: CertObserver,
    ) -> Self {
        Self { system, pins, provider, observer }
    }

    fn check(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<(), Error> {
        let system_error = match &self.system {
            Some(system) => match system.verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now) {
                Ok(_) => return Ok(()),
                Err(e) => Some(e),
            },
            None => None,
        };
        if self.pins.contains(&sha256(end_entity.as_ref())) {
            return Ok(());
        }
        Err(system_error
            .unwrap_or(Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure)))
    }
}

impl ServerCertVerifier for PolicyVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let result = self.check(end_entity, intermediates, server_name, ocsp_response, now);
        self.observer.record(end_entity, intermediates, result.is_ok());
        result.map(|()| ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}
