//! 显示端本地状态：证书、身份、已配对设备、刷新令牌、一次性配对票据。

use crate::identity::DeviceIdentity;
use crate::proto::{PAIR_MODE_AUTO, PAIR_MODE_CODE};
use crate::tls::{sha256_hex, DisplayTls};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PairedDevice {
    pub device_id: String,
    pub name: String,
    pub pubkey: String,
    pub platform: String,
    pub paired_at: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PairingTicket {
    pub nonce: String,
    pub expires_at: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct RefreshToken {
    pub token_hash: String,
    pub created_at: i64,
    pub expires_at: i64,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct DisplayStore {
    pub display_id: String,
    pub name: String,
    pub display_pubkey: String,
    pub display_secret_b64: String,
    pub cert_b64: String,
    pub key_b64: String,
    pub fingerprint: String,
    /// 证书里已经写进 SAN 的 IP 列表；本机 IP 变化时重签证书。
    #[serde(default)]
    pub cert_ips: Vec<String>,
    pub devices: HashMap<String, PairedDevice>,
    pub tickets: HashMap<String, PairingTicket>,
    #[serde(default)]
    pub refresh: HashMap<String, Vec<RefreshToken>>,
    #[serde(default = "default_pairing_mode")]
    pub pairing_mode: String,
    #[serde(default)]
    pub pairing_code: String,
    #[serde(default)]
    pub pairing_code_expires_at: i64,
}

fn default_pairing_mode() -> String {
    PAIR_MODE_AUTO.to_string()
}

/// 本机所有非回环 IPv4（证书 SAN 用）。
fn local_ipv4s() -> Vec<std::net::IpAddr> {
    let mut ips = Vec::new();
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            if let std::net::IpAddr::V4(v4) = iface.ip() {
                if !v4.is_loopback() && !v4.is_link_local() {
                    ips.push(std::net::IpAddr::V4(v4));
                }
            }
        }
    }
    ips
}

/// 当前 IP 是否都已写进证书 SAN。
fn needs_cert_ips(store: &DisplayStore) -> bool {
    local_ipv4s()
        .iter()
        .any(|ip| !store.cert_ips.contains(&ip.to_string()))
}

/// 重签 TLS 证书：保留旧 IP，追加当前 IP，并更新指纹与存储字段。
fn regenerate_tls(store: &mut DisplayStore) {
    let mut ips = local_ipv4s();
    for s in &store.cert_ips {
        if let Ok(ip) = s.parse::<std::net::IpAddr>() {
            if !ips.contains(&ip) {
                ips.push(ip);
            }
        }
    }
    if let Ok(tls) = DisplayTls::generate_with_ips(&ips) {
        store.cert_b64 = STANDARD.encode(&tls.cert_der);
        store.key_b64 = STANDARD.encode(&tls.key_der);
        store.fingerprint = tls.fingerprint;
        store.cert_ips = ips.iter().map(|ip| ip.to_string()).collect();
    }
}

impl DisplayStore {
    pub fn load_or_create(dir: &Path) -> io::Result<Self> {
        let path = dir.join("display.json");
        if path.exists() {
            let raw = fs::read(&path)?;
            let mut store: DisplayStore = serde_json::from_slice(&raw)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            if store.cert_b64.is_empty() || store.key_b64.is_empty() || needs_cert_ips(&store) {
                regenerate_tls(&mut store);
            }
            if store.pairing_mode != PAIR_MODE_CODE {
                store.pairing_mode = PAIR_MODE_AUTO.to_string();
            }
            if store.pairing_code_expires_at < now_secs() {
                store.rotate_code(300);
            }
            store.save(dir)?;
            Ok(store)
        } else {
            fs::create_dir_all(dir)?;
            let store = Self::new()?;
            store.save(dir)?;
            Ok(store)
        }
    }

    pub fn new() -> io::Result<Self> {
        let ips = local_ipv4s();
        let tls = DisplayTls::generate_with_ips(&ips).map_err(io::Error::other)?;
        let cert_ips: Vec<String> = ips.iter().map(|ip| ip.to_string()).collect();
        let name = hostname();
        let identity = DeviceIdentity::generate(&name);
        let mut store = Self {
            display_id: identity.device_id.clone(),
            name,
            display_pubkey: identity.pubkey_b64(),
            display_secret_b64: identity.secret_b64(),
            cert_b64: STANDARD.encode(&tls.cert_der),
            key_b64: STANDARD.encode(&tls.key_der),
            fingerprint: tls.fingerprint,
            cert_ips,
            devices: HashMap::new(),
            tickets: HashMap::new(),
            refresh: HashMap::new(),
            pairing_mode: PAIR_MODE_AUTO.to_string(),
            pairing_code: String::new(),
            pairing_code_expires_at: 0,
        };
        store.rotate_code(300);
        Ok(store)
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let path = dir.join("display.json");
        let tmp = dir.join("display.json.tmp");
        let data = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        fs::write(&tmp, data)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }
        fs::rename(&tmp, &path)?;
        Ok(())
    }

    pub fn tls(&self) -> io::Result<DisplayTls> {
        let cert = STANDARD
            .decode(&self.cert_b64)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let key = STANDARD
            .decode(&self.key_b64)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        Ok(DisplayTls::from_store(cert, key))
    }

    pub fn issue_ticket(&mut self, ttl_secs: i64) -> PairingTicket {
        let ticket = PairingTicket {
            nonce: random_hex(16),
            expires_at: now_secs() + ttl_secs,
        };
        self.tickets.insert(ticket.nonce.clone(), ticket.clone());
        ticket
    }

    /// 一次性消费：用过即删，过期也算失败。
    pub fn consume_ticket(&mut self, nonce: &str) -> bool {
        let Some(ticket) = self.tickets.remove(nonce) else {
            return false;
        };
        ticket.expires_at > now_secs()
    }

    pub fn rotate_code(&mut self, ttl_secs: i64) -> String {
        let code = format!("{:06}", rand::thread_rng().gen_range(0..1_000_000u32));
        self.pairing_code = code.clone();
        self.pairing_code_expires_at = now_secs() + ttl_secs;
        code
    }

    pub fn check_code(&self, code: &str) -> bool {
        if self.pairing_code_expires_at <= now_secs() || self.pairing_code.is_empty() {
            return false;
        }
        constant_time_eq(self.pairing_code.as_bytes(), code.as_bytes())
    }

    pub fn issue_refresh(&mut self, device_id: &str, ttl_secs: i64) -> (String, i64) {
        let token = random_hex(32);
        let token_hash = sha256_hex(token.as_bytes());
        let expires_at = now_secs() + ttl_secs;
        let list = self.refresh.entry(device_id.to_string()).or_default();
        list.push(RefreshToken {
            token_hash,
            created_at: now_secs(),
            expires_at,
        });
        while list.len() > 3 {
            list.remove(0);
        }
        (token, expires_at)
    }

    /// 校验并轮换刷新令牌：旧令牌立即失效。
    pub fn rotate_refresh(
        &mut self,
        device_id: &str,
        token: &str,
        ttl_secs: i64,
    ) -> Option<(String, i64)> {
        let hash = sha256_hex(token.as_bytes());
        {
            let list = self.refresh.get_mut(device_id)?;
            let idx = list
                .iter()
                .position(|t| t.token_hash == hash && t.expires_at > now_secs())?;
            list.remove(idx);
        }
        Some(self.issue_refresh(device_id, ttl_secs))
    }

    pub fn revoke(&mut self, device_id: &str) {
        self.devices.remove(device_id);
        self.refresh.remove(device_id);
        self.tickets.clear();
    }

    pub fn paired_count(&self) -> usize {
        self.devices.len()
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn hostname() -> String {
    std::process::Command::new("hostname")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().trim_end_matches(".local").to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "QR Relay".to_string())
}

pub fn random_hex(bytes: usize) -> String {
    use rand::RngCore;
    let mut buf = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    hex::encode(buf)
}
