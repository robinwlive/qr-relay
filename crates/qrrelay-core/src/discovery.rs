//! 显示端发现：mDNS 主通道 + UDP 广播兜底。
//!
//! 手机端两种都能用：鸿蒙侧 `@ohos.net.mdns` 走 mDNS，UDP 广播走 `@ohos.net.socket`。
//! UDP 协议是纯文本，方便抓包和手写测试：
//!   手机 -> 广播 `QRRELAY/1 DISCOVER`
//!   显示 -> 单播 `QRRELAY/1 OFFER {json}`

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::time::{timeout, Instant};

pub const DISCOVERY_PORT: u16 = 47655;
pub const DISCOVER_MAGIC: &[u8] = b"QRRELAY/1 DISCOVER";
const OFFER_PREFIX: &str = "QRRELAY/1 OFFER ";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Offer {
    pub v: u32,
    pub id: String,
    pub name: String,
    pub port: u16,
    pub fp: String,
    pub pairing: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// 显示端 TLS 证书（PEM）。手机端首次连接时用作 CA，配合二维码/发现信息里的指纹做信任锚。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cert: Option<String>,
}

pub async fn serve_udp(offer: Arc<RwLock<Offer>>) -> std::io::Result<()> {
    let sock = UdpSocket::bind(("0.0.0.0", DISCOVERY_PORT)).await?;
    sock.set_broadcast(true)?;
    let mut buf = [0u8; 1024];
    loop {
        let (n, peer) = sock.recv_from(&mut buf).await?;
        if &buf[..n] == DISCOVER_MAGIC {
            let current = offer.read().unwrap().clone();
            let body = serde_json::to_string(&current).unwrap_or_default();
            let msg = format!("{OFFER_PREFIX}{body}");
            let _ = sock.send_to(msg.as_bytes(), peer).await;
        }
    }
}

pub async fn discover_udp(timeout_ms: u64) -> Vec<Offer> {
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0").await else {
        return vec![];
    };
    let _ = sock.set_broadcast(true);
    // 广播地址和回环各发一次：同一台机器上跑模拟器时也能发现。
    for target in ["255.255.255.255:47655", "127.0.0.1:47655"] {
        let _ = sock.send_to(DISCOVER_MAGIC, target).await;
    }
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut out = Vec::new();
    let mut buf = [0u8; 2048];
    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let remaining = deadline - now;
        match timeout(remaining, sock.recv_from(&mut buf)).await {
            Ok(Ok((n, peer))) => {
                let text = String::from_utf8_lossy(&buf[..n]);
                if let Some(json) = text.strip_prefix(OFFER_PREFIX) {
                    if let Ok(mut offer) = serde_json::from_str::<Offer>(json) {
                        if offer.host.is_none() {
                            offer.host = Some(peer.ip().to_string());
                        }
                        out.push(offer);
                    }
                }
            }
            _ => break,
        }
    }
    out
}

/// 注册 mDNS 服务。返回的 ServiceDaemon 必须一直活着，drop 就注销了。
pub fn advertise_mdns(offer: &Offer, ip: Ipv4Addr) -> Option<mdns_sd::ServiceDaemon> {
    let mdns = mdns_sd::ServiceDaemon::new().ok()?;
    let host = format!("qrrelay-{}.local.", offer.id);
    let instance = sanitize_instance(&offer.name);
    let mut props = HashMap::new();
    props.insert("v".to_string(), offer.v.to_string());
    props.insert("id".to_string(), offer.id.clone());
    props.insert("name".to_string(), offer.name.clone());
    props.insert("port".to_string(), offer.port.to_string());
    props.insert("fp".to_string(), offer.fp.clone());
    props.insert("pairing".to_string(), offer.pairing.clone());
    let info = mdns_sd::ServiceInfo::new(
        "_qrrelay._tcp.local.",
        &instance,
        &host,
        ip.to_string(),
        offer.port,
        Some(props),
    )
    .ok()?;
    mdns.register(info).ok()?;
    Some(mdns)
}

pub async fn discover_mdns(timeout_ms: u64) -> Vec<Offer> {
    tokio::task::spawn_blocking(move || discover_mdns_blocking(timeout_ms))
        .await
        .unwrap_or_default()
}

fn discover_mdns_blocking(timeout_ms: u64) -> Vec<Offer> {
    let Ok(mdns) = mdns_sd::ServiceDaemon::new() else {
        return vec![];
    };
    let Ok(receiver) = mdns.browse("_qrrelay._tcp.local.") else {
        return vec![];
    };
    let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms);
    let mut out = Vec::new();
    loop {
        let now = std::time::Instant::now();
        if now >= deadline {
            break;
        }
        match receiver.recv_timeout(deadline - now) {
            Ok(mdns_sd::ServiceEvent::ServiceResolved(info)) => {
                let Some(id) = info.get_property_val_str("id").map(|s| s.to_string()) else {
                    continue;
                };
                let Some(fp) = info.get_property_val_str("fp").map(|s| s.to_string()) else {
                    continue;
                };
                let port = info
                    .get_property_val_str("port")
                    .and_then(|p| p.parse().ok())
                    .unwrap_or(47653);
                let host = info.get_addresses().iter().next().map(|a| a.to_string());
                out.push(Offer {
                    v: 1,
                    id,
                    name: info
                        .get_property_val_str("name")
                        .unwrap_or_default()
                        .to_string(),
                    port,
                    fp,
                    pairing: info
                        .get_property_val_str("pairing")
                        .unwrap_or("auto")
                        .to_string(),
                    host,
                    cert: None,
                });
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    out
}

pub async fn discover(timeout_ms: u64) -> Vec<Offer> {
    let (udp, mdns) = tokio::join!(discover_udp(timeout_ms), discover_mdns(timeout_ms));
    let mut out = udp;
    for offer in mdns {
        if !out.iter().any(|o| o.id == offer.id) {
            out.push(offer);
        }
    }
    out
}

fn sanitize_instance(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "q r relay".replace(' ', "-")
    } else {
        trimmed
    }
}
