use std::sync::Arc;

use rustls::pki_types::{pem::PemObject, CertificateDer, PrivatePkcs8KeyDer};
use rustls::ServerConfig;

pub use crate::error::TlsError;

/// Builder for constructing `rustls::ServerConfig` from declarative configuration.
pub struct TlsServerConfigBuilder {
    cert_chain: Vec<CertificateDer<'static>>,
    key_der: Option<PrivatePkcs8KeyDer<'static>>,
    alpn_protocols: Vec<Vec<u8>>,
    client_ca_pem: Option<Vec<u8>>,
    require_client_cert: bool,
}

impl TlsServerConfigBuilder {
    /// Create a new builder.
    pub fn new() -> Self {
        Self {
            cert_chain: Vec::new(),
            key_der: None,
            alpn_protocols: Vec::new(),
            client_ca_pem: None,
            require_client_cert: false,
        }
    }

    /// Load certificate chain from PEM bytes.
    pub fn with_certificate_pem(mut self, cert_pem: &[u8]) -> Result<Self, TlsError> {
        let certs = load_cert_chain_pem(cert_pem)?;
        self.cert_chain = certs;
        Ok(self)
    }

    /// Load private key from PEM bytes (PKCS#8).
    pub fn with_key_pem(mut self, key_pem: &[u8]) -> Result<Self, TlsError> {
        let key = load_private_key_pem(key_pem)?;
        self.key_der = Some(key);
        Ok(self)
    }

    /// Load client CA roots for mutual TLS from PEM bytes.
    ///
    /// When combined with [`TlsServerConfigBuilder::with_require_client_cert`],
    /// the server requires and validates a client certificate signed by one
    /// of these roots. Without the require flag, client certs are verified
    /// when presented but not required.
    pub fn with_client_ca_pem(mut self, ca_pem: &[u8]) -> Result<Self, TlsError> {
        crate::roots::load_pem_roots(ca_pem)?;
        // Retain PEM bytes so `build` can reconstruct the verifier without
        // holding a non-cloneable store across builder moves.
        self.client_ca_pem = Some(ca_pem.to_vec());
        Ok(self)
    }

    /// Require a valid client certificate (mutual TLS).
    ///
    /// Validation in [`TlsServerConfigBuilder::build`] fails when this is set
    /// without client CA roots.
    pub fn with_require_client_cert(mut self, require: bool) -> Self {
        self.require_client_cert = require;
        self
    }

    /// Set ALPN protocols (e.g., `b"h2"`, `b"http/1.1"`).
    pub fn with_alpn(mut self, protocols: Vec<Vec<u8>>) -> Self {
        self.alpn_protocols = protocols;
        self
    }

    /// Configure ALPN for HTTP/2 with HTTP/1.1 fallback.
    pub fn with_h2_alpn(mut self) -> Self {
        self.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        self
    }

    /// Build an explicit strict-hybrid TCP TLS configuration.
    ///
    /// This keeps the existing ALPN and certificate requirements. A configured
    /// client CA verifies presented client certificates; client certificates
    /// are mandatory only when `with_require_client_cert(true)` is set.
    #[cfg(feature = "pqc")]
    pub fn build_with_required_hybrid(self) -> Result<Arc<ServerConfig>, TlsError> {
        use eggnet_tls::ClientAuthMode;

        let key = self.key_der.ok_or(TlsError::MissingPrivateKey)?;
        if self.cert_chain.is_empty() {
            return Err(TlsError::MissingCertificateChain);
        }
        let (mode, roots) = match self.client_ca_pem {
            Some(pem) => {
                crate::roots::load_pem_roots(&pem)?;
                let roots = load_cert_chain_pem(&pem)?;
                let mode = if self.require_client_cert {
                    ClientAuthMode::Required
                } else {
                    ClientAuthMode::Optional
                };
                (mode, roots)
            }
            None if self.require_client_cert => {
                return Err(TlsError::Handshake(
                    "mTLS requires client CA roots when require_client_cert is set".to_string(),
                ));
            }
            None => (ClientAuthMode::Disabled, Vec::new()),
        };
        let mut config = eggnet_tls::pqc::require_hybrid_server_config(
            self.cert_chain,
            key.into(),
            mode,
            &roots,
            Vec::new(),
        )
        .map_err(|error| TlsError::Handshake(error.to_string()))?;
        config.alpn_protocols = self.alpn_protocols;
        Ok(Arc::new(config))
    }

