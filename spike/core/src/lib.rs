//! Shared core: signed-envelope check and a TLS provider, the two things every client and daemon share.
use ed25519_dalek::{Signer, SigningKey, Verifier};
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Serialize)]
struct Envelope<'a> {
    host: &'a str,
    operation: &'a str,
    nonce: u64,
}

/// Sign and verify a typed envelope with a fixed test key (no RNG, so it runs on every target).
pub fn signed_envelope_roundtrip() -> bool {
    let key = SigningKey::from_bytes(&[7u8; 32]);
    let body = serde_json::to_vec(&Envelope { host: "spare", operation: "Plan", nonce: 1 }).unwrap();
    let digest = Sha256::digest(&body);
    let sig = key.sign(&digest);
    key.verifying_key().verify(&digest, &sig).is_ok()
}

/// Builds a TLS client config with the `ring` provider; this links the C/asm part of ring.
pub fn tls_provider_ok() -> bool {
    let provider = rustls::crypto::ring::default_provider();
    !provider.cipher_suites.is_empty()
}

pub fn describe() -> String {
    format!(
        "{}-{} envelope={} tls={}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        signed_envelope_roundtrip(),
        tls_provider_ok()
    )
}
