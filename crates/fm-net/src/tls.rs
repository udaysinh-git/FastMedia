//! Certificates of servers at home. What the system trusts is fine. For any other one the user
//! compares the fingerprint, and from then on only that very certificate is good.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::thread;
use std::time::Duration;

use fm_core::{Cancel, Challenge, VfsError, VfsErrorKind};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{
    CryptoProvider, aws_lc_rs, verify_tls12_signature, verify_tls13_signature,
    verify_tls13_signature_with_raw_key,
};
use rustls::pki_types::{CertificateDer, ServerName, SubjectPublicKeyInfoDer, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, Error, SignatureScheme};
use sha2::{Digest, Sha256};

use crate::access::Access;
use crate::x509;

/// While another thread waits for the answer of the user.
const LOOK_AGAIN: Duration = Duration::from_millis(20);

/// Which certificate of one server is good.
#[derive(Debug)]
pub(crate) struct Trusted {
    host: String,
    port: u16,
    approved: Mutex<Option<String>>,
    /// About the last certificate that was not good.
    question: Mutex<Option<VfsErrorKind>>,
    /// Only one thread asks the user.
    asking: Mutex<()>,
    refused: AtomicBool,
    /// Missing on a system without any authorities.
    system: Option<Arc<dyn ServerCertVerifier>>,
    provider: Arc<CryptoProvider>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// As browsers and `openssl x509 -fingerprint -sha256` show it.
fn fingerprint(certificate: &[u8]) -> String {
    let hash = Sha256::digest(certificate);
    let bytes: Vec<String> = hash.iter().map(|byte| format!("{byte:02X}")).collect();
    bytes.join(":")
}

impl Trusted {
    /// Can wait for the key store of the system.
    pub fn new(host: &str, port: u16, approved: Option<String>) -> Arc<Self> {
        let provider = Arc::new(aws_lc_rs::default_provider());
        let system = rustls_platform_verifier::Verifier::new(Arc::clone(&provider));
        let system = system.inspect_err(|error| {
            tracing::warn!(%error, "this system knows no certificate authorities");
        });
        Arc::new(Self {
            host: host.to_owned(),
            port,
            approved: Mutex::new(approved),
            question: Mutex::default(),
            asking: Mutex::default(),
            refused: AtomicBool::new(false),
            system: system.ok().map(|system| Arc::new(system) as _),
            provider,
        })
    }

    pub fn config(self: &Arc<Self>) -> Result<ClientConfig, Error> {
        self.config_with(rustls::DEFAULT_VERSIONS)
    }

    pub fn config_with(
        self: &Arc<Self>,
        versions: &[&'static rustls::SupportedProtocolVersion],
    ) -> Result<ClientConfig, Error> {
        let config = ClientConfig::builder_with_provider(Arc::clone(&self.provider))
            .with_protocol_versions(versions)?
            .dangerous()
            .with_custom_certificate_verifier(Arc::clone(self) as Arc<dyn ServerCertVerifier>)
            .with_no_client_auth();
        Ok(config)
    }

    /// Why the last handshake was given up, if a certificate was the reason.
    pub fn question(&self) -> Option<VfsErrorKind> {
        lock(&self.question).clone()
    }

    /// Runs `work`, and once more when the user approves the certificate in between.
    pub fn with<T>(
        &self,
        access: &Access,
        cancel: &Cancel,
        work: impl Fn() -> Result<T, VfsError>,
    ) -> Result<T, VfsError> {
        match work() {
            Err(VfsError {
                kind: VfsErrorKind::TrustNeeded(challenge) | VfsErrorKind::TrustChanged(challenge),
                ..
            }) if self.approves(access, cancel, &challenge) => work(),
            result => result,
        }
    }

    fn approves(&self, access: &Access, cancel: &Cancel, challenge: &Challenge) -> bool {
        let _asking = loop {
            match self.asking.try_lock() {
                Ok(guard) => break guard,
                Err(TryLockError::Poisoned(guard)) => break guard.into_inner(),
                Err(TryLockError::WouldBlock) if cancel.is_cancelled() => return false,
                Err(TryLockError::WouldBlock) => thread::sleep(LOOK_AGAIN),
            }
        };
        // Another thread may have asked about it already.
        if lock(&self.approved).as_ref() == Some(&challenge.fingerprint) {
            return true;
        }
        if self.refused.load(Ordering::Relaxed) || cancel.is_cancelled() {
            return false;
        }
        let answer = access.approve(challenge);
        if answer {
            *lock(&self.approved) = Some(challenge.fingerprint.clone());
        } else {
            self.refused.store(true, Ordering::Relaxed);
        }
        answer
    }
}

impl ServerCertVerifier for Trusted {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        others: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let fingerprint = fingerprint(certificate);
        let previous = lock(&self.approved).clone();
        if previous.as_ref() == Some(&fingerprint) {
            return Ok(ServerCertVerified::assertion());
        }
        // After an approval the system has no say, or somebody with a certificate for this name
        // could stand in for the server unseen.
        if previous.is_none()
            && let Some(system) = &self.system
        {
            match system.verify_server_cert(certificate, others, name, ocsp, now) {
                Ok(good) => return Ok(good),
                Err(error) => tracing::debug!(%error, "the system does not trust a certificate"),
            }
        }
        let now = i64::try_from(now.as_secs()).unwrap_or(i64::MAX);
        let changed = previous.is_some();
        let challenge = Box::new(Challenge {
            host: self.host.clone(),
            port: self.port,
            algorithm: "X.509".to_owned(),
            fingerprint,
            previous,
            certificate: Some(x509::describe(certificate, now)),
        });
        *lock(&self.question) = Some(if changed {
            VfsErrorKind::TrustChanged(challenge)
        } else {
            VfsErrorKind::TrustNeeded(challenge)
        });
        Err(CertificateError::ApplicationVerificationFailure.into())
    }

    /// The server has to prove that it has the key of the certificate, whoever approved that.
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls12_signature(message, certificate, signature, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        let result = verify_tls13_signature(message, certificate, signature, algorithms);
        // rustls does not read certificates of version 1, which old guides for `openssl` make.
        // Their key is as good as any.
        if result.is_err()
            && let Some(key) = x509::public_key(certificate)
        {
            let key = SubjectPublicKeyInfoDer::from(key);
            return verify_tls13_signature_with_raw_key(message, &key, signature, algorithms);
        }
        result
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        let algorithms = &self.provider.signature_verification_algorithms;
        algorithms.supported_schemes()
    }
}
