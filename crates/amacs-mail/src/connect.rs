//! The connection to a server: TCP, TLS, and whose certificate to believe.
//!
//! A server on this computer, such as a bridge to a mail service, shows a
//! certificate that it made itself, which nothing vouches for. An account
//! names such a certificate by its SHA-256, and then that one certificate
//! is believed and no other. An account that names none gets what every
//! program gets: a certificate that the system trusts for the host.

use std::fmt;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use crate::protocol::{AccountParams, Security};

/// A connection, with TLS or without.
pub enum Stream {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

impl fmt::Debug for Stream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Stream::Plain(_) => "a plain connection",
            Stream::Tls(_) => "a connection with TLS",
        })
    }
}

impl AsyncRead for Stream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Stream::Plain(stream) => Pin::new(stream).poll_read(cx, buf),
            Stream::Tls(stream) => Pin::new(stream).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Stream::Plain(stream) => Pin::new(stream).poll_write(cx, buf),
            Stream::Tls(stream) => Pin::new(stream).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Stream::Plain(stream) => Pin::new(stream).poll_flush(cx),
            Stream::Tls(stream) => Pin::new(stream).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Stream::Plain(stream) => Pin::new(stream).poll_shutdown(cx),
            Stream::Tls(stream) => Pin::new(stream).poll_shutdown(cx),
        }
    }
}

/// The SHA-256 of a certificate as people compare it: hex in capitals,
/// with colons.
pub fn fingerprint(certificate: &[u8]) -> String {
    Sha256::digest(certificate)
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// A fingerprint as an account may write it: with or without colons or
/// spaces, in capitals or not. `None` for what is no SHA-256.
fn pinned(written: &str) -> Option<String> {
    let hex: String = written
        .chars()
        .filter(|c| !matches!(c, ':' | ' '))
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| {
        hex.as_bytes()
            .chunks(2)
            .map(|pair| String::from_utf8_lossy(pair).into_owned())
            .collect::<Vec<_>>()
            .join(":")
    })
}

/// Believes the certificate that an account names, or what the system
/// trusts, and keeps the fingerprint of what the server showed, for the
/// message when it is not believed.
#[derive(Debug)]
struct Verifier {
    pinned: Option<String>,
    /// For an account that names no certificate.
    system: Option<Arc<dyn ServerCertVerifier>>,
    provider: Arc<CryptoProvider>,
    shown: Arc<Mutex<Option<String>>>,
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let shown = fingerprint(end_entity);
        *self.shown.lock().unwrap_or_else(PoisonError::into_inner) = Some(shown.clone());
        match (&self.pinned, &self.system) {
            (Some(pinned), _) if *pinned == shown => Ok(ServerCertVerified::assertion()),
            (Some(_), _) => Err(rustls::Error::General(
                "the certificate is not the one that the account names".to_owned(),
            )),
            (None, Some(system)) => system.verify_server_cert(
                end_entity,
                intermediates,
                server_name,
                ocsp_response,
                now,
            ),
            (None, None) => Err(rustls::Error::General(
                "the system has no certificates to trust".to_owned(),
            )),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// The certificates that the system trusts, as a verifier.
fn system_verifier(provider: &Arc<CryptoProvider>) -> Option<Arc<dyn ServerCertVerifier>> {
    let mut roots = RootCertStore::empty();
    for certificate in rustls_native_certs::load_native_certs().certs {
        // One that cannot be read is one less to trust.
        let _ = roots.add(certificate);
    }
    rustls::client::WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
        .build()
        .ok()
        .map(|verifier| verifier as Arc<dyn ServerCertVerifier>)
}

/// What secures the connections of an account.
pub struct Tls {
    connector: TlsConnector,
    shown: Arc<Mutex<Option<String>>>,
    pinned: bool,
}

impl Tls {
    /// For an account, or a sentence that says what is wrong with the
    /// certificate that it names.
    pub fn new(account: &AccountParams) -> Result<Self, String> {
        let pinned = match &account.certificate {
            Some(written) => Some(pinned(written).ok_or_else(|| {
                format!(
                    "The certificate of {} is not a SHA-256: 64 hex digits, with or without colons.",
                    account.address
                )
            })?),
            None => None,
        };
        // rustls 0.23.48 marks ring as deprecated for having no post-quantum
        // key exchange. It stays until the choice of AWS-LC, which takes
        // long to build, is made for this program.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let shown = Arc::new(Mutex::new(None));
        let verifier = Verifier {
            system: pinned
                .is_none()
                .then(|| system_verifier(&provider))
                .flatten(),
            pinned: pinned.clone(),
            provider: provider.clone(),
            shown: shown.clone(),
        };
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|error| format!("TLS cannot start: {error}."))?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_no_client_auth();
        Ok(Self {
            connector: TlsConnector::from(Arc::new(config)),
            shown,
            pinned: pinned.is_some(),
        })
    }

    /// Secures a connection to the host. The error is a sentence, which
    /// names the certificate that was shown if that is what is wrong.
    pub async fn secure(&self, host: &str, stream: TcpStream) -> Result<Stream, String> {
        let name = ServerName::try_from(host.to_owned())
            .map_err(|_| format!("“{host}” is not the name of a host."))?;
        match self.connector.connect(name, stream).await {
            Ok(stream) => Ok(Stream::Tls(Box::new(stream))),
            Err(error) => {
                let shown = self
                    .shown
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                Err(match shown {
                    Some(shown) if self.pinned => format!(
                        "The server {host} shows another certificate than the account names. \
                         It shows {shown}. If the server has a new certificate, put that in the account."
                    ),
                    Some(shown) => format!(
                        "The certificate of the server {host} is not trusted ({error}). \
                         If it is the server's own, as of a bridge on this computer, \
                         put its SHA-256 in the account as the certificate: {shown}"
                    ),
                    None => format!("TLS with {host} failed: {error}."),
                })
            }
        }
    }
}

/// Opens the TCP connection of an account.
pub async fn dial(account: &AccountParams) -> Result<TcpStream, String> {
    TcpStream::connect((account.host.as_str(), account.port))
        .await
        .map_err(|error| {
            format!(
                "The mail server {}:{} cannot be reached: {error}.",
                account.host, account.port
            )
        })
}

/// Whether the account's connection starts with TLS.
pub fn starts_secure(account: &AccountParams) -> bool {
    account.security == Security::Tls
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fingerprint_is_read_however_it_is_written() {
        let plain = "47cf280121dae82944d33b20f0cb34b9ebc302892686e999bfa38561b47609ca";
        let colons = "47:CF:28:01:21:DA:E8:29:44:D3:3B:20:F0:CB:34:B9:EB:C3:02:89:26:86:E9:99:BF:A3:85:61:B4:76:09:CA";
        assert_eq!(pinned(plain).as_deref(), Some(colons));
        assert_eq!(pinned(colons).as_deref(), Some(colons));
        assert_eq!(pinned("47:CF"), None);
        assert_eq!(pinned(&plain.replace('4', "g")), None);
        // As the tools show it.
        assert_eq!(
            fingerprint(b"abc"),
            "BA:78:16:BF:8F:01:CF:EA:41:41:40:DE:5D:AE:22:23:B0:03:61:A3:96:17:7A:9C:B4:10:FF:61:F2:00:15:AD"
        );
    }
}
