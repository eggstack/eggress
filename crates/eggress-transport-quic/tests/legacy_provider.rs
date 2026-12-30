#![cfg(feature = "pqc")]

use eggress_transport_quic::{
    QuicClient, QuicClientConfig, QuicError, QuicListener, QuicServerConfig,
};
use std::{sync::Arc, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn legacy_quic_keeps_local_ring_and_verified_trust_without_global_provider() {
    assert!(rustls::crypto::CryptoProvider::get_default().is_none());
    let params = rcgen::CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = params.self_signed(&key).unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert.der().clone()).unwrap();
    let listener = QuicListener::bind(
        "127.0.0.1:0".parse().unwrap(),
        QuicServerConfig {
            certificate_pem: cert.pem().into_bytes(),
            private_key_pem: key.serialize_pem().into_bytes(),
            idle_timeout: Duration::from_secs(10),
            max_concurrent_streams: 8,
            alpn_protocols: vec![b"legacy-test".to_vec()],
        },
    )
    .await
    .unwrap();
    let port = listener.local_addr().unwrap().port();
    let cancel = CancellationToken::new();
    let server = tokio::spawn(
        listener
            .clone()
            .run(cancel.clone(), |mut stream, _| async move {
                let mut bytes = [0; 5];
                stream.read_exact(&mut bytes).await.unwrap();
                stream.write_all(&bytes).await.unwrap();
                stream.shutdown().await.unwrap();
            }),
    );
    let base = QuicClientConfig {
        server_name: "localhost".into(),
        alpn_protocols: vec![b"legacy-test".to_vec()],
        ..Default::default()
    };
    let platform = QuicClient::connect("127.0.0.1", port, base.clone())
        .await
        .unwrap();
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(5), platform.get_connection()).await,
        Ok(Err(QuicError::Connection(_)))
    ));
    platform.close();
    let strict = QuicClient::connect(
        "127.0.0.1",
        port,
        base.clone()
            .with_required_hybrid_roots(roots.clone())
            .unwrap(),
    )
    .await
    .unwrap();
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(5), strict.get_connection()).await,
        Ok(Err(QuicError::Connection(_)))
    ));
    strict.close();
    let tls = Arc::new(
        rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth(),
    );
    let client = QuicClient::connect(
        "127.0.0.1",
        port,
        QuicClientConfig {
            tls_override: Some(tls.clone()),
            ..base
        },
    )
    .await
    .unwrap();
    let mut stream = tokio::time::timeout(Duration::from_secs(5), client.open_stream())
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        stream.write_all(b"hello").await.unwrap();
        let mut out = [0; 5];
        stream.read_exact(&mut out).await.unwrap();
        assert_eq!(&out, b"hello");
    })
    .await
    .unwrap();
    assert!(
        tls.alpn_protocols.is_empty(),
        "caller override is not mutated"
    );
    client.close();
    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(rustls::crypto::CryptoProvider::get_default().is_none());
}
