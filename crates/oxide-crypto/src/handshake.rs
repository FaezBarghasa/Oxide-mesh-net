//! Key agreement and session establishment (`Noise_IK_25519_ChaChaPoly_BLAKE3` + Hybrid `ML-KEM-768`)

use crate::{
    aead::{decrypt, encrypt},
    error::{CryptoError, Result},
    keys::{AeadKey, AeadNonce, SessionKeyPair, SessionPublicKey, SharedSecret},
};
use blake3;
use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroize;

/// Handshake pattern: IK (Mutually authenticated; initiator knows responder's static key)
pub const HANDSHAKE_NAME: &[u8] = b"Noise_IK_25519_ChaChaPoly_BLAKE3";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandshakePhase {
    Init,
    Message1Processed,
    Complete,
}

/// Mutually-authenticated Noise_IK handshake state machine (zero `.unwrap()`).
pub struct HandshakeState {
    ck: [u8; 32],
    h: [u8; 32],
    k: Option<[u8; 32]>,
    n: u64,
    phase: HandshakePhase,
    is_initiator: bool,

    e_priv: Option<SessionKeyPair>,
    e_pub: Option<SessionPublicKey>,
    s_priv: SessionKeyPair,
    s_pub: SessionPublicKey,
    rs_pub: Option<SessionPublicKey>,
}

impl Zeroize for HandshakeState {
    fn zeroize(&mut self) {
        self.ck.zeroize();
        self.h.zeroize();
        self.k.zeroize();
        self.n.zeroize();
        self.e_priv.zeroize();
        self.s_priv.zeroize();
    }
}

impl Drop for HandshakeState {
    fn drop(&mut self) {
        self.zeroize();
    }
}

impl HandshakeState {
    /// Initialize as Noise_IK initiator (knows responder's static public key).
    pub fn initiator(our_static: SessionKeyPair, responder_static_pub: SessionPublicKey) -> Self {
        let mut h = *blake3::hash(HANDSHAKE_NAME).as_bytes();
        let ck = h;
        let s_pub = our_static.public_key();
        // IK pre-message: <- s
        mix_hash(&mut h, responder_static_pub.as_bytes());

        Self {
            ck,
            h,
            k: None,
            n: 0,
            phase: HandshakePhase::Init,
            is_initiator: true,
            e_priv: None,
            e_pub: None,
            s_priv: our_static,
            s_pub,
            rs_pub: Some(responder_static_pub),
        }
    }

    /// Initialize as Noise_IK responder.
    pub fn responder(our_static: SessionKeyPair) -> Self {
        let mut h = *blake3::hash(HANDSHAKE_NAME).as_bytes();
        let ck = h;
        let s_pub = our_static.public_key();
        // IK pre-message: <- s
        mix_hash(&mut h, s_pub.as_bytes());

        Self {
            ck,
            h,
            k: None,
            n: 0,
            phase: HandshakePhase::Init,
            is_initiator: false,
            e_priv: None,
            e_pub: None,
            s_priv: our_static,
            s_pub,
            rs_pub: None,
        }
    }

