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
  Exact(String),
  Remembered(Option<String>),
}

#[derive(Debug)]
pub struct Verifier {
  known: Option<Arc<WebPkiServerVerifier>>,
  presented: Mutex<Option<String>>,
  provider: Arc<CryptoProvider>,
  trust: Trust,
}

impl Verifier {
  pub fn new(trust: Trust) -> Arc<Self> {
    #[expect(deprecated, reason = "aws-lc needs a C toolchain on every target; ring does not")]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let known = match trust {
      Trust::Exact(_) => None,
      Trust::Remembered(_) => {
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
          .build()
          .ok()
      }
    };
    Arc::new(Self {
      known,
      presented: Mutex::new(None),
      provider,
      trust,
    })
  }

  pub fn connector(self: &Arc<Self>) -> Result<Connector, Error> {
    let config = ClientConfig::builder_with_provider(self.provider.clone())
      .with_safe_default_protocol_versions()?
      .dangerous()
      .with_custom_certificate_verifier(self.clone())
      .with_no_client_auth();
    Ok(Connector::Rustls(Arc::new(config)))
  }

  pub fn explain(&self, error: Error) -> Error {
    match (self.presented(), self.expected()) {
      (Some(presented), Some(known)) if presented != known => Error::CertificateChanged {
        known: known.to_owned(),
        presented,
      },
      _ => error,
    }
  }

  pub fn presented(&self) -> Option<String> {
    self.presented.lock().unwrap().clone()
  }

  fn expected(&self) -> Option<&str> {
    match &self.trust {
      Trust::Exact(expected) => Some(expected),
      Trust::Remembered(expected) => expected.as_deref(),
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
    if let Some(known) = &self.known
      && let Ok(verified) = known.verify_server_cert(certificate, intermediates, name, ocsp, now)
    {
      return Ok(verified);
    }
    let presented = mako_model::fingerprint(certificate);
    let trusted = self.expected().is_none_or(|expected| expected == presented);
    *self.presented.lock().unwrap() = Some(presented);
    if trusted {
      return Ok(ServerCertVerified::assertion());
    }
    Err(rustls::Error::General("the certificate changed".into()))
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
