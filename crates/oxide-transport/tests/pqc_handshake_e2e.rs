//! Verification that Post-Quantum Cryptography (`X25519MLKEM768` + `MlKem768`) is enabled by default.

use oxide_crypto::handshake::pqc;
use oxide_transport::config::{TransportConfig, make_client_config, pqc_crypto_provider};

#[test]
fn post_quantum_is_enabled_by_default_in_transport_config() {
    let cfg = TransportConfig::default();
    assert!(cfg.post_quantum, "post_quantum must default to true");

    let pqc_provider = pqc_crypto_provider(true);
    assert_eq!(
        pqc_provider.kx_groups[0].name(),
        rustls::NamedGroup::X25519MLKEM768,
        "X25519MLKEM768 must be the highest-priority TLS 1.3 key exchange group"
    );

    let legacy_provider = pqc_crypto_provider(false);
    assert!(
        legacy_provider
            .kx_groups
            .iter()
            .all(|g| g.name() != rustls::NamedGroup::X25519MLKEM768),
        "legacy fallback provider must omit X25519MLKEM768"
    );

    assert!(make_client_config(&cfg).is_ok());
}

#[test]
fn hybrid_mlkem768_x25519_handshake_derives_matching_shared_secret() {
    let (x_priv, dk, ek) = pqc::generate_hybrid_keypair();
    let x_pub = x_priv.public_key();
    let (eph_pub, ct, ss_sender) = pqc::encapsulate_hybrid(&x_pub, &ek);
    let ss_receiver = pqc::decapsulate_hybrid(&x_priv, &dk, &eph_pub, &ct);
    let key_sender = ss_sender
        .derive_keys(b"oxide-pqc", b"session", 32)
        .expect("sender HKDF");
    let key_receiver = ss_receiver
        .derive_keys(b"oxide-pqc", b"session", 32)
        .expect("receiver HKDF");
    assert_eq!(key_sender, key_receiver);
}