    /// Initiator message 1: `-> e, es, s, ss`
    pub fn write_message_1(&mut self, payload: &[u8]) -> Result<Vec<u8>> {
        if !self.is_initiator || self.phase != HandshakePhase::Init {
            return Err(CryptoError::InvalidParameter(
                "Invalid state for msg1 write".into(),
            ));
        }
        let rs_pub = self
            .rs_pub
            .ok_or_else(|| CryptoError::Internal("Missing responder static key".into()))?;

        let e_priv = SessionKeyPair::generate();
        let e_pub = e_priv.public_key();
        mix_hash(&mut self.h, e_pub.as_bytes());

        // es = DH(e, rs)
        let dh_es = e_priv.diffie_hellman(&rs_pub);
        let (ck1, k1) = hkdf2(&self.ck, dh_es.as_bytes())?;
        self.ck = ck1;
        self.n = 0;

        // s (encrypted under k1)
        let enc_s = encrypt(
            &AeadKey::from_bytes(&k1),
            &AeadNonce::from_bytes(&nonce_bytes(self.n)),
            self.s_pub.as_bytes(),
            &self.h,
        )?;
        self.n += 1;
        mix_hash(&mut self.h, &enc_s);

        // ss = DH(s, rs)
        let dh_ss = self.s_priv.diffie_hellman(&rs_pub);
        let (ck2, k2) = hkdf2(&self.ck, dh_ss.as_bytes())?;
        self.ck = ck2;
        self.k = Some(k2);
        self.n = 0;

        // payload (encrypted under k2)
        let enc_payload = encrypt(
            &AeadKey::from_bytes(&k2),
            &AeadNonce::from_bytes(&nonce_bytes(self.n)),
            payload,
            &self.h,
        )?;
        self.n += 1;
        mix_hash(&mut self.h, &enc_payload);

        self.e_priv = Some(e_priv);
        self.e_pub = Some(e_pub);
        self.phase = HandshakePhase::Message1Processed;

        let mut out = Vec::with_capacity(32 + enc_s.len() + enc_payload.len());
        out.extend_from_slice(e_pub.as_bytes());
        out.extend_from_slice(&enc_s);
        out.extend_from_slice(&enc_payload);
        Ok(out)
    }

    /// Responder reads message 1: `<- e, es, s, ss`
    pub fn read_message_1(&mut self, msg: &[u8]) -> Result<Vec<u8>> {
        if self.is_initiator || self.phase != HandshakePhase::Init {
            return Err(CryptoError::InvalidParameter(
                "Invalid state for msg1 read".into(),
            ));
        }
        // Minimum: 32 (e_pub) + 48 (enc s_pub) + 16 (enc empty payload tag) = 96 bytes
        if msg.len() < 32 + 48 + 16 {
            return Err(CryptoError::InvalidParameter(
                "Noise IK msg1 too short".into(),
            ));
        }

        let mut re_bytes = [0u8; 32];
        re_bytes.copy_from_slice(&msg[..32]);
        let re_pub = SessionPublicKey::from_bytes(&re_bytes)?;
        mix_hash(&mut self.h, re_pub.as_bytes());

        // es = DH(s, re)
        let dh_es = self.s_priv.diffie_hellman(&re_pub);
        let (ck1, k1) = hkdf2(&self.ck, dh_es.as_bytes())?;
        self.ck = ck1;
        self.n = 0;

        let enc_s = &msg[32..80];
        let rs_bytes_vec = decrypt(
            &AeadKey::from_bytes(&k1),
            &AeadNonce::from_bytes(&nonce_bytes(self.n)),
            enc_s,
            &self.h,
        )?;
        self.n += 1;
        mix_hash(&mut self.h, enc_s);

        if rs_bytes_vec.len() != 32 {
            return Err(CryptoError::InvalidKeyFormat(
                "Invalid static key len".into(),
            ));
        }
        let mut rs_arr = [0u8; 32];
        rs_arr.copy_from_slice(&rs_bytes_vec);
        let rs_pub = SessionPublicKey::from_bytes(&rs_arr)?;

        // ss = DH(s, rs)
        let dh_ss = self.s_priv.diffie_hellman(&rs_pub);
        let (ck2, k2) = hkdf2(&self.ck, dh_ss.as_bytes())?;
        self.ck = ck2;
        self.k = Some(k2);
        self.n = 0;

        let enc_payload = &msg[80..];
        let payload = decrypt(
            &AeadKey::from_bytes(&k2),
            &AeadNonce::from_bytes(&nonce_bytes(self.n)),
            enc_payload,
            &self.h,
        )?;
        self.n += 1;
        mix_hash(&mut self.h, enc_payload);

        self.e_pub = Some(re_pub);
        self.rs_pub = Some(rs_pub);
        self.phase = HandshakePhase::Message1Processed;
        Ok(payload)
    }

