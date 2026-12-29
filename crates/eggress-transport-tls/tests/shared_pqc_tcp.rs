#![cfg(feature = "pqc")]

use std::{sync::Arc, time::Duration};

use eggress_transport_tls::{TlsClientConfigBuilder, TlsServerConfigBuilder};
use rustls::{NamedGroup, RootCertStore, ServerConfig};
use tokio_rustls::{TlsAcceptor, TlsConnector};

fn fixture(require_client: bool) -> (Arc<ServerConfig>, RootCertStore, String) {
    let params = rcgen::CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = params.self_signed(&key).unwrap();
    let pem = cert.pem();
    let a = TlsServerConfigBuilder::new()
        .with_certificate_pem(pem.as_bytes())
        .unwrap()
        .with_key_pem(key.serialize_pem().as_bytes())
        .unwrap()
        .with_alpn(vec![b"http/1.1".to_vec()]);
    let a = if require_client {
        a.with_client_ca_pem(pem.as_bytes()).unwrap()
    } else {
        a
    };
    let mut roots = RootCertStore::empty();
    roots.add(cert.der().clone()).unwrap();
    (a.build_with_required_hybrid().unwrap(), roots, pem)
}

#[tokio::test]
async fn strict_tcp_negotiates_hybrid_and_rejects_classical() {
    let (server, roots, pem) = fixture(false);
    let client = TlsClientConfigBuilder::new()
        .with_custom_ca_pem(pem.as_bytes())
        .unwrap()
        .with_alpn(vec![b"http/1.1".to_vec()])
        .build_with_required_hybrid()
        .unwrap();
    let (c, s) = tokio::io::duplex(64 * 1024);
    let name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
    let (cr, sr) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            TlsConnector::from(client).connect(name.clone(), c),
            TlsAcceptor::from(server.clone()).accept(s)
        )
    })
    .await
    .unwrap();
    let sr = sr.unwrap();
    assert_eq!(sr.get_ref().1.alpn_protocol(), Some(b"http/1.1".as_slice()));
    assert_eq!(
        sr.get_ref()
            .1
            .negotiated_key_exchange_group()
            .unwrap()
            .name(),
        NamedGroup::X25519MLKEM768
    );
    assert!(cr.is_ok());

    #[allow(deprecated)]
    let ring = rustls::crypto::ring::default_provider();
    let classical = rustls::ClientConfig::builder_with_provider(Arc::new(ring))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let (c, s) = tokio::io::duplex(64 * 1024);
    let (_, sr) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            TlsConnector::from(Arc::new(classical)).connect(name, c),
            TlsAcceptor::from(server).accept(s)
        )
    })
    .await
    .unwrap();
    let error = sr.err().expect("classical-only peer must fail");
    assert!(matches!(
        error
            .get_ref()
            .and_then(|e| e.downcast_ref::<rustls::Error>()),
        Some(rustls::Error::PeerIncompatible(
            rustls::PeerIncompatible::NoKxGroupsInCommon
        ))
    ));
}

#[tokio::test]
async fn strict_tcp_retains_client_certificate_requirement() {
    let (server, roots, _) = fixture(true);
    let client = eggnet_tls::pqc::require_hybrid_client_config(roots, None).unwrap();
    let (c, s) = tokio::io::duplex(64 * 1024);
    let (_, sr) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            TlsConnector::from(Arc::new(client)).connect(
                rustls::pki_types::ServerName::try_from("localhost").unwrap(),
                c
            ),
            TlsAcceptor::from(server).accept(s)
        )
    })
    .await
    .unwrap();
    let error = sr.err().expect("missing client identity must fail");
    assert!(matches!(
        error
            .get_ref()
            .and_then(|e| e.downcast_ref::<rustls::Error>()),
        Some(rustls::Error::NoCertificatesPresented)
    ));
}

