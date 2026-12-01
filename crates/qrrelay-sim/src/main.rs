//! qrrelay-sim — 手机端（发送端）的命令行模拟器。
//!
//! 用来在真机 App 之前验证整条链路。实现的是与鸿蒙端完全相同的协议：
//! 发现 -> 配对 -> 鉴权（会话票据 / 刷新令牌 / 挑战签名）-> 发送画面。
//!
//! 常用：
//!   qrrelay-sim discover
//!   qrrelay-sim pair --discover
//!   qrrelay-sim send --file shot.png
//!   qrrelay-sim watch --dir ~/Desktop/shots

use qrrelay_core::discovery::{self, Offer};
use qrrelay_core::{
    auth_message, connect_pinned, decode_and_crop, now_ms, now_secs, random_hex, read_json,
    write_binary, write_json, ClientMsg, DeviceIdentity, ServerMsg,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tokio::io::split;
use tokio::net::TcpStream;

type Stream = tokio_rustls::client::TlsStream<TcpStream>;
type Conn = (tokio::io::ReadHalf<Stream>, tokio::io::WriteHalf<Stream>);

#[derive(Serialize, Deserialize, Default)]
struct SimState {
    #[serde(default)]
    displays: HashMap<String, PairedDisplay>,
}

#[derive(Serialize, Deserialize, Clone)]
struct PairedDisplay {
    id: String,
    name: String,
    host: String,
    port: u16,
    fp: String,
    device_id: String,
    #[serde(default)]
    refresh_token: String,
    #[serde(default)]
    refresh_expires_at: i64,
    #[serde(default)]
    last_used: i64,
    #[serde(default)]
    session_ticket: String,
    #[serde(default)]
    session_expires_at: i64,
}

#[derive(Serialize, Deserialize)]
struct QueuedFrame {
    display_id: String,
    mime: String,
    ttl: i64,
    cropped: bool,
    created_at: i64,
}

#[tokio::main]
async fn main() -> Result<(), String> {
    let (positional, flags) = collect();
    let command = positional.first().map(|s| s.as_str()).unwrap_or("help");
    match command {
        "discover" => {
            let timeout = flag(&flags, "timeout")
                .and_then(|v| v.parse().ok())
                .unwrap_or(2000u64);
            let offers = discovery::discover(timeout).await;
            if offers.is_empty() {
                println!("没有发现显示端。确认 qrrelayd 在跑、同一 Wi-Fi，或直接用 --uri 配对。");
            }
            for offer in offers {
                if flags.contains_key("json") {
                    println!("{}", serde_json::to_string(&offer).unwrap_or_default());
                } else {
                    println!(
                        "{}  {}  {}:{}  模式 {}  指纹 {}…",
                        offer.id,
                        offer.name,
                        offer.host.clone().unwrap_or_else(|| "?".into()),
                        offer.port,
                        offer.pairing,
                        &offer.fp[..12.min(offer.fp.len())]
                    );
                }
            }
        }
        "pair" => {
            pair(&flags).await?;
        }
        "send" => {
            let file = flag(&flags, "file").ok_or("缺少 --file")?;
            let ttl = flag(&flags, "ttl")
                .and_then(|v| v.parse().ok())
                .unwrap_or(120i64);
            let cropped = flags.contains_key("cropped");
            let probe = flags.contains_key("probe");
            let display_id = flag(&flags, "display");
            send_file_command(Path::new(&file), display_id.as_deref(), ttl, cropped, probe).await?;
        }
        "decode" => {
            let path = flag(&flags, "file").ok_or("缺少 --file")?;
            let bytes = std::fs::read(&path).map_err(|e| format!("读文件失败：{e}"))?;
            match decode_and_crop(&bytes).map_err(|e| e.to_string())? {
                Some(crop) => println!("{}  {}x{}", crop.text, crop.width, crop.height),
                None => println!("没有识别到二维码"),
            }
        }
        "watch" => {
            let dir = flag(&flags, "dir").ok_or("缺少 --dir")?;
            let ttl = flag(&flags, "ttl")
                .and_then(|v| v.parse().ok())
                .unwrap_or(120i64);
            let cropped = flags.contains_key("cropped");
            let display_id = flag(&flags, "display");
            watch(Path::new(&dir), display_id.as_deref(), ttl, cropped).await?;
        }
        "flush" => {
            flush_queue().await?;
        }
        "show" => {
            let state = load_state()?;
            if state.displays.is_empty() {
                println!("还没有配对的显示端");
            }
            for d in state.displays.values() {
                println!(
                    "{}  {}  {}:{}  刷新令牌{}",
                    d.id,
                    d.name,
                    d.host,
                    d.port,
                    if d.refresh_expires_at > now_secs() {
                        format!("有效至 {}", fmt_ts(d.refresh_expires_at))
                    } else {
                        "已过期".to_string()
                    }
                );
            }
        }
        _ => {
            println!(
                "qrrelay-sim — 手机端协议模拟器\n\
                 \n\
                 discover   [--timeout 2000] [--json]
            decode     --file <png|jpg>\n\
                 pair       [--uri qrrelay://pair?...] [--discover] [--id <display_id>] [--code 123456]\n\
                 send       --file <png|jpg> [--display <id>] [--ttl 120] [--cropped]\n\
                 watch      --dir <截图目录> [--display <id>] [--ttl 120] [--cropped]\n\
                 flush      重发离线队列\n\
                 show       查看已配对显示端\n"
            );
        }
    }
    Ok(())
}

async fn pair(flags: &HashMap<String, String>) -> Result<(), String> {
    let identity = load_identity()?;
    let (host, port, fp, nonce, mode) = if let Some(uri) = flag(flags, "uri") {
        parse_pair_uri(&uri)?
    } else {
        let timeout = flag(flags, "timeout")
            .and_then(|v| v.parse().ok())
            .unwrap_or(2500u64);
        let id = flag(flags, "id");
        let offers = discovery::discover(timeout).await;
        let offer: Offer = match id {
            Some(id) => offers
                .into_iter()
                .find(|o| o.id == id)
                .ok_or_else(|| format!("没发现 id={id} 的显示端"))?,
            None => offers
                .into_iter()
                .next()
                .ok_or("没有发现显示端，确认同一 Wi-Fi 或改用 --uri")?,
        };
        (
            offer
                .host
                .clone()
                .ok_or("显示端广播里没有地址，请用 --uri")?,
            offer.port,
            offer.fp,
            None,
            offer.pairing,
        )
    };

    let code = flag(flags, "code");
    if mode == "code" && code.is_none() && nonce.is_none() {
        return Err("显示端是配对码模式，请加 --code 123456".into());
    }
    if flags.contains_key("discover") && nonce.is_some() {
        // 用发现结果时通常不带 nonce，这里只是兼容
    }

    eprintln!("[pair] 连接 {host}:{port} 指纹 {}", &fp[..12]);
    let stream = tokio::time::timeout(
        std::time::Duration::from_secs(8),
        connect_pinned(&host, port, &fp),
    )
    .await
    .map_err(|_| format!("连接 {host}:{port} 超时（TCP/TLS 握手未完成）"))?
    .map_err(|e| format!("连接显示端失败：{e}"))?;
    eprintln!("[pair] TLS 已建立");
    let (mut r, mut w) = split(stream);
    write_json(
        &mut w,
        &ClientMsg::Pair {
            v: 1,
            device_id: identity.device_id.clone(),
            name: identity.name.clone(),
            pubkey: identity.pubkey_b64(),
            platform: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
            code,
            nonce,
        },
    )
    .await
    .map_err(|e| e.to_string())?;
    eprintln!("[pair] 已发送 Pair，等回复");
    let reply: ServerMsg =
        tokio::time::timeout(std::time::Duration::from_secs(8), read_json(&mut r))
            .await
            .map_err(|_| "等待配对回复超时".to_string())?
            .map_err(|e| e.to_string())?;
    eprintln!("[pair] 收到回复");
    match reply {
        ServerMsg::PairOk {
            display_id,
            name,
            refresh_token,
            refresh_expires_at,
            ..
        } => {
            let mut state = load_state()?;
            // 同一个显示端换过身份/重装后 id 会变，清掉同一地址的旧记录
            state.displays.retain(|_, d| {
                !(d.host == host && d.port == port && d.device_id == identity.device_id)
                    || d.id == display_id
            });
            state.displays.insert(
                display_id.clone(),
                PairedDisplay {
                    id: display_id.clone(),
                    name: name.clone(),
                    host,
                    port,
                    fp,
                    device_id: identity.device_id.clone(),
                    last_used: now_secs(),
                    refresh_token,
                    refresh_expires_at,
                    session_ticket: String::new(),
                    session_expires_at: 0,
                },
            );
            save_state(&state)?;
            println!(
                "已配对：{name}（{display_id}）\n刷新令牌有效至 {}，之后自动轮换，无需再扫码。",
                fmt_ts(refresh_expires_at)
            );
        }
        ServerMsg::Err { code, msg } => return Err(format!("配对失败 [{code}] {msg}")),
        other => return Err(format!("意外的回复：{other:?}")),
    }
    Ok(())
}

fn parse_pair_uri(uri: &str) -> Result<(String, u16, String, Option<String>, String), String> {
    let rest = uri
        .strip_prefix("qrrelay://pair?")
        .ok_or("配对链接格式不对：qrrelay://pair?...")?;
    let mut map = HashMap::new();
    for part in rest.split('&') {
        if let Some((k, v)) = part.split_once('=') {
            map.insert(k.to_string(), v.to_string());
        }
    }
    let host = map.get("h").cloned().ok_or("配对链接缺少 h")?;
    let port = map
        .get("p")
        .and_then(|v| v.parse().ok())
        .ok_or("配对链接缺少 p")?;
    let fp = map.get("f").cloned().ok_or("配对链接缺少 f")?;
    let nonce = map.get("n").cloned();
    let mode = map.get("m").cloned().unwrap_or_else(|| "auto".to_string());
    Ok((host, port, fp, nonce, mode))
}

async fn send_file_command(
    path: &Path,
    display_id: Option<&str>,
    ttl: i64,
    cropped: bool,
    probe: bool,
) -> Result<(), String> {
    let identity = load_identity()?;
    let mut state = load_state()?;
    let display = pick_display_mut(&mut state, display_id)?;
    let mime = mime_for(path);
    let bytes = std::fs::read(path).map_err(|e| format!("读文件失败：{e}"))?;
    eprintln!("[sim] probe={probe} cropped={cropped}");
    match send_bytes(display, &identity, &bytes, mime, ttl, cropped, probe).await {
        Ok(()) => {
            save_state(&state)?;
            println!("已发送：{}（{} 字节）", path.display(), bytes.len());
            Ok(())
        }
        Err(e) => {
            queue_put(display, &bytes, mime, ttl, cropped)?;
            save_state(&state)?;
            Err(format!("发送失败，已放入离线队列：{e}"))
        }
    }
}

async fn watch(
    dir: &Path,
    display_id: Option<&str>,
    ttl: i64,
    cropped: bool,
) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(format!("{} 不是目录", dir.display()));
    }
    let identity = load_identity()?;
    println!(
        "监听 {} 里的最新截图（每 500ms 检查一次）。Ctrl-C 退出。",
        dir.display()
    );
    let mut last: Option<SystemTime> = None;
    loop {
        let mut state = load_state()?;
        if let Some((path, mtime)) = newest_image(dir) {
            if last != Some(mtime) {
                last = Some(mtime);
                let mime = mime_for(&path);
                let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
                let display = pick_display_mut(&mut state, display_id)?;
                match send_bytes(display, &identity, &bytes, mime, ttl, cropped, false).await {
                    Ok(()) => println!("已发送：{}", path.display()),
                    Err(e) => {
                        queue_put(display, &bytes, mime, ttl, cropped)?;
                        eprintln!("发送失败，已入队：{e}");
                    }
                }
                save_state(&state)?;
            }
        }
        if let Err(e) = flush_once(&mut state, &identity).await {
            eprintln!("队列重发失败：{e}");
        }
        save_state(&state)?;
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn flush_queue() -> Result<(), String> {
    let identity = load_identity()?;
    let mut state = load_state()?;
    let count = flush_once(&mut state, &identity).await?;
    save_state(&state)?;
    println!("已重发 {count} 帧");
    Ok(())
}

async fn flush_once(state: &mut SimState, identity: &DeviceIdentity) -> Result<usize, String> {
    let entries = list_queue();
    let mut sent = 0;
    for meta_path in entries {
        let Ok(raw) = std::fs::read(&meta_path) else {
            continue;
        };
        let Ok(meta) = serde_json::from_slice::<QueuedFrame>(&raw) else {
            let _ = std::fs::remove_file(&meta_path);
            continue;
        };
        if meta.created_at + meta.ttl.max(1) < now_secs() {
            let _ = std::fs::remove_file(&meta_path);
            continue;
        }
        let bin_path = meta_path.with_extension("bin");
        let Ok(bytes) = std::fs::read(&bin_path) else {
            let _ = std::fs::remove_file(&meta_path);
            continue;
        };
        let Some(display) = state.displays.get_mut(&meta.display_id) else {
            continue;
        };
        match send_bytes(
            display,
            identity,
            &bytes,
            &meta.mime,
            meta.ttl,
            meta.cropped,
            false,
        )
        .await
        {
            Ok(()) => {
                let _ = std::fs::remove_file(&meta_path);
                let _ = std::fs::remove_file(&bin_path);
                sent += 1;
            }
            Err(_) => continue,
        }
    }
    Ok(sent)
}

async fn send_bytes(
    display: &mut PairedDisplay,
    identity: &DeviceIdentity,
    bytes: &[u8],
    mime: &str,
    ttl: i64,
    cropped: bool,
    probe: bool,
) -> Result<(), String> {
    let (mut r, mut w) = connect_auth(display, identity).await?;
    let frame_id = random_hex(8);
    let expires_at = if ttl > 0 { now_secs() + ttl } else { 0 };
    write_json(
        &mut w,
        &ClientMsg::FrameMeta {
            frame_id,
            expires_at,
            sender_name: identity.name.clone(),
            mime: mime.to_string(),
            cropped,
            probe: if probe { Some(true) } else { None },
            sent_at_ms: now_ms(),
        },
    )
    .await
    .map_err(|e| e.to_string())?;
    write_binary(&mut w, bytes)
        .await
        .map_err(|e| e.to_string())?;
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        read_json::<_, ServerMsg>(&mut r),
    )
    .await
    .map_err(|_| "等待显示端确认超时".to_string())?;
    match reply {
        Ok(ServerMsg::FrameAck { text: Some(t), .. }) => {
            println!("探测结果：{t}");
            Ok(())
        }
        Ok(ServerMsg::FrameAck { .. }) => Ok(()),
        Ok(ServerMsg::Err { code, msg }) => Err(format!("[{code}] {msg}")),
        Ok(_) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

async fn connect_auth(
    display: &mut PairedDisplay,
    identity: &DeviceIdentity,
) -> Result<Conn, String> {
    let stream = connect_pinned(&display.host, display.port, &display.fp)
        .await
        .map_err(|e| format!("连接显示端失败：{e}"))?;
    let (mut r, mut w) = split(stream);
    let refresh_token = if display.refresh_token.is_empty() {
        None
    } else {
        Some(display.refresh_token.clone())
    };
    let ticket = if display.session_expires_at > now_secs() {
        Some(display.session_ticket.clone())
    } else {
        None
    };
    write_json(
        &mut w,
        &ClientMsg::AuthReq {
            device_id: identity.device_id.clone(),
            refresh_token,
            ticket,
        },
    )
    .await
    .map_err(|e| e.to_string())?;
    eprintln!("[auth] 已发送 AuthReq");
    let reply: ServerMsg =
        tokio::time::timeout(std::time::Duration::from_secs(8), read_json(&mut r))
            .await
            .map_err(|_| "等待配对回复超时".to_string())?
            .map_err(|e| e.to_string())?;
    eprintln!("[auth] 收到 AuthOk 或 Challenge");
    display.last_used = now_secs();
    match reply {
        ServerMsg::AuthOk {
            session_ticket,
            ticket_expires_at,
            refresh_token,
            refresh_expires_at,
        } => {
            display.session_ticket = session_ticket;
            display.session_expires_at = ticket_expires_at;
            if let Some(token) = refresh_token {
                display.refresh_token = token;
            }
            if let Some(exp) = refresh_expires_at {
                display.refresh_expires_at = exp;
            }
        }
        ServerMsg::Challenge { nonce } => {
            let sig = identity.sign_b64(&auth_message(&nonce, &identity.device_id));
            write_json(&mut w, &ClientMsg::Auth { sig })
                .await
                .map_err(|e| e.to_string())?;
            let reply: ServerMsg = read_json(&mut r).await.map_err(|e| e.to_string())?;
            match reply {
                ServerMsg::AuthOk {
                    session_ticket,
                    ticket_expires_at,
                    refresh_token,
                    refresh_expires_at,
                } => {
                    display.session_ticket = session_ticket;
                    display.session_expires_at = ticket_expires_at;
                    if let Some(token) = refresh_token {
                        display.refresh_token = token;
                    }
                    if let Some(exp) = refresh_expires_at {
                        display.refresh_expires_at = exp;
                    }
                }
                ServerMsg::Err { code, msg } => return Err(format!("[{code}] {msg}")),
                other => return Err(format!("意外的回复：{other:?}")),
            }
        }
        ServerMsg::Err { code, msg } => return Err(format!("[{code}] {msg}")),
        other => return Err(format!("意外的回复：{other:?}")),
    }
    Ok((r, w))
}

fn pick_display_mut<'a>(
    state: &'a mut SimState,
    display_id: Option<&str>,
) -> Result<&'a mut PairedDisplay, String> {
    if let Some(id) = display_id {
        return state
            .displays
            .get_mut(id)
            .ok_or_else(|| format!("没有配对过 {id}"));
    }
    state
        .displays
        .values_mut()
        .max_by_key(|d| (d.last_used, d.id.clone()))
        .ok_or_else(|| "还没有配对的显示端，先运行 pair".to_string())
}

fn queue_put(
    display: &PairedDisplay,
    bytes: &[u8],
    mime: &str,
    ttl: i64,
    cropped: bool,
) -> Result<(), String> {
    let dir = queue_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let id = random_hex(6);
    std::fs::write(dir.join(format!("{id}.bin")), bytes).map_err(|e| e.to_string())?;
    let meta = QueuedFrame {
        display_id: display.id.clone(),
        mime: mime.to_string(),
        ttl,
        cropped,
        created_at: now_secs(),
    };
    std::fs::write(
        dir.join(format!("{id}.json")),
        serde_json::to_vec(&meta).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn list_queue() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(queue_dir()) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json") {
                out.push(path);
            }
        }
    }
    out
}