    /// Responder message 2: `-> e, ee, se`
    pub fn write_message_2(&mut self, payload: &[u8]) -> Result<Vec<u8>> {
        if self.is_initiator || self.phase != HandshakePhase::Message1Processed {
            return Err(CryptoError::InvalidParameter(
                "Invalid state for msg2 write".into(),
            ));
        }
        let re_pub = self
            .e_pub
            .ok_or_else(|| CryptoError::Internal("Missing initiator ephemeral".into()))?;
        let rs_pub = self
            .rs_pub
            .ok_or_else(|| CryptoError::Internal("Missing initiator static".into()))?;

        let e_priv = SessionKeyPair::generate();
        let e_pub = e_priv.public_key();
        mix_hash(&mut self.h, e_pub.as_bytes());

        // ee = DH(e, re)
        let dh_ee = e_priv.diffie_hellman(&re_pub);
        let (ck1, _) = hkdf2(&self.ck, dh_ee.as_bytes())?;
        self.ck = ck1;

        // se = DH(e, rs)
        let dh_se = e_priv.diffie_hellman(&rs_pub);
        let (ck2, k) = hkdf2(&self.ck, dh_se.as_bytes())?;
        self.ck = ck2;
        self.k = Some(k);
        self.n = 0;

        let enc_payload = encrypt(
            &AeadKey::from_bytes(&k),
            &AeadNonce::from_bytes(&nonce_bytes(self.n)),
            payload,
            &self.h,
        )?;
        self.n += 1;
        mix_hash(&mut self.h, &enc_payload);

        self.e_priv = Some(e_priv);
        self.phase = HandshakePhase::Complete;

        let mut out = Vec::with_capacity(32 + enc_payload.len());
        out.extend_from_slice(e_pub.as_bytes());
        out.extend_from_slice(&enc_payload);
        Ok(out)
    }

    /// Initiator reads message 2: `<- e, ee, se`
    pub fn read_message_2(&mut self, msg: &[u8]) -> Result<Vec<u8>> {
        if !self.is_initiator || self.phase != HandshakePhase::Message1Processed {
            return Err(CryptoError::InvalidParameter(
                "Invalid state for msg2 read".into(),
            ));
        }
        if msg.len() < 32 + 16 {
            return Err(CryptoError::InvalidParameter(
                "Noise IK msg2 too short".into(),
            ));
        }
        let our_e = self
            .e_priv
            .as_ref()
            .ok_or_else(|| CryptoError::Internal("Missing local ephemeral".into()))?;

        let mut re_bytes = [0u8; 32];
        re_bytes.copy_from_slice(&msg[..32]);
        let re_pub = SessionPublicKey::from_bytes(&re_bytes)?;
        mix_hash(&mut self.h, re_pub.as_bytes());

        // ee = DH(e, re)
        let dh_ee = our_e.diffie_hellman(&re_pub);
        let (ck1, _) = hkdf2(&self.ck, dh_ee.as_bytes())?;
        self.ck = ck1;

        // se = DH(s, re)
        let dh_se = self.s_priv.diffie_hellman(&re_pub);
        let (ck2, k) = hkdf2(&self.ck, dh_se.as_bytes())?;
        self.ck = ck2;
        self.k = Some(k);
        self.n = 0;

        let enc_payload = &msg[32..];
        let payload = decrypt(
            &AeadKey::from_bytes(&k),
            &AeadNonce::from_bytes(&nonce_bytes(self.n)),
            enc_payload,
            &self.h,
        )?;
        self.n += 1;
        mix_hash(&mut self.h, enc_payload);

        self.phase = HandshakePhase::Complete;
        Ok(payload)
    }

    /// Complete handshake and derive directional transport keys.
    pub fn split(self) -> Result<TransportKeys> {
        if self.phase != HandshakePhase::Complete {
            return Err(CryptoError::KeyDerivation("Handshake not complete".into()));
        }
        let (k1, k2) = hkdf2(&self.ck, &[])?;
        let (tx_bytes, rx_bytes) = if self.is_initiator {
            (k1, k2)
        } else {
            (k2, k1)
        };
        Ok(TransportKeys {
            tx_key: AeadKey::from_bytes(&tx_bytes),
            rx_key: AeadKey::from_bytes(&rx_bytes),
            tx_nonce: 0,
            rx_nonce: 0,
        })
    }

    pub fn remote_static_key(&self) -> Option<SessionPublicKey> {
        self.rs_pub
    }

    pub fn handshake_hash(&self) -> [u8; 32] {
        self.h
    }
}

