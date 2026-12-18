use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, OsRng},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use hkdf::Hkdf;
use rand::RngCore;
use secrecy::{ExposeSecret, SecretString};
use sha2::Sha256;
use thiserror::Error;
use zeroize::Zeroize;

#[derive(Debug, Error)]
pub enum CryptoBoxError {
    #[error("invalid app key material")]
    InvalidKey,
    #[error("encryption failed")]
    EncryptFailed,
    #[error("decryption failed")]
    DecryptFailed,
}

#[derive(Clone)]
pub struct CryptoBox {
    key: [u8; 32],
}

impl Drop for CryptoBox {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

impl CryptoBox {
    pub fn from_app_key(raw_key: &str) -> Result<Self, CryptoBoxError> {
        let mut ikm = decode_app_key_bytes(raw_key)?;
        let hk = Hkdf::<Sha256>::new(Some(b"cubeacon-telemetry-v1"), &ikm);
        ikm.zeroize();
        let mut okm = [0u8; 32];
        hk.expand(b"aes-256-gcm-db-secrets", &mut okm)
            .map_err(|_| CryptoBoxError::InvalidKey)?;
        Ok(Self { key: okm })
    }

    pub fn encrypt(&self, plaintext: &str) -> Result<String, CryptoBoxError> {
        if plaintext.is_empty() {
            return Ok(String::new());
        }
        let cipher =
            Aes256Gcm::new_from_slice(&self.key).map_err(|_| CryptoBoxError::InvalidKey)?;
        let mut nonce_bytes = [0u8; 12];
        OsRng.fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ciphertext = cipher
            .encrypt(nonce, plaintext.as_bytes())
            .map_err(|_| CryptoBoxError::EncryptFailed)?;

        let mut combined = Vec::with_capacity(12 + ciphertext.len());
        combined.extend_from_slice(&nonce_bytes);
        combined.extend_from_slice(&ciphertext);
        Ok(STANDARD.encode(combined))
    }

    pub fn decrypt(&self, encoded: &str) -> Result<SecretString, CryptoBoxError> {
        if encoded.is_empty() {
            return Ok(SecretString::from(String::new()));
        }
        let raw = STANDARD
            .decode(encoded)
            .map_err(|_| CryptoBoxError::DecryptFailed)?;
        if raw.len() < 13 {
            return Err(CryptoBoxError::DecryptFailed);
        }
        let (nonce_bytes, ciphertext) = raw.split_at(12);
        let cipher =
            Aes256Gcm::new_from_slice(&self.key).map_err(|_| CryptoBoxError::InvalidKey)?;
        let mut plain_bytes = cipher
            .decrypt(Nonce::from_slice(nonce_bytes), ciphertext)
            .map_err(|_| CryptoBoxError::DecryptFailed)?;
        let plain_str =
            String::from_utf8(plain_bytes.clone()).map_err(|_| CryptoBoxError::DecryptFailed)?;
        plain_bytes.zeroize();
        Ok(SecretString::from(plain_str))
    }

    pub fn decrypt_optional(
        &self,
        encoded: Option<&str>,
    ) -> Result<Option<SecretString>, CryptoBoxError> {
        match encoded {
            Some(s) if !s.is_empty() => self.decrypt(s).map(Some),
            _ => Ok(None),
        }
    }

    pub fn encrypt_secret(&self, secret: &SecretString) -> Result<String, CryptoBoxError> {
        self.encrypt(secret.expose_secret())
    }
}

fn decode_app_key_bytes(raw_key: &str) -> Result<Vec<u8>, CryptoBoxError> {
    let trimmed = raw_key.trim();
    if let Some(b64) = trimmed.strip_prefix("base64:") {
        let bytes = STANDARD
            .decode(b64)
            .map_err(|_| CryptoBoxError::InvalidKey)?;
        if bytes.len() < 16 {
            return Err(CryptoBoxError::InvalidKey);
        }
        return Ok(bytes);
    }
    if trimmed.len() < 16 {
        return Err(CryptoBoxError::InvalidKey);
    }
    Ok(trimmed.as_bytes().to_vec())
}
