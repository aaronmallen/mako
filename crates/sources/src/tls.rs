use std::sync::{Arc, Mutex};

use rustls::{
  ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
  client::{
    WebPkiServerVerifier,
    danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
  },
  crypto::CryptoProvider,
  pki_types::{CertificateDer, ServerName, UnixTime},
};
use tokio_tungstenite::Connector;

use crate::Error;

#[derive(Debug)]
pub enum Trust {
  /// Takes any certificate, for a host that gets nothing worth stealing.
  Any,
  /// Takes one certificate alone, or the first that comes when none is known yet.
  Pinned(Option<String>),
  Remembered(Option<String>),
}

#[derive(Debug)]
pub struct Verifier {
  /// The certificate that Mako last took, which is also the one it expects next.
  accepted: Mutex<Option<String>>,
  provider: Arc<CryptoProvider>,
  /// The certificate that Mako expected, and the one it got and refused.
  refused: Mutex<Option<(String, String)>>,
  system: Option<Arc<WebPkiServerVerifier>>,
  trust: Trust,
}

impl Verifier {
  pub fn new(trust: Trust) -> Arc<Self> {
    #[expect(deprecated, reason = "aws-lc needs a C toolchain on every target; ring does not")]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let system = match trust {
      Trust::Any | Trust::Pinned(_) => None,
      Trust::Remembered(_) => WebPkiServerVerifier::builder_with_provider(Arc::new(system_roots()), provider.clone())
        .build()
        .ok(),
    };
    Arc::new(Self {
      accepted: Mutex::new(None),
      provider,
      refused: Mutex::new(None),
      system,
      trust,
    })
  }

  pub fn certificate(&self) -> Option<String> {
    self.accepted.lock().unwrap().clone()
  }

  pub fn connector(self: &Arc<Self>) -> Result<Connector, Error> {
    let config = ClientConfig::builder_with_provider(self.provider.clone())
      .with_safe_default_protocol_versions()?
      .dangerous()
      .with_custom_certificate_verifier(self.clone())
      .with_no_client_auth();
    Ok(Connector::Rustls(Arc::new(config)))
  }

  /// Names the two certificates when an error comes from refusing one.
  pub fn explain(&self, error: Error) -> Error {
    match self.refused.lock().unwrap().clone() {
      Some((known, presented)) => Error::CertificateChanged {
        known,
        presented,
      },
      None => error,
    }
  }

  fn expected(&self) -> Option<String> {
    match &self.trust {
      Trust::Any => None,
      Trust::Pinned(expected) | Trust::Remembered(expected) => self.certificate().or_else(|| expected.clone()),
    }
  }
}

impl ServerCertVerifier for Verifier {
  fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
    self.provider.signature_verification_algorithms.supported_schemes()
  }

  fn verify_server_cert(
    &self,
    certificate: &CertificateDer<'_>,
    intermediates: &[CertificateDer<'_>],
    name: &ServerName<'_>,
    ocsp: &[u8],
    now: UnixTime,
  ) -> Result<ServerCertVerified, rustls::Error> {
    let presented = mako_model::fingerprint(certificate);
    let is_known_here = self.system.as_ref().is_some_and(|system| {
      system
        .verify_server_cert(certificate, intermediates, name, ocsp, now)
        .is_ok()
    });
    if !is_known_here && let Some(expected) = self.expected().filter(|expected| *expected != presented) {
      *self.refused.lock().unwrap() = Some((expected, presented));
      return Err(rustls::Error::General("the certificate changed".into()));
    }
    *self.accepted.lock().unwrap() = Some(presented);
    Ok(ServerCertVerified::assertion())
  }

  fn verify_tls12_signature(
    &self,
    message: &[u8],
    certificate: &CertificateDer<'_>,
    signature: &DigitallySignedStruct,
  ) -> Result<HandshakeSignatureValid, rustls::Error> {
    rustls::crypto::verify_tls12_signature(
      message,
      certificate,
      signature,
      &self.provider.signature_verification_algorithms,
    )
  }

  fn verify_tls13_signature(
    &self,
    message: &[u8],
    certificate: &CertificateDer<'_>,
    signature: &DigitallySignedStruct,
  ) -> Result<HandshakeSignatureValid, rustls::Error> {
    rustls::crypto::verify_tls13_signature(
      message,
      certificate,
      signature,
      &self.provider.signature_verification_algorithms,
    )
  }
}

fn system_roots() -> RootCertStore {
  let mut roots = RootCertStore::empty();
  roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
  #[cfg(any(test, feature = "stand-in"))]
  roots.add_parsable_certificates(TEST_ROOTS.lock().unwrap().iter().cloned());
  roots
}

/// Certificates that tests want this computer to trust.
#[cfg(any(test, feature = "stand-in"))]
pub static TEST_ROOTS: Mutex<Vec<CertificateDer<'static>>> = Mutex::new(Vec::new());