fn newest_image(dir: &Path) -> Option<(PathBuf, SystemTime)> {
    let mut best: Option<(PathBuf, SystemTime)> = None;
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase());
        if !matches!(ext.as_deref(), Some("png") | Some("jpg") | Some("jpeg")) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Ok(mtime) = meta.modified() else {
            continue;
        };
        if best.as_ref().map(|(_, t)| mtime > *t).unwrap_or(true) {
            best = Some((path, mtime));
        }
    }
    best
}

fn mime_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg") | Some("jpeg") => "image/jpeg",
        _ => "image/png",
    }
}

fn load_identity() -> Result<DeviceIdentity, String> {
    let path = data_dir().join("sim.json");
    DeviceIdentity::load_or_create(&path, "qrrelay-sim").map_err(|e| e.to_string())
}

fn load_state() -> Result<SimState, String> {
    let path = data_dir().join("sim-paired.json");
    if !path.exists() {
        return Ok(SimState::default());
    }
    let raw = std::fs::read(&path).map_err(|e| e.to_string())?;
    serde_json::from_slice(&raw).map_err(|e| e.to_string())
}

fn save_state(state: &SimState) -> Result<(), String> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let data = serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?;
    let tmp = dir.join("sim-paired.json.tmp");
    std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, dir.join("sim-paired.json")).map_err(|e| e.to_string())?;
    Ok(())
}

fn queue_dir() -> PathBuf {
    data_dir().join("queue")
}

fn data_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".qrrelay")
}

fn collect() -> (Vec<String>, HashMap<String, String>) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut positional = Vec::new();
    let mut flags = HashMap::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if let Some(name) = a.strip_prefix("--") {
            let mut value = "true".to_string();
            if i + 1 < args.len() && !args[i + 1].starts_with('-') {
                value = args[i + 1].clone();
                i += 1;
            }
            flags.insert(name.to_string(), value);
        } else {
            positional.push(a.clone());
        }
        i += 1;
    }
    (positional, flags)
}

fn flag(flags: &HashMap<String, String>, name: &str) -> Option<String> {
    flags.get(name).cloned()
}

fn fmt_ts(ts: i64) -> String {
    format!("{}", ts)
}