#[tokio::test]
async fn strict_client_refuses_wrong_hostname_and_untrusted_certificate() {
    let (server, _, pem) = fixture(false);
    for (name, trusted) in [("not-localhost", true), ("localhost", false)] {
        let builder = TlsClientConfigBuilder::new();
        let builder = if trusted {
            builder.with_custom_ca_pem(pem.as_bytes()).unwrap()
        } else {
            builder
        };
        let client = builder.build_with_required_hybrid().unwrap();
        let (c, s) = tokio::io::duplex(64 * 1024);
        let (cr, _) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(
                TlsConnector::from(client)
                    .connect(rustls::pki_types::ServerName::try_from(name).unwrap(), c),
                TlsAcceptor::from(server.clone()).accept(s)
            )
        })
        .await
        .unwrap();
        assert!(matches!(
            cr.err()
                .unwrap()
                .get_ref()
                .and_then(|e| e.downcast_ref::<rustls::Error>()),
            Some(rustls::Error::InvalidCertificate(_))
        ));
    }
}

#[tokio::test]
async fn prefer_client_interoperates_with_classical_server() {
    let params = rcgen::CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = params.self_signed(&key).unwrap();
    let server = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![cert.der().clone()],
        rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into()),
    )
    .unwrap();
    let client = TlsClientConfigBuilder::new()
        .with_custom_ca_pem(cert.pem().as_bytes())
        .unwrap()
        .build_with_preferred_hybrid()
        .unwrap();
    let (c, s) = tokio::io::duplex(64 * 1024);
    let (cr, sr) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            TlsConnector::from(client).connect(
                rustls::pki_types::ServerName::try_from("localhost").unwrap(),
                c
            ),
            TlsAcceptor::from(Arc::new(server.clone())).accept(s)
        )
    })
    .await
    .unwrap();
    assert!(cr.is_ok());
    assert_ne!(
        sr.unwrap()
            .get_ref()
            .1
            .negotiated_key_exchange_group()
            .unwrap()
            .name(),
        NamedGroup::X25519MLKEM768
    );
    let strict = TlsClientConfigBuilder::new()
        .with_custom_ca_pem(cert.pem().as_bytes())
        .unwrap()
        .build_with_required_hybrid()
        .unwrap();
    let (c, s) = tokio::io::duplex(64 * 1024);
    let (cr, sr) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            TlsConnector::from(strict).connect(
                rustls::pki_types::ServerName::try_from("localhost").unwrap(),
                c
            ),
            TlsAcceptor::from(Arc::new(server)).accept(s)
        )
    })
    .await
    .unwrap();
    assert!(cr.is_err());
    assert!(matches!(
        sr.err()
            .unwrap()
            .get_ref()
            .and_then(|e| e.downcast_ref::<rustls::Error>()),
        Some(rustls::Error::PeerIncompatible(
            rustls::PeerIncompatible::NoKxGroupsInCommon
        ))
    ));
}

#[tokio::test]
async fn strict_client_presents_verified_mtls_identity() {
    use rcgen::{BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, KeyPair};

    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = ca_params.self_signed(&ca_key).unwrap();

    let server_key = KeyPair::generate().unwrap();
    let mut server_params = CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
    server_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let server_cert = server_params.signed_by(&server_key, &ca, &ca_key).unwrap();
    let server = TlsServerConfigBuilder::new()
        .with_certificate_pem(server_cert.pem().as_bytes())
        .unwrap()
        .with_key_pem(server_key.serialize_pem().as_bytes())
        .unwrap()
        .with_client_ca_pem(ca.pem().as_bytes())
        .unwrap()
        .with_alpn(vec![b"http/1.1".to_vec()])
        .build_with_required_hybrid()
        .unwrap();

    let client_key = KeyPair::generate().unwrap();
    let mut client_params = CertificateParams::new(vec!["fixture-client".to_owned()]).unwrap();
    client_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    let client_cert = client_params.signed_by(&client_key, &ca, &ca_key).unwrap();
    let client = TlsClientConfigBuilder::new()
        .with_custom_ca_pem(ca.pem().as_bytes())
        .unwrap()
        .with_client_cert_pem(
            client_cert.pem().as_bytes(),
            client_key.serialize_pem().as_bytes(),
        )
        .with_alpn(vec![b"http/1.1".to_vec()])
        .build_with_required_hybrid()
        .unwrap();

    let (c, s) = tokio::io::duplex(64 * 1024);
    let (cr, sr) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            TlsConnector::from(client).connect(
                rustls::pki_types::ServerName::try_from("localhost").unwrap(),
                c
            ),
            TlsAcceptor::from(server).accept(s)
        )
    })
    .await
    .unwrap();
    assert!(cr.is_ok());
    let stream = sr.unwrap();
    let state = stream.get_ref().1;
    assert_eq!(state.alpn_protocol(), Some(b"http/1.1".as_slice()));
    assert_eq!(
        state.negotiated_key_exchange_group().unwrap().name(),
        NamedGroup::X25519MLKEM768
    );
    let chain = state.peer_certificates().unwrap();
    assert_eq!(chain.first(), Some(client_cert.der()));
}

