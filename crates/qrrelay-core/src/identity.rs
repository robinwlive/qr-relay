//! 设备身份：Ed25519 密钥对，公钥即身份，私钥不出设备。

use base64::{engine::general_purpose::STANDARD, Engine as _};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::Path;

#[derive(Serialize, Deserialize)]
struct Stored {
    device_id: String,
    name: String,
    secret_b64: String,
}

#[derive(Clone)]
pub struct DeviceIdentity {
    pub device_id: String,
    pub name: String,
    key: SigningKey,
}

impl DeviceIdentity {
    pub fn generate(name: &str) -> Self {
        let mut secret = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut secret);
        let key = SigningKey::from_bytes(&secret);
        let device_id = short_id(key.verifying_key().as_bytes());
        Self {
            device_id,
            name: name.to_string(),
            key,
        }
    }

    pub fn from_secret(name: &str, secret: &[u8]) -> io::Result<Self> {
        if secret.len() != 32 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "bad secret length",
            ));
        }
        let mut bytes = [0u8; 32];
        bytes.copy_from_slice(secret);
        let key = SigningKey::from_bytes(&bytes);
        Ok(Self {
            device_id: short_id(key.verifying_key().as_bytes()),
            name: name.to_string(),
            key,
        })
    }

    pub fn load_or_create(path: &Path, default_name: &str) -> io::Result<Self> {
        if path.exists() {
            let raw = fs::read(path)?;
            let st: Stored = serde_json::from_slice(&raw)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            let bytes = STANDARD
                .decode(&st.secret_b64)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            let mut id = Self::from_secret(&st.name, &bytes)?;
            id.device_id = st.device_id;
            Ok(id)
        } else {
            let id = Self::generate(default_name);
            id.save(path)?;
            Ok(id)
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let st = Stored {
            device_id: self.device_id.clone(),
            name: self.name.clone(),
            secret_b64: self.secret_b64(),
        };
        let data = serde_json::to_vec_pretty(&st).map_err(io::Error::other)?;
        fs::write(path, data)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    pub fn pubkey_b64(&self) -> String {
        STANDARD.encode(self.key.verifying_key().as_bytes())
    }

    pub fn secret_b64(&self) -> String {
        STANDARD.encode(self.key.to_bytes())
    }

    pub fn sign_b64(&self, msg: &[u8]) -> String {
        STANDARD.encode(self.key.sign(msg).to_bytes())
    }

    pub fn verify_b64(pubkey_b64: &str, msg: &[u8], sig_b64: &str) -> bool {
        let Ok(pk) = STANDARD.decode(pubkey_b64) else {
            return false;
        };
        let Ok(pk) = <[u8; 32]>::try_from(pk.as_slice()) else {
            return false;
        };
        let Ok(vk) = VerifyingKey::from_bytes(&pk) else {
            return false;
        };
        let Ok(sig) = STANDARD.decode(sig_b64) else {
            return false;
        };
        let Ok(sig) = Signature::from_slice(&sig) else {
            return false;
        };
        vk.verify_strict(msg, &sig).is_ok()
    }
}

/// 挑战签名的固定前缀，避免签名被挪用到别的协议。
pub fn auth_message(nonce: &str, device_id: &str) -> Vec<u8> {
    format!("qrrelay-auth-v1|{nonce}|{device_id}").into_bytes()
}

pub fn short_id(bytes: &[u8]) -> String {
    let d = Sha256::digest(bytes);
    hex::encode(&d[..6])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_and_verify() {
        let id = DeviceIdentity::generate("test");
        let msg = auth_message("abc", &id.device_id);
        let sig = id.sign_b64(&msg);
        assert!(DeviceIdentity::verify_b64(&id.pubkey_b64(), &msg, &sig));
        assert!(!DeviceIdentity::verify_b64(
            &id.pubkey_b64(),
            b"other",
            &sig
        ));
    }
}
