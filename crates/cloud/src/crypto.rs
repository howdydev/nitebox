//! End-to-end encryption of synced data.
//!
//! Blob format: `NB1` + 24-byte nonce + XChaCha20-Poly1305 ciphertext of
//! the deflate-compressed data. The blob's kind is the associated data, so
//! a blob can't be swapped for another kind.

use std::io::{Read, Write};

use base64::Engine;
use chacha20poly1305::aead::rand_core::RngCore;
use chacha20poly1305::aead::{Aead, AeadCore, KeyInit, OsRng, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use sha2::{Digest, Sha256};

use crate::{Error, Result};

const MAGIC: &[u8] = b"NB1";
const NONCE: usize = 24;
/// Recovery key alphabet: no 0/O, 1/I/L, U.
const ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";

fn seal(key: &[u8; 32], aad: &[u8], plain: &[u8]) -> Vec<u8> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
    let ct = cipher
        .encrypt(&nonce, Payload { msg: plain, aad })
        .expect("encryption can't fail");
    let mut out = Vec::with_capacity(MAGIC.len() + NONCE + ct.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    out
}

fn open(key: &[u8; 32], aad: &[u8], blob: &[u8]) -> Option<Vec<u8>> {
    let rest = blob.strip_prefix(MAGIC)?;
    if rest.len() < NONCE {
        return None;
    }
    let (nonce, ct) = rest.split_at(NONCE);
    XChaCha20Poly1305::new(key.into())
        .decrypt(XNonce::from_slice(nonce), Payload { msg: ct, aad })
        .ok()
}

/// The key all of an account's data is encrypted with. Made on the first
/// device that signs in; never sent to the server unwrapped.
#[derive(Clone, PartialEq, Eq)]
pub struct AccountKey([u8; 32]);

impl std::fmt::Debug for AccountKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AccountKey(..)")
    }
}

impl AccountKey {
    pub fn generate() -> Self {
        let mut k = [0u8; 32];
        OsRng.fill_bytes(&mut k);
        Self(k)
    }

    /// For the OS credential store.
    pub fn to_base64(&self) -> String {
        base64::engine::general_purpose::STANDARD.encode(self.0)
    }

    pub fn from_base64(s: &str) -> Option<Self> {
        let v = base64::engine::general_purpose::STANDARD
            .decode(s.trim())
            .ok()?;
        Some(Self(v.try_into().ok()?))
    }

    /// Compress and encrypt a blob of `kind`.
    pub fn encrypt(&self, kind: &str, plain: &[u8]) -> Vec<u8> {
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(plain).expect("in memory");
        let packed = z.finish().expect("in memory");
        seal(&self.0, kind.as_bytes(), &packed)
    }

    pub fn decrypt(&self, kind: &str, blob: &[u8]) -> Result<Vec<u8>> {
        let packed = open(&self.0, kind.as_bytes(), blob).ok_or(Error::Decrypt)?;
        let mut out = Vec::new();
        flate2::read::DeflateDecoder::new(&packed[..])
            .take(64 * 1024 * 1024)
            .read_to_end(&mut out)
            .map_err(|_| Error::Decrypt)?;
        Ok(out)
    }

    /// The account key wrapped by the password (the `keys_pw` blob).
    pub fn wrap_pw(&self, pw: &PasswordKeys) -> Vec<u8> {
        seal(&pw.wrap, b"keys_pw", &self.0)
    }

    pub fn unwrap_pw(blob: &[u8], pw: &PasswordKeys) -> Result<Self> {
        let raw = open(&pw.wrap, b"keys_pw", blob).ok_or(Error::Decrypt)?;
        Ok(Self(raw.try_into().map_err(|_| Error::Decrypt)?))
    }

    /// The account key wrapped by the recovery key (the `keys` blob).
    pub fn wrap(&self, recovery: &RecoveryKey) -> Vec<u8> {
        seal(&recovery.wrapping_key(), b"keys", &self.0)
    }

    pub fn unwrap(blob: &[u8], recovery: &RecoveryKey) -> Result<Self> {
        let raw = open(&recovery.wrapping_key(), b"keys", blob).ok_or(Error::WrongRecoveryKey)?;
        Ok(Self(raw.try_into().map_err(|_| Error::WrongRecoveryKey)?))
    }
}

/// Keys stretched from the password on the device (Argon2id, salted with
/// the email). The first half signs in (sent as `auth_key`); the second
/// unlocks the account key and never leaves the device.
pub struct PasswordKeys {
    pub auth_key: String,
    wrap: [u8; 32],
}

impl PasswordKeys {
    pub const MIN_LEN: usize = 8;

    pub fn derive(email: &str, password: &str) -> Self {
        let email = email.trim().to_lowercase();
        let salt: [u8; 32] = Sha256::digest(format!("nitebox-password-v1:{email}")).into();
        let params = argon2::Params::new(64 * 1024, 3, 1, Some(64)).expect("valid params");
        let mut out = [0u8; 64];
        argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
            .hash_password_into(password.as_bytes(), &salt, &mut out)
            .expect("argon2");
        let auth_key = out[..32].iter().map(|b| format!("{b:02x}")).collect();
        let mut wrap = [0u8; 32];
        wrap.copy_from_slice(&out[32..]);
        Self { auth_key, wrap }
    }
}