#[tokio::test]
async fn legacy_client_and_server_mtls_with_both_providers() {
    assert!(rustls::crypto::CryptoProvider::get_default().is_none());
    use rcgen::{BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, KeyPair};

    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = ca_params.self_signed(&ca_key).unwrap();

    let server_key = KeyPair::generate().unwrap();
    let mut server_params = CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
    server_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let server_cert = server_params.signed_by(&server_key, &ca, &ca_key).unwrap();
    let server = TlsServerConfigBuilder::new()
        .with_certificate_pem(server_cert.pem().as_bytes())
        .unwrap()
        .with_key_pem(server_key.serialize_pem().as_bytes())
        .unwrap()
        .with_client_ca_pem(ca.pem().as_bytes())
        .unwrap()
        .with_alpn(vec![b"http/1.1".to_vec()])
        .build()
        .unwrap();

    let client_key = KeyPair::generate().unwrap();
    let mut client_params = CertificateParams::new(vec!["fixture-client".to_owned()]).unwrap();
    client_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    let client_cert = client_params.signed_by(&client_key, &ca, &ca_key).unwrap();
    let client = TlsClientConfigBuilder::new()
        .with_custom_ca_pem(ca.pem().as_bytes())
        .unwrap()
        .with_client_cert_pem(
            client_cert.pem().as_bytes(),
            client_key.serialize_pem().as_bytes(),
        )
        .with_alpn(vec![b"http/1.1".to_vec()])
        .build()
        .unwrap();

    let (c, s) = tokio::io::duplex(64 * 1024);
    let (cr, sr) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            TlsConnector::from(client).connect(
                rustls::pki_types::ServerName::try_from("localhost").unwrap(),
                c
            ),
            TlsAcceptor::from(server.clone()).accept(s)
        )
    })
    .await
    .unwrap();
    assert!(cr.is_ok());
    let stream = sr.unwrap();
    let state = stream.get_ref().1;
    assert_eq!(state.alpn_protocol(), Some(b"http/1.1".as_slice()));
    assert_ne!(
        state.negotiated_key_exchange_group().unwrap().name(),
        NamedGroup::X25519MLKEM768
    );
    assert!(rustls::crypto::CryptoProvider::get_default().is_none());
    let chain = state.peer_certificates().unwrap();
    assert_eq!(chain.first(), Some(client_cert.der()));

    let anonymous = TlsClientConfigBuilder::new()
        .with_custom_ca_pem(ca.pem().as_bytes())
        .unwrap()
        .build()
        .unwrap();
    let (c, s) = tokio::io::duplex(64 * 1024);
    let (_, refusal) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            TlsConnector::from(anonymous).connect(
                rustls::pki_types::ServerName::try_from("localhost").unwrap(),
                c
            ),
            TlsAcceptor::from(server).accept(s)
        )
    })
    .await
    .unwrap();
    let refusal = refusal.unwrap_err();
    assert!(matches!(
        refusal
            .get_ref()
            .and_then(|e| e.downcast_ref::<rustls::Error>()),
        Some(rustls::Error::NoCertificatesPresented)
    ));
}