/// Transport keys derived from completed handshake
#[derive(Clone, Zeroize, zeroize::ZeroizeOnDrop)]
pub struct TransportKeys {
    pub tx_key: AeadKey,
    pub rx_key: AeadKey,
    pub tx_nonce: u64,
    pub rx_nonce: u64,
}

impl TransportKeys {
    pub fn encrypt(&mut self, plaintext: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
        let nonce = AeadNonce::from_bytes(&nonce_bytes(self.tx_nonce));
        self.tx_nonce += 1;
        encrypt(&self.tx_key, &nonce, plaintext, aad)
    }

    pub fn decrypt(&mut self, ciphertext: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
        let nonce = AeadNonce::from_bytes(&nonce_bytes(self.rx_nonce));
        self.rx_nonce += 1;
        decrypt(&self.rx_key, &nonce, ciphertext, aad)
    }
}

fn mix_hash(h: &mut [u8; 32], data: &[u8]) {
    let mut hasher = blake3::Hasher::new();
    hasher.update(h);
    hasher.update(data);
    *h = *hasher.finalize().as_bytes();
}

fn hkdf2(ck: &[u8; 32], input: &[u8]) -> Result<([u8; 32], [u8; 32])> {
    let hk = Hkdf::<Sha256>::new(Some(ck), input);
    let mut okm = [0u8; 64];
    hk.expand(b"oxide-noise-ik-v1", &mut okm)
        .map_err(|_| CryptoError::KeyDerivation("HKDF expand failed".into()))?;
    let mut new_ck = [0u8; 32];
    let mut k = [0u8; 32];
    new_ck.copy_from_slice(&okm[..32]);
    k.copy_from_slice(&okm[32..64]);
    Ok((new_ck, k))
}

fn nonce_bytes(n: u64) -> [u8; 12] {
    let mut bytes = [0u8; 12];
    bytes[..8].copy_from_slice(&n.to_le_bytes());
    bytes
}

/// Real Post-Quantum Hybrid Key Encapsulation (`X25519 || ML-KEM-768`)
pub mod pqc {
    use super::*;
    use ml_kem::{
        Ciphertext, EncapsulationKey, MlKem768,
        kem::{Decapsulate, Encapsulate, Kem, KeyExport},
    };
    use zeroize::{Zeroize, ZeroizeOnDrop};

    #[derive(Clone, Zeroize, ZeroizeOnDrop)]
    pub struct HybridSharedSecret {
        pub classical: SharedSecret,
        pub post_quantum: [u8; 32],
    }

    impl HybridSharedSecret {
        pub fn derive_keys(&self, salt: &[u8], info: &[u8], output_len: usize) -> Result<Vec<u8>> {
            let mut combined = [0u8; 64];
            combined[..32].copy_from_slice(self.classical.as_bytes());
            combined[32..].copy_from_slice(&self.post_quantum);

            let hk = Hkdf::<Sha256>::new(Some(salt), &combined);
            let mut okm = vec![0u8; output_len];
            let res = hk
                .expand(info, &mut okm)
                .map_err(|_| CryptoError::KeyDerivation("Hybrid HKDF expand failed".into()));
            combined.zeroize();
            res?;
            Ok(okm)
        }
    }

    /// Generate an ML-KEM-768 + X25519 hybrid keypair
    pub fn generate_hybrid_keypair() -> (
        SessionKeyPair,
        ml_kem::DecapsulationKey<MlKem768>,
        EncapsulationKey<MlKem768>,
    ) {
        let x25519 = SessionKeyPair::generate();
        let (dk, ek) = MlKem768::generate_keypair();
        (x25519, dk, ek)
    }

    /// Encapsulate hybrid secret to peer's X25519 public key + ML-KEM-768 encapsulation key
    pub fn encapsulate_hybrid(
        peer_x25519: &SessionPublicKey,
        peer_mlkem_ek: &EncapsulationKey<MlKem768>,
    ) -> (SessionPublicKey, Ciphertext<MlKem768>, HybridSharedSecret) {
        let eph = SessionKeyPair::generate();
        let eph_pub = eph.public_key();
        let classical = eph.diffie_hellman(peer_x25519);
        let (ct, pq_ss) = peer_mlkem_ek.encapsulate();
        let mut pq = [0u8; 32];
        pq.copy_from_slice(pq_ss.as_slice());
        (
            eph_pub,
            ct,
            HybridSharedSecret {
                classical,
                post_quantum: pq,
            },
        )
    }