/// A one-off key pair a new device (a TV) makes when signing in with a
/// code: the signed-in device seals the account key to its public half.
pub struct DeviceKey(crypto_box::SecretKey);

impl DeviceKey {
    pub fn generate() -> Self {
        Self(crypto_box::SecretKey::generate(&mut OsRng))
    }

    pub fn public_base64(&self) -> String {
        base64::engine::general_purpose::STANDARD.encode(self.0.public_key().as_bytes())
    }

    pub fn open(&self, sealed_base64: &str) -> Result<AccountKey> {
        let ct = base64::engine::general_purpose::STANDARD
            .decode(sealed_base64.trim())
            .map_err(|_| Error::Decrypt)?;
        let raw = self.0.unseal(&ct).map_err(|_| Error::Decrypt)?;
        Ok(AccountKey(raw.try_into().map_err(|_| Error::Decrypt)?))
    }
}

impl AccountKey {
    /// Seal this key to a new device's public key (base64).
    pub fn seal_for(&self, public_base64: &str) -> Result<String> {
        let b64 = base64::engine::general_purpose::STANDARD;
        let pk: [u8; 32] = b64
            .decode(public_base64.trim())
            .ok()
            .and_then(|v| v.try_into().ok())
            .ok_or(Error::Decrypt)?;
        let ct = crypto_box::PublicKey::from(pk)
            .seal(&mut OsRng, &self.0)
            .map_err(|_| Error::Decrypt)?;
        Ok(b64.encode(ct))
    }
}

/// 30 random symbols (about 146 bits) shown once as `XXXXX-XXXXX-...` (6 groups of 5). The
/// user saves it to set up a new device or recover the account.
#[derive(Clone, PartialEq, Eq)]
pub struct RecoveryKey([u8; 30]);

impl RecoveryKey {
    pub fn generate() -> Self {
        let mut k = [0u8; 30];
        OsRng.fill_bytes(&mut k);
        for b in &mut k {
            // A slight modulo bias; about 146 bits of entropy remain.
            *b = ALPHABET[(*b as usize) % ALPHABET.len()];
        }
        Self(k)
    }

    /// Accepts any case, spaces and dashes.
    pub fn parse(s: &str) -> Option<Self> {
        let chars: Vec<u8> = s
            .bytes()
            .filter(|b| !matches!(b, b'-' | b' ' | b'\t'))
            .map(|b| b.to_ascii_uppercase())
            .collect();
        if chars.len() != 30 || !chars.iter().all(|c| ALPHABET.contains(c)) {
            return None;
        }
        Some(Self(chars.try_into().ok()?))
    }

    pub fn display(&self) -> String {
        self.0
            .chunks(5)
            .map(|c| std::str::from_utf8(c).expect("ascii"))
            .collect::<Vec<_>>()
            .join("-")
    }

    fn wrapping_key(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"nitebox-recovery-v1");
        h.update(self.0);
        h.finalize().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let k = AccountKey::generate();
        let blob = k.encrypt("library", b"hello hello hello");
        assert_eq!(k.decrypt("library", &blob).unwrap(), b"hello hello hello");
        assert!(k.decrypt("settings", &blob).is_err(), "kind is bound");
        assert!(AccountKey::generate().decrypt("library", &blob).is_err());
        assert_eq!(AccountKey::from_base64(&k.to_base64()), Some(k));
    }

    #[test]
    fn seal_to_device() {
        let k = AccountKey::generate();
        let tv = DeviceKey::generate();
        let sealed = k.seal_for(&tv.public_base64()).unwrap();
        assert_eq!(tv.open(&sealed).unwrap(), k);
        assert!(DeviceKey::generate().open(&sealed).is_err());
    }

    #[test]
    fn password() {
        let a = PasswordKeys::derive("A@b.co ", "hunter22");
        let b = PasswordKeys::derive("a@b.co", "hunter22");
        assert_eq!(a.auth_key, b.auth_key);
        assert_eq!(a.auth_key.len(), 64);
        let k = AccountKey::generate();
        assert_eq!(AccountKey::unwrap_pw(&k.wrap_pw(&a), &b).unwrap(), k);
        assert!(
            AccountKey::unwrap_pw(&k.wrap_pw(&a), &PasswordKeys::derive("a@b.co", "other"))
                .is_err()
        );
    }

    #[test]
    fn recovery() {
        let k = AccountKey::generate();
        let r = RecoveryKey::generate();
        let shown = r.display();
        assert_eq!(shown.len(), 35);
        let typed = RecoveryKey::parse(&shown.to_lowercase().replace('-', " ")).unwrap();
        assert_eq!(AccountKey::unwrap(&k.wrap(&r), &typed).unwrap(), k);
        assert!(AccountKey::unwrap(&k.wrap(&r), &RecoveryKey::generate()).is_err());
        assert!(RecoveryKey::parse("nope").is_none());
    }
}