    /// Build the shared `ServerConfig`.
    pub fn build(self) -> Result<Arc<ServerConfig>, TlsError> {
        let key = self.key_der.ok_or(TlsError::MissingPrivateKey)?;
        if self.cert_chain.is_empty() {
            return Err(TlsError::MissingCertificateChain);
        }

        if self.require_client_cert && self.client_ca_pem.is_none() {
            return Err(TlsError::Handshake(
                "mTLS requires client CA roots when require_client_cert is set".to_string(),
            ));
        }

        // Keep classical legacy behavior deterministic in dual-provider builds.
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let builder = ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()?;
        let mut config = if let Some(ref ca_pem) = self.client_ca_pem {
            let roots = crate::roots::load_pem_roots(ca_pem)?;
            let mut verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
                Arc::new(roots),
                provider,
            );
            if !self.require_client_cert {
                verifier = verifier.allow_unauthenticated();
            }
            let verifier = verifier
                .build()
                .map_err(|e| TlsError::Handshake(format!("invalid client CA verifier: {e}")))?;
            builder
                .with_client_cert_verifier(verifier)
                .with_single_cert(self.cert_chain, key.into())?
        } else {
            builder
                .with_no_client_auth()
                .with_single_cert(self.cert_chain, key.into())?
        };

        config.alpn_protocols = self.alpn_protocols;
        Ok(Arc::new(config))
    }
}

impl Default for TlsServerConfigBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// Parse a PEM certificate chain, returning all certificates found.
fn load_cert_chain_pem(pem: &[u8]) -> Result<Vec<CertificateDer<'static>>, TlsError> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(pem)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| TlsError::PemParse(e.to_string()))?;
    if certs.is_empty() {
        return Err(TlsError::NoCertificatesFound);
    }
    Ok(certs)
}

