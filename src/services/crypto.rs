use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{Context, Result, bail};
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;

const NONCE_LEN: usize = 12;

#[derive(Clone)]
pub struct CryptoService {
    key: [u8; 32],
}

impl CryptoService {
    pub fn new(key: [u8; 32]) -> Self {
        Self { key }
    }

    /// Encrypts plaintext using AES-256-GCM with a random 96-bit nonce prepended to ciphertext.
    pub fn encrypt(&self, plaintext: &str) -> Result<Vec<u8>> {
        let cipher = Aes256Gcm::new_from_slice(&self.key).context("Invalid AES-256 key")?;
        let mut nonce_bytes = [0u8; NONCE_LEN];
        rand::rng().fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);

        let ciphertext = cipher
            .encrypt(nonce, plaintext.as_bytes())
            .map_err(|e| anyhow::anyhow!("AES-256-GCM encryption failed: {}", e))?;

        let mut out = Vec::with_capacity(NONCE_LEN + ciphertext.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    /// Decrypts a blob formatted as `[12-byte nonce][ciphertext+tag]`.
    pub fn decrypt(&self, blob: &[u8]) -> Result<String> {
        if blob.len() <= NONCE_LEN {
            bail!("Encrypted payload is too short");
        }
        let cipher = Aes256Gcm::new_from_slice(&self.key).context("Invalid AES-256 key")?;
        let (nonce_bytes, ciphertext) = blob.split_at(NONCE_LEN);
        let nonce = Nonce::from_slice(nonce_bytes);

        let plaintext = cipher
            .decrypt(nonce, ciphertext)
            .map_err(|_| anyhow::anyhow!("AES-256-GCM decryption failed (invalid key or tampered data)"))?;

        String::from_utf8(plaintext).context("Decrypted secret is not valid UTF-8")
    }
}

/// Generates a 32-byte cryptographically secure random hex webhook token.
pub fn generate_webhook_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Computes hex-encoded SHA-256 digest of a webhook token for at-rest verification.
pub fn hash_token(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

/// Constant-time verification of a bearer token against its stored SHA-256 hex digest.
pub fn verify_bearer_token(provided_token: &str, expected_hash_hex: &str) -> bool {
    let computed_hash = hash_token(provided_token);
    computed_hash
        .as_bytes()
        .ct_eq(expected_hash_hex.as_bytes())
        .into()
}

/// Constant-time verification of an HMAC-SHA256 webhook signature (`sha256=<hex>` or `<hex>`).
pub fn verify_hmac_signature(secret: &str, body: &[u8], signature_header: &str) -> bool {
    let sig_hex = signature_header
        .trim()
        .strip_prefix("sha256=")
        .unwrap_or(signature_header.trim());
    let Ok(provided_sig) = hex::decode(sig_hex) else {
        return false;
    };
    let Ok(mut mac) = <HmacSha256 as Mac>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(body);
    let expected = mac.finalize().into_bytes();
    expected.as_slice().ct_eq(provided_sig.as_slice()).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_aes_256_gcm_roundtrip() {
        let key = [0x42u8; 32];
        let crypto = CryptoService::new(key);

        let secret = "ghp_superSecretToken123!@#\nmultiline=ok";
        let encrypted1 = crypto.encrypt(secret).expect("encrypt 1");
        let encrypted2 = crypto.encrypt(secret).expect("encrypt 2");

        // Random nonce ensures distinct ciphertexts for identical plaintexts
        assert_ne!(encrypted1, encrypted2);
        assert_eq!(crypto.decrypt(&encrypted1).expect("decrypt 1"), secret);
        assert_eq!(crypto.decrypt(&encrypted2).expect("decrypt 2"), secret);
    }

    #[test]
    fn test_aes_256_gcm_rejects_wrong_key_and_tampering() {
        let crypto_a = CryptoService::new([0x11u8; 32]);
        let crypto_b = CryptoService::new([0x22u8; 32]);

        let mut encrypted = crypto_a.encrypt("APP_KEY=base64:abc").unwrap();
        assert!(crypto_b.decrypt(&encrypted).is_err());

        // Flip a bit in the ciphertext
        let last = encrypted.len() - 1;
        encrypted[last] ^= 0xFF;
        assert!(crypto_a.decrypt(&encrypted).is_err());
    }

    #[test]
    fn test_bearer_and_hmac_verification() {
        let token = generate_webhook_token();
        let digest = hash_token(&token);
        assert!(verify_bearer_token(&token, &digest));
        assert!(!verify_bearer_token("wrong-token", &digest));

        let payload = br#"{"image_tag":"sha-1234"}"#;
        let mut mac = <HmacSha256 as Mac>::new_from_slice(token.as_bytes()).unwrap();
        mac.update(payload);
        let sig = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));
        assert!(verify_hmac_signature(&token, payload, &sig));
        assert!(!verify_hmac_signature(&token, payload, "sha256=deadbeef"));
    }
}