    /// Decapsulate hybrid secret
    pub fn decapsulate_hybrid(
        our_x25519: &SessionKeyPair,
        our_mlkem_dk: &ml_kem::DecapsulationKey<MlKem768>,
        peer_eph_x25519: &SessionPublicKey,
        ct: &Ciphertext<MlKem768>,
    ) -> HybridSharedSecret {
        let classical = our_x25519.diffie_hellman(peer_eph_x25519);
        let pq_ss = our_mlkem_dk.decapsulate(ct);
        let mut pq = [0u8; 32];
        pq.copy_from_slice(pq_ss.as_slice());
        HybridSharedSecret {
            classical,
            post_quantum: pq,
        }
    }

    pub fn export_ek_bytes(ek: &EncapsulationKey<MlKem768>) -> Vec<u8> {
        ek.to_bytes().to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::DeviceIdentityKey;

    #[test]
    fn test_noise_ik_mutual_handshake_and_transport() {
        let init_static = SessionKeyPair::generate();
        let resp_static = SessionKeyPair::generate();
        let init_pub = init_static.public_key();
        let resp_pub = resp_static.public_key();

        let mut initiator = HandshakeState::initiator(init_static, resp_pub);
        let mut responder = HandshakeState::responder(resp_static);

        let msg1 = initiator.write_message_1(b"hello-resp").unwrap();
        let recv1 = responder.read_message_1(&msg1).unwrap();
        assert_eq!(recv1, b"hello-resp");
        assert_eq!(responder.remote_static_key(), Some(init_pub));

        let msg2 = responder.write_message_2(b"hello-init").unwrap();
        let recv2 = initiator.read_message_2(&msg2).unwrap();
        assert_eq!(recv2, b"hello-init");
        assert_eq!(initiator.handshake_hash(), responder.handshake_hash());

        let mut init_keys = initiator.split().unwrap();
        let mut resp_keys = responder.split().unwrap();

        let ct = init_keys.encrypt(b"secret-ip-packet", b"aad").unwrap();
        let pt = resp_keys.decrypt(&ct, b"aad").unwrap();
        assert_eq!(pt, b"secret-ip-packet");

        // Wrong AAD must fail decryption
        assert!(resp_keys.decrypt(&ct, b"wrong-aad").is_err());
    }

    #[test]
    fn test_noise_ik_tampered_msg1_rejected() {
        let init_static = SessionKeyPair::generate();
        let resp_static = SessionKeyPair::generate();
        let resp_pub = resp_static.public_key();

        let mut initiator = HandshakeState::initiator(init_static, resp_pub);
        let mut responder = HandshakeState::responder(resp_static);

        let mut msg1 = initiator.write_message_1(b"payload").unwrap();
        msg1[40] ^= 0xFF;
        assert!(responder.read_message_1(&msg1).is_err());
    }

    #[test]
    fn test_hybrid_ml_kem_768_key_agreement() {
        let (x_priv, dk, ek) = pqc::generate_hybrid_keypair();
        let x_pub = x_priv.public_key();
        let (eph_pub, ct, ss_sender) = pqc::encapsulate_hybrid(&x_pub, &ek);
        let ss_receiver = pqc::decapsulate_hybrid(&x_priv, &dk, &eph_pub, &ct);

        let k1 = ss_sender.derive_keys(b"salt", b"info", 32).unwrap();
        let k2 = ss_receiver.derive_keys(b"salt", b"info", 32).unwrap();
        assert_eq!(k1, k2);
        assert!(!pqc::export_ek_bytes(&ek).is_empty());
    }

    #[test]
    fn test_deterministic_node_id_binding() {
        let id = DeviceIdentityKey::generate();
        let n1 = id.public_key().derive_node_id();
        let n2 = id.public_key().derive_node_id();
        assert_eq!(n1, n2);
    }
}