/// Parse a PEM private key (PKCS#8 format).
fn load_private_key_pem(pem: &[u8]) -> Result<PrivatePkcs8KeyDer<'static>, TlsError> {
    match PrivatePkcs8KeyDer::from_pem_slice(pem) {
        Ok(key) => Ok(key),
        Err(rustls::pki_types::pem::Error::NoItemsFound) => Err(TlsError::NoPrivateKeyFound),
        Err(e) => Err(TlsError::PemParse(e.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init() {
        crate::install_default_crypto_provider();
    }

    #[test]
    fn builder_default() {
        let builder = TlsServerConfigBuilder::new();
        assert!(builder.cert_chain.is_empty());
        assert!(builder.key_der.is_none());
        assert!(builder.client_ca_pem.is_none());
        assert!(!builder.require_client_cert);
    }

    #[test]
    fn builder_missing_key_fails() {
        init();
        let cert_params = rcgen::CertificateParams::new(vec!["localhost".to_string()]).unwrap();
        let key_pair = rcgen::KeyPair::generate().unwrap();
        let cert_der = cert_params.self_signed(&key_pair).unwrap();
        let cert_pem = cert_der.pem();

        let result = TlsServerConfigBuilder::new()
            .with_certificate_pem(cert_pem.as_bytes())
            .unwrap()
            .build();
        assert!(result.is_err());
        match result.unwrap_err() {
            TlsError::MissingPrivateKey => {}
            e => panic!("expected MissingPrivateKey, got: {e:?}"),
        }
    }

    #[test]
    fn builder_round_trip() {
        init();
        // Generate a self-signed cert with rcgen
        let cert_params = rcgen::CertificateParams::new(vec!["localhost".to_string()]).unwrap();
        let key_pair = rcgen::KeyPair::generate().unwrap();
        let cert_der = cert_params.self_signed(&key_pair).unwrap();
        let cert_pem = cert_der.pem();
        let key_pem = key_pair.serialize_pem();

        let config = TlsServerConfigBuilder::new()
            .with_certificate_pem(cert_pem.as_bytes())
            .unwrap()
            .with_key_pem(key_pem.as_bytes())
            .unwrap()
            .build()
            .unwrap();

        assert!(config.alpn_protocols.is_empty());
    }

    struct CaFixture {
        ca_pem: String,
        server_cert_pem: String,
        server_key_pem: String,
    }

    fn ca_fixture() -> CaFixture {
        use rcgen::{BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, KeyPair};

        let ca_key = KeyPair::generate().unwrap();
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca = ca_params.self_signed(&ca_key).unwrap();

        let server_key = KeyPair::generate().unwrap();
        let mut server_params = CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
        server_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let server_cert = server_params.signed_by(&server_key, &ca, &ca_key).unwrap();
        CaFixture {
            ca_pem: ca.pem(),
            server_cert_pem: server_cert.pem(),
            server_key_pem: server_key.serialize_pem(),
        }
    }

    fn untrusted_client_identity() -> (String, String) {
        use rcgen::{BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, KeyPair};

        let ca_key = KeyPair::generate().unwrap();
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(vec!["untrusted-client".to_owned()]).unwrap();
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        let cert = params.signed_by(&key, &ca, &ca_key).unwrap();
        (cert.pem(), key.serialize_pem())
    }

    fn server_with_client_ca(
        fixture: &CaFixture,
        require_client_cert: bool,
    ) -> TlsServerConfigBuilder {
        let builder = TlsServerConfigBuilder::new()
            .with_certificate_pem(fixture.server_cert_pem.as_bytes())
            .unwrap()
            .with_key_pem(fixture.server_key_pem.as_bytes())
            .unwrap()
            .with_client_ca_pem(fixture.ca_pem.as_bytes())
            .unwrap();
        if require_client_cert {
            builder.with_require_client_cert(true)
        } else {
            builder
        }
    }

    async fn anonymous_handshake(server_config: Arc<ServerConfig>, ca_pem: &str) -> (bool, bool) {
        let client_config = crate::TlsClientConfigBuilder::new()
            .with_custom_ca_pem(ca_pem.as_bytes())
            .unwrap()
            .build()
            .unwrap();
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let connect = tokio_rustls::TlsConnector::from(client_config).connect(
            rustls::pki_types::ServerName::try_from("localhost").unwrap(),
            client_io,
        );
        let accept = tokio_rustls::TlsAcceptor::from(server_config).accept(server_io);
        let (client_result, server_result) =
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                tokio::join!(connect, accept)
            })
            .await
            .expect("TLS handshake timed out");
        (client_result.is_ok(), server_result.is_ok())
    }

    #[tokio::test]
    async fn client_ca_without_require_allows_anonymous_client() {
        init();
        let fixture = ca_fixture();
        let server_config = server_with_client_ca(&fixture, false).build().unwrap();
        let (client_ok, server_ok) = anonymous_handshake(server_config, &fixture.ca_pem).await;
        assert!(client_ok, "anonymous client failed the handshake");
        assert!(server_ok, "server rejected an anonymous client");
    }

    #[tokio::test]
    async fn client_ca_without_require_rejects_untrusted_client_cert() {
        init();
        let fixture = ca_fixture();
        let server_config = server_with_client_ca(&fixture, false).build().unwrap();
        let (client_cert_pem, client_key_pem) = untrusted_client_identity();
        let client_config = crate::TlsClientConfigBuilder::new()
            .with_custom_ca_pem(fixture.ca_pem.as_bytes())
            .unwrap()
            .with_client_cert_pem(client_cert_pem.as_bytes(), client_key_pem.as_bytes())
            .build()
            .unwrap();
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let connect = tokio_rustls::TlsConnector::from(client_config).connect(
            rustls::pki_types::ServerName::try_from("localhost").unwrap(),
            client_io,
        );
        let accept = tokio_rustls::TlsAcceptor::from(server_config).accept(server_io);
        let (_, server_result) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(connect, accept)
        })
        .await
        .expect("TLS handshake timed out");
        assert!(
            server_result.is_err(),
            "server accepted a client certificate from an untrusted CA"
        );
    }

    #[tokio::test]
    async fn client_ca_with_require_rejects_anonymous_client() {
        init();
        let fixture = ca_fixture();
        let server_config = server_with_client_ca(&fixture, true).build().unwrap();
        let (_, server_ok) = anonymous_handshake(server_config, &fixture.ca_pem).await;
        assert!(
            !server_ok,
            "server accepted an anonymous client in required mode"
        );
    }

    #[cfg(feature = "pqc")]
    #[tokio::test]
    async fn hybrid_client_ca_without_require_allows_anonymous_client() {
        init();
        let fixture = ca_fixture();
        let server_config = server_with_client_ca(&fixture, false)
            .build_with_required_hybrid()
            .unwrap();
        let client_config = crate::TlsClientConfigBuilder::new()
            .with_custom_ca_pem(fixture.ca_pem.as_bytes())
            .unwrap()
            .build_with_required_hybrid()
            .unwrap();
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let connect = tokio_rustls::TlsConnector::from(client_config).connect(
            rustls::pki_types::ServerName::try_from("localhost").unwrap(),
            client_io,
        );
        let accept = tokio_rustls::TlsAcceptor::from(server_config).accept(server_io);
        let (client_result, server_result) =
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                tokio::join!(connect, accept)
            })
            .await
            .expect("hybrid TLS handshake timed out");
        assert!(
            client_result.is_ok(),
            "anonymous hybrid client was rejected: {client_result:?}"
        );
        assert!(
            server_result.is_ok(),
            "hybrid server rejected an anonymous client: {server_result:?}"
        );
    }
}
