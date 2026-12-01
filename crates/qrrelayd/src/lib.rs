//! qrrelayd — 显示端常驻服务。
//!
//! 职责：监听手机（TLS + 自定义帧协议）、配对与令牌管理、接收画面并解码二维码、
//! 维护本机 HTTP 小前端（全屏显示页 + 配对/设备管理）。
//!
//! 运行：`cargo run -p qrrelayd -- --name "书桌 Mac"`

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;

use qrrelay_core::discovery::{self, Offer};
use qrrelay_core::{
    auth_message, decode_and_crop, ensure_png, now_ms, now_secs, qr_png, random_hex, read_frame,
    read_json, sha256_hex, write_json, ClientMsg, DeviceIdentity, DisplayStore, ServerMsg,
    MAX_FRAME, PAIR_MODE_AUTO, PAIR_MODE_CODE, T_BINARY,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::error::Error;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::io::{split, AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
pub use tokio::sync::broadcast;
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;

const VERSION: u32 = 1;
const SESSION_TTL: i64 = 15 * 60;
const REFRESH_TTL: i64 = 30 * 24 * 3600;
const MAX_PAIR_FAILS_PER_MIN: u32 = 5;

type BoxError = Box<dyn Error + Send + Sync>;

#[derive(Clone, Default)]
struct FrameView {
    data: Vec<u8>,
    mime: String,
    width: u32,
    height: u32,
    expires_at: i64,
    sender: String,
    received_at_ms: i64,
    decode_ms: u64,
    text: String,
}

#[derive(Clone, Serialize)]
struct DeviceView {
    device_id: String,
    name: String,
    platform: String,
    paired_at: i64,
}

#[derive(Default)]
struct UiState {
    status: String,
    device_name: Option<String>,
    frame_id: u64,
    frame: Option<FrameView>,
    pairing_uri: String,
    pairing_qr: Vec<u8>,
    pairing_mode: String,
    pairing_code: String,
    code_expires_at: i64,
    devices: Vec<DeviceView>,
    conns: usize,
    last_error: Option<String>,
}

#[derive(Clone)]
struct SessionEntry {
    device_id: String,
    expires_at: i64,
}

/// 桌面端订阅的显示事件：收到新二维码 / 画面被清除。
#[derive(Clone, Debug)]
pub enum Event {
    FrameShown { frame_id: u64, sender: String },
    FrameCleared,
}

#[derive(Clone)]
struct Ctx {
    ui: Arc<RwLock<UiState>>,
    store: Arc<Mutex<DisplayStore>>,
    data_dir: PathBuf,
    offer: Arc<RwLock<Offer>>,
    sessions: Arc<Mutex<HashMap<String, SessionEntry>>>,
    port: u16,
    ip: String,
    pair_attempts: Arc<Mutex<HashMap<IpAddr, (u32, i64)>>>,
    events: tokio::sync::broadcast::Sender<Event>,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            port: 47653,
            http_port: 47654,
            data_dir: default_data_dir(),
            name: None,
            pair_ttl: 600,
        }
    }
}

pub struct Args {
    pub port: u16,
    pub http_port: u16,
    pub data_dir: PathBuf,
    pub name: Option<String>,
    pub pair_ttl: i64,
}

/// 启动显示端服务：TCP+TLS 监听、HTTP 小前端、发现与配对维护。
pub async fn run(args: Args) -> Result<(), BoxError> {
    run_with_events(args, None).await
}

/// 同上，但把「收到新画面 / 画面清除」事件发给桌面壳（用于托盘与悬浮窗）。
pub async fn run_with_events(
    args: Args,
    events: Option<tokio::sync::broadcast::Sender<Event>>,
) -> Result<(), BoxError> {
    let events = events.unwrap_or_else(|| tokio::sync::broadcast::channel(32).0);
    std::fs::create_dir_all(&args.data_dir)?;
    let mut store = DisplayStore::load_or_create(&args.data_dir)?;
    if let Some(name) = args.name.clone() {
        store.name = name;
    }
    store.issue_ticket(args.pair_ttl);
    if store.pairing_code_expires_at <= now_secs() {
        store.rotate_code(300);
    }
    store.save(&args.data_dir)?;

    let tls = store.tls()?;
    let acceptor = TlsAcceptor::from(qrrelay_core::server_config(&tls)?);
    let ip = local_ip();
    let offer = Offer {
        v: VERSION,
        id: store.display_id.clone(),
        name: store.name.clone(),
        port: args.port,
        fp: store.fingerprint.clone(),
        pairing: store.pairing_mode.clone(),
        host: Some(ip.clone()),
        cert: cert_pem(&store),
    };
    let ctx = Ctx {
        ui: Arc::new(RwLock::new(UiState {
            status: "idle".into(),
            pairing_mode: store.pairing_mode.clone(),
            ..Default::default()
        })),
        store: Arc::new(Mutex::new(store)),
        data_dir: args.data_dir.clone(),
        offer: Arc::new(RwLock::new(offer)),
        sessions: Arc::new(Mutex::new(HashMap::new())),
        port: args.port,
        ip: ip.clone(),
        pair_attempts: Arc::new(Mutex::new(HashMap::new())),
        events,
    };
    refresh_pairing_ui(&ctx);

    {
        let offer_handle = ctx.offer.clone();
        tokio::spawn(async move {
            if let Err(e) = discovery::serve_udp(offer_handle).await {
                eprintln!("[discovery] UDP 监听失败: {e}");
            }
        });
    }

    let _mdns = match ip.parse::<std::net::Ipv4Addr>() {
        Ok(v4) => match discovery::advertise_mdns(&ctx.offer.read().unwrap().clone(), v4) {
            Some(mdns) => Some(mdns),
            None => {
                eprintln!("[discovery] mDNS 注册失败，手机端仍可用 UDP/二维码发现");
                None
            }
        },
        Err(_) => None,
    };

    {
        let ctx = ctx.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(20)).await;
                refresh_pairing_ui(&ctx);
                expire_frame(&ctx);
            }
        });
    }

    {
        let ctx = ctx.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                expire_frame(&ctx);
            }
        });
    }

    {
        let ctx = ctx.clone();
        let addr: SocketAddr = format!("0.0.0.0:{}", args.http_port).parse()?;
        tokio::spawn(async move {
            serve_http(addr, ctx).await;
        });
    }

    let listener = TcpListener::bind(("0.0.0.0", args.port)).await?;
    let (code, mode) = {
        let ui = ctx.ui.read().unwrap();
        (ui.pairing_code.clone(), ui.pairing_mode.clone())
    };
    println!("qrrelayd v0.1 已启动");
    println!("  显示页   http://{ip}:{}", args.http_port);
    println!("  配对码   {code}（模式 {mode}）");
    println!("  发现     UDP :47655 + mDNS `_qrrelay._tcp`");
    println!("  数据目录 {}", args.data_dir.display());

    loop {
        let (stream, peer) = listener.accept().await?;
        let ctx = ctx.clone();
        let acceptor = acceptor.clone();
        tokio::spawn(async move {
            let tls_stream = match timeout(Duration::from_secs(10), acceptor.accept(stream)).await {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => {
                    eprintln!("[tls] 握手失败 {peer}: {e}");
                    return;
                }
                Err(_) => return,
            };
            if let Err(e) = handle_conn(tls_stream, ctx, peer).await {
                eprintln!("[conn] {peer}: {e}");
            }
        });
    }
}

async fn overlay_page() -> Html<&'static str> {
    Html(include_str!("../ui/overlay.html"))
}

/// 画面过期或被清除时清空内存并通知桌面壳收起悬浮窗。
fn expire_frame(ctx: &Ctx) {
    let mut ui = ctx.ui.write().unwrap();
    let expired = match &ui.frame {
        Some(f) => f.expires_at > 0 && f.expires_at < now_secs(),
        None => false,
    };
    if expired {
        ui.frame = None;
        ui.status = if ui.conns > 0 {
            "connected".into()
        } else {
            "idle".into()
        };
        let _ = ctx.events.send(Event::FrameCleared);
    }
}

async fn serve_http(addr: SocketAddr, ctx: Ctx) {
    let app = Router::new()
        .route("/", get(index))
        .route("/state", get(get_state))
        .route("/frame", get(get_frame))
        .route("/pair.png", get(get_pair))
        .route("/overlay", get(overlay_page))
        .route("/api/mode", post(set_mode))
        .route("/api/code", post(new_code))
        .route("/api/revoke", post(revoke))
        .route("/api/hide", post(hide_frame))
        .with_state(ctx);
    let listener = match TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[http] 绑定 {addr} 失败: {e}");
            return;
        }
    };
    if let Err(e) = axum::serve(listener, app).await {
        eprintln!("[http] {e}");
    }
}

async fn index() -> Html<&'static str> {
    Html(include_str!("../ui/display.html"))
}

#[derive(Serialize)]
struct StateJson {
    status: String,
    device_name: Option<String>,
    frame_id: u64,
    has_frame: bool,
    width: u32,
    height: u32,
    expires_at: i64,
    sender: String,
    decode_ms: u64,
    received_at_ms: i64,
    text: String,
    pairing_uri: String,
    pairing_mode: String,
    pairing_code: String,
    code_expires_at: i64,
    devices: Vec<DeviceView>,
    conns: usize,
    last_error: Option<String>,
}

async fn get_state(State(ctx): State<Ctx>) -> Json<StateJson> {
    let ui = ctx.ui.read().unwrap();
    let (has_frame, width, height, expires_at, sender, decode_ms, received_at_ms, text) =
        match &ui.frame {
            Some(f) => (
                true,
                f.width,
                f.height,
                f.expires_at,
                f.sender.clone(),
                f.decode_ms,
                f.received_at_ms,
                f.text.clone(),
            ),
            None => (false, 0, 0, 0, String::new(), 0, 0, String::new()),
        };
    Json(StateJson {
        status: ui.status.clone(),
        device_name: ui.device_name.clone(),
        frame_id: ui.frame_id,
        has_frame,
        width,
        height,
        expires_at,
        sender,
        decode_ms,
        received_at_ms,
        text,
        pairing_uri: ui.pairing_uri.clone(),
        pairing_mode: ui.pairing_mode.clone(),
        pairing_code: ui.pairing_code.clone(),
        code_expires_at: ui.code_expires_at,
        devices: ui.devices.clone(),
        conns: ui.conns,
        last_error: ui.last_error.clone(),
    })
}

async fn get_frame(State(ctx): State<Ctx>) -> Response {
    let frame = ctx.ui.read().unwrap().frame.clone();
    let Some(frame) = frame else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mime = if frame.mime.is_empty() {
        "image/png".to_string()
    } else {
        frame.mime.clone()
    };
    Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(frame.data))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn get_pair(State(ctx): State<Ctx>) -> Response {
    let bytes = ctx.ui.read().unwrap().pairing_qr.clone();
    if bytes.is_empty() {
        return StatusCode::NOT_FOUND.into_response();
    }
    Response::builder()
        .header(header::CONTENT_TYPE, "image/png")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

#[derive(Deserialize)]
struct ModeReq {
    mode: String,
}

async fn set_mode(State(ctx): State<Ctx>, Json(req): Json<ModeReq>) -> Json<serde_json::Value> {
    let mode = if req.mode == PAIR_MODE_CODE {
        PAIR_MODE_CODE
    } else {
        PAIR_MODE_AUTO
    };
    {
        let mut store = ctx.store.lock().unwrap();
        store.pairing_mode = mode.to_string();
        if mode == PAIR_MODE_CODE {
            store.rotate_code(300);
        }
        let _ = store.save(&ctx.data_dir);
    }
    refresh_pairing_ui(&ctx);
    Json(serde_json::json!({ "ok": true, "mode": mode }))
}

async fn new_code(State(ctx): State<Ctx>) -> Json<serde_json::Value> {
    {
        let mut store = ctx.store.lock().unwrap();
        store.rotate_code(300);
        let _ = store.save(&ctx.data_dir);
    }
    refresh_pairing_ui(&ctx);
    Json(serde_json::json!({ "ok": true }))
}

#[derive(Deserialize)]
struct RevokeReq {
    device_id: String,
}

/// 用户点了悬浮窗的 × 或二维码：清掉当前画面并通知壳收起。
async fn hide_frame(State(ctx): State<Ctx>) -> Json<serde_json::Value> {
    {
        let mut ui = ctx.ui.write().unwrap();
        ui.frame = None;
        ui.status = if ui.conns > 0 {
            "connected".into()
        } else {
            "idle".into()
        };
    }
    let _ = ctx.events.send(Event::FrameCleared);
    Json(serde_json::json!({"ok": true}))
}

async fn revoke(State(ctx): State<Ctx>, Json(req): Json<RevokeReq>) -> Json<serde_json::Value> {
    {
        let mut store = ctx.store.lock().unwrap();
        store.revoke(&req.device_id);
        let _ = store.save(&ctx.data_dir);
    }
    ctx.sessions
        .lock()
        .unwrap()
        .retain(|_, entry| entry.device_id != req.device_id);
    refresh_pairing_ui(&ctx);
    Json(serde_json::json!({ "ok": true }))
}

/// 补齐配对票据/配对码并重建二维码、设备列表与广播内容。
fn refresh_pairing_ui(ctx: &Ctx) {
    let (uri, code, code_exp, mode, devices, offer) = {
        let mut store = ctx.store.lock().unwrap();
        let now = now_secs();
        store.tickets.retain(|_, t| t.expires_at > now);
        if store.tickets.is_empty() {
            store.issue_ticket(600);
        }
        if store.pairing_code_expires_at <= now {
            store.rotate_code(300);
        }
        let Some(ticket) = store.tickets.values().max_by_key(|t| t.expires_at).cloned() else {
            return;
        };
        let uri = pairing_uri(
            &ctx.ip,
            ctx.port,
            &store.fingerprint,
            &ticket.nonce,
            &store.pairing_mode,
            cert_pem(&store).as_deref(),
        );
        let code = store.pairing_code.clone();
        let code_exp = store.pairing_code_expires_at;
        let mode = store.pairing_mode.clone();
        let devices: Vec<DeviceView> = store
            .devices
            .values()
            .map(|d| DeviceView {
                device_id: d.device_id.clone(),
                name: d.name.clone(),
                platform: d.platform.clone(),
                paired_at: d.paired_at,
            })
            .collect();
        let offer = Offer {
            v: VERSION,
            id: store.display_id.clone(),
            name: store.name.clone(),
            port: ctx.port,
            fp: store.fingerprint.clone(),
            pairing: mode.clone(),
            host: Some(ctx.ip.clone()),
            cert: cert_pem(&store),
        };
        let _ = store.save(&ctx.data_dir);
        (uri, code, code_exp, mode, devices, offer)
    };
    let qr = qr_png(&uri, 840).ok();
    let mut ui = ctx.ui.write().unwrap();
    ui.pairing_uri = uri;
    if let Some(qr) = qr {
        ui.pairing_qr = qr;
    }
    ui.pairing_mode = mode;
    ui.pairing_code = code;
    ui.code_expires_at = code_exp;
    ui.devices = devices;
    drop(ui);
    *ctx.offer.write().unwrap() = offer;
}

fn pairing_uri(
    ip: &str,
    port: u16,
    fingerprint: &str,
    nonce: &str,
    mode: &str,
    cert_pem: Option<&str>,
) -> String {
    match cert_pem {
        Some(pem) => format!(
            "qrrelay://pair?v=1&h={ip}&p={port}&f={fingerprint}&n={nonce}&m={mode}&c={}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(pem.as_bytes())
        ),
        None => format!("qrrelay://pair?v=1&h={ip}&p={port}&f={fingerprint}&n={nonce}&m={mode}"),
    }
}

/// 把存储里的 DER 证书转成 PEM，供手机端作 CA 使用。
fn cert_pem(store: &DisplayStore) -> Option<String> {
    let der = base64::engine::general_purpose::STANDARD
        .decode(store.cert_b64.as_bytes())
        .ok()?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).ok()?);
        out.push('\n');
    }
    out.push_str("-----END CERTIFICATE-----\n");
    Some(out)
}

fn dump_frame(ctx: &Ctx, data: &[u8], reason: &str) {
    let path = ctx.data_dir.join(format!("debug-frame-{}.bin", now_ms()));
    match std::fs::write(&path, data) {
        Ok(()) => eprintln!(
            "[debug] 原始画面 {} 字节（{}），已保存 {}",
            data.len(),
            reason,
            path.display()
        ),
        Err(e) => eprintln!("[debug] 保存原始画面失败：{e}"),
    }
}

async fn handle_conn(
    stream: tokio_rustls::server::TlsStream<TcpStream>,
    ctx: Ctx,
    peer: SocketAddr,
) -> Result<(), BoxError> {
    let (mut r, mut w) = split(stream);
    let first: ClientMsg = timeout(Duration::from_secs(10), read_json(&mut r)).await??;
    match first {
        ClientMsg::Pair {
            v,
            device_id,
            name,
            pubkey,
            platform,
            code,
            nonce,
        } => {
            if v != VERSION {
                write_json(
                    &mut w,
                    &ServerMsg::Err {
                        code: "version".into(),
                        msg: "协议版本不支持".into(),
                    },
                )
                .await?;
                return Ok(());
            }
            if !check_pair_rate(&ctx, peer.ip()) {
                write_json(
                    &mut w,
                    &ServerMsg::Err {
                        code: "rate_limited".into(),
                        msg: "配对尝试过于频繁，请稍后再试".into(),
                    },
                )
                .await?;
                return Ok(());
            }
            let allowed = {
                let mut store = ctx.store.lock().unwrap();
                let ok = if let Some(nonce) = nonce.as_deref() {
                    store.consume_ticket(nonce)
                } else if store.pairing_mode == PAIR_MODE_CODE {
                    code.as_deref()
                        .map(|c| store.check_code(c))
                        .unwrap_or(false)
                } else {
                    true
                };
                if ok {
                    store.devices.insert(
                        device_id.clone(),
                        qrrelay_core::PairedDevice {
                            device_id: device_id.clone(),
                            name: name.clone(),
                            pubkey: pubkey.clone(),
                            platform: platform.clone(),
                            paired_at: now_secs(),
                        },
                    );
                    let _ = store.save(&ctx.data_dir);
                }
                ok
            };
            if !allowed {
                ctx.ui.write().unwrap().last_error = Some("配对被拒绝".into());
                write_json(
                    &mut w,
                    &ServerMsg::Err {
                        code: "pair_denied".into(),
                        msg: "配对失败：请核对配对码或重新扫码".into(),
                    },
                )
                .await?;
                return Ok(());
            }
            ctx.pair_attempts.lock().unwrap().remove(&peer.ip());
            let (refresh_token, refresh_exp) = {
                let mut store = ctx.store.lock().unwrap();
                let issued = store.issue_refresh(&device_id, REFRESH_TTL);
                let _ = store.save(&ctx.data_dir);
                issued
            };
            let (display_id, display_name, display_pubkey, mode) = {
                let store = ctx.store.lock().unwrap();
                (
                    store.display_id.clone(),
                    store.name.clone(),
                    store.display_pubkey.clone(),
                    store.pairing_mode.clone(),
                )
            };
            write_json(
                &mut w,
                &ServerMsg::PairOk {
                    display_id,
                    name: display_name,
                    pubkey: display_pubkey,
                    refresh_token,
                    refresh_expires_at: refresh_exp,
                    pairing_mode: mode,
                },
            )
            .await?;
            refresh_pairing_ui(&ctx);
            let device_name = name.clone();
            mark_connected(&ctx, &device_name);
            let guard = ConnGuard { ui: ctx.ui.clone() };
            frame_loop(r, w, &ctx, &device_name, guard).await
        }
        ClientMsg::AuthReq {
            device_id,
            refresh_token,
            ticket,
        } => {
            let mut authenticated = false;
            let mut new_refresh: Option<(String, i64)> = None;
            if let Some(token) = ticket.as_deref() {
                authenticated = consume_session(&ctx, token, &device_id);
            }
            if !authenticated {
                if let Some(token) = refresh_token.as_deref() {
                    let rotated = {
                        let mut store = ctx.store.lock().unwrap();
                        store.rotate_refresh(&device_id, token, REFRESH_TTL)
                    };
                    if let Some((token, exp)) = rotated {
                        new_refresh = Some((token, exp));
                        authenticated = true;
                    }
                }
            }
            if !authenticated {
                let pubkey = {
                    let store = ctx.store.lock().unwrap();
                    store.devices.get(&device_id).map(|d| d.pubkey.clone())
                };
                let Some(pubkey) = pubkey else {
                    write_json(
                        &mut w,
                        &ServerMsg::Err {
                            code: "unknown_device".into(),
                            msg: "设备未配对，请重新扫码或输入配对码".into(),
                        },
                    )
                    .await?;
                    return Ok(());
                };
                let challenge = random_hex(16);
                write_json(
                    &mut w,
                    &ServerMsg::Challenge {
                        nonce: challenge.clone(),
                    },
                )
                .await?;
                let reply: ClientMsg =
                    timeout(Duration::from_secs(10), read_json(&mut r)).await??;
                let ClientMsg::Auth { sig } = reply else {
                    write_json(
                        &mut w,
                        &ServerMsg::Err {
                            code: "bad_state".into(),
                            msg: "需要签名".into(),
                        },
                    )
                    .await?;
                    return Ok(());
                };
                if !DeviceIdentity::verify_b64(&pubkey, &auth_message(&challenge, &device_id), &sig)
                {
                    write_json(
                        &mut w,
                        &ServerMsg::Err {
                            code: "bad_sig".into(),
                            msg: "签名校验失败".into(),
                        },
                    )
                    .await?;
                    return Ok(());
                }
            }
            let (session_ticket, expires_at) = issue_session(&ctx, &device_id);
            let (refresh_token, refresh_exp) = match new_refresh {
                Some((token, exp)) => (Some(token), Some(exp)),
                None => (None, None),
            };
            write_json(
                &mut w,
                &ServerMsg::AuthOk {
                    session_ticket,
                    ticket_expires_at: expires_at,
                    refresh_token,
                    refresh_expires_at: refresh_exp,
                },
            )
            .await?;
            let device_name = {
                let store = ctx.store.lock().unwrap();
                store
                    .devices
                    .get(&device_id)
                    .map(|d| d.name.clone())
                    .unwrap_or_else(|| device_id.clone())
            };
            mark_connected(&ctx, &device_name);
            let guard = ConnGuard { ui: ctx.ui.clone() };
            frame_loop(r, w, &ctx, &device_name, guard).await
        }
        _ => {
            write_json(
                &mut w,
                &ServerMsg::Err {
                    code: "bad_state".into(),
                    msg: "首条消息必须是 pair 或 auth_req".into(),
                },
            )
            .await?;
            Ok(())
        }
    }
}

async fn frame_loop<R, W>(
    mut r: R,
    mut w: W,
    ctx: &Ctx,
    device_name: &str,
    _guard: ConnGuard,
) -> Result<(), BoxError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    loop {
        let item = match timeout(Duration::from_secs(120), read_frame(&mut r)).await {
            Ok(Ok(item)) => item,
            Ok(Err(e)) => {
                if e.kind() != io::ErrorKind::UnexpectedEof {
                    eprintln!("[conn] 读取失败: {e}");
                }
                break;
            }
            Err(_) => break,
        };
        let (ty, data) = item;
        if ty != 1 {
            continue;
        }
        let msg: ClientMsg = match serde_json::from_slice(&data) {
            Ok(m) => m,
            Err(e) => {
                write_json(
                    &mut w,
                    &ServerMsg::Err {
                        code: "bad_json".into(),
                        msg: e.to_string(),
                    },
                )
                .await?;
                continue;
            }
        };
        match msg {
            ClientMsg::FrameMeta {
                frame_id,
                expires_at,
                sender_name,
                cropped,
                probe,
                ..
            } => {
                let (ty, payload) = read_frame(&mut r).await?;
                if ty != T_BINARY {
                    write_json(
                        &mut w,
                        &ServerMsg::Err {
                            code: "bad_image".into(),
                            msg: "元数据后缺少图片帧".into(),
                        },
                    )
                    .await?;
                    continue;
                }
                handle_frame(
                    ctx,
                    &mut w,
                    frame_id,
                    expires_at,
                    sender_name,
                    cropped,
                    probe,
                    payload,
                )
                .await?;
                let _ = device_name;
            }
            ClientMsg::Ping { ts } => {
                write_json(&mut w, &ServerMsg::Pong { ts }).await?;
            }
            _ => {}
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn handle_frame<W>(
    ctx: &Ctx,
    w: &mut W,
    frame_id: String,
    expires_at: i64,
    sender_name: String,
    cropped: bool,
    probe: Option<bool>,
    data: Vec<u8>,
) -> Result<(), BoxError>
where
    W: AsyncWrite + Unpin,
{
    if data.is_empty() || data.len() > MAX_FRAME {
        write_json(
            w,
            &ServerMsg::Err {
                code: "too_large".into(),
                msg: "画面为空或超过 4MB".into(),
            },
        )
        .await?;
        return Ok(());
    }
    if expires_at > 0 && expires_at < now_secs() {
        ctx.ui.write().unwrap().last_error = Some("画面已过期，未显示".into());
        write_json(
            w,
            &ServerMsg::Err {
                code: "expired".into(),
                msg: "画面已过期".into(),
            },
        )
        .await?;
        return Ok(());
    }
    if probe.unwrap_or(false) {
        // 只探测：解出二维码就回文本，不上屏、不占用画面。
        match decode_and_crop(&data) {
            Ok(Some(crop)) => {
                eprintln!("[probe] 解出二维码：{}", crop.text);
                write_json(
                    w,
                    &ServerMsg::FrameAck {
                        frame_id,
                        received_at_ms: now_ms(),
                        text: Some(crop.text),
                    },
                )
                .await?;
            }
            Ok(None) => {
                write_json(
                    w,
                    &ServerMsg::Err {
                        code: "no_qr".into(),
                        msg: "画面里没有找到二维码".into(),
                    },
                )
                .await?;
            }
            Err(e) => {
                write_json(
                    w,
                    &ServerMsg::Err {
                        code: "bad_image".into(),
                        msg: format!("图片解析失败：{e}"),
                    },
                )
                .await?;
            }
        }
        return Ok(());
    }

    let started = Instant::now();
    let (bytes, width, height, text) = if cropped {
        match ensure_png(&data) {
            Ok((png, width, height)) => (png, width, height, String::new()),
            Err(e) => {
                write_json(
                    w,
                    &ServerMsg::Err {
                        code: "bad_image".into(),
                        msg: format!("图片解析失败：{e}"),
                    },
                )
                .await?;
                return Ok(());
            }
        }
    } else {
        match decode_and_crop(&data) {
            Ok(Some(crop)) => (crop.png, crop.width, crop.height, crop.text),
            Ok(None) => {
                eprintln!("[frame] 收到 {} 字节，未找到二维码", data.len());
                dump_frame(ctx, &data, "no_qr");
                ctx.ui.write().unwrap().last_error = Some("画面里没有找到二维码".into());
                write_json(
                    w,
                    &ServerMsg::Err {
                        code: "no_qr".into(),
                        msg: "画面里没有找到二维码".into(),
                    },
                )
                .await?;
                return Ok(());
            }
            Err(e) => {
                write_json(
                    w,
                    &ServerMsg::Err {
                        code: "bad_image".into(),
                        msg: format!("图片解析失败：{e}"),
                    },
                )
                .await?;
                return Ok(());
            }
        }
    };
    let decode_ms = started.elapsed().as_millis() as u64;
    eprintln!(
        "[frame] 收到 {} 字节，解码 {}x{}，用时 {}ms",
        data.len(),
        width,
        height,
        decode_ms
    );
    let received_at_ms = now_ms();
    {
        let mut ui = ctx.ui.write().unwrap();
        ui.frame_id += 1;
        ui.frame = Some(FrameView {
            data: bytes,
            mime: "image/png".into(),
            width,
            height,
            expires_at,
            sender: sender_name.clone(),
            received_at_ms,
            decode_ms,
            text,
        });
        ui.status = "showing".into();
        ui.device_name = Some(sender_name.clone());
        ui.last_error = None;
        let _ = ctx.events.send(Event::FrameShown {
            frame_id: ui.frame_id,
            sender: sender_name,
        });
    }
    write_json(
        w,
        &ServerMsg::FrameAck {
            frame_id,
            received_at_ms,
            text: None,
        },
    )
    .await?;
    Ok(())
}

fn mark_connected(ctx: &Ctx, device_name: &str) {
    let mut ui = ctx.ui.write().unwrap();
    ui.status = "connected".into();
    ui.device_name = Some(device_name.to_string());
    ui.conns += 1;
    ui.last_error = None;
}

fn check_pair_rate(ctx: &Ctx, peer: IpAddr) -> bool {
    let now = now_secs();
    let mut attempts = ctx.pair_attempts.lock().unwrap();
    let entry = attempts.entry(peer).or_insert((0, now));
    if now - entry.1 > 60 {
        *entry = (1, now);
        return true;
    }
    entry.0 += 1;
    entry.0 <= MAX_PAIR_FAILS_PER_MIN
}

fn issue_session(ctx: &Ctx, device_id: &str) -> (String, i64) {
    let token = random_hex(24);
    let expires_at = now_secs() + SESSION_TTL;
    ctx.sessions.lock().unwrap().insert(
        sha256_hex(token.as_bytes()),
        SessionEntry {
            device_id: device_id.to_string(),
            expires_at,
        },
    );
    (token, expires_at)
}

fn consume_session(ctx: &Ctx, token: &str, device_id: &str) -> bool {
    let hash = sha256_hex(token.as_bytes());
    let mut sessions = ctx.sessions.lock().unwrap();
    match sessions.remove(&hash) {
        Some(entry) => entry.device_id == device_id && entry.expires_at > now_secs(),
        None => false,
    }
}

struct ConnGuard {
    ui: Arc<RwLock<UiState>>,
}

impl Drop for ConnGuard {
    fn drop(&mut self) {
        let mut ui = self.ui.write().unwrap();
        ui.conns = ui.conns.saturating_sub(1);
        if ui.conns == 0 {
            let fresh = ui
                .frame
                .as_ref()
                .map(|f| f.expires_at == 0 || f.expires_at > now_secs())
                .unwrap_or(false);
            ui.status = if fresh {
                "showing".into()
            } else {
                "idle".into()
            };
            ui.device_name = None;
        }
    }
}

impl Args {
    pub fn parse() -> Self {
        let mut args = Args {
            port: 47653,
            http_port: 47654,
            data_dir: default_data_dir(),
            name: None,
            pair_ttl: 600,
        };
        let mut it = std::env::args().skip(1);
        while let Some(flag) = it.next() {
            match flag.as_str() {
                "--port" => {
                    if let Some(v) = it.next().and_then(|v| v.parse().ok()) {
                        args.port = v;
                    }
                }
                "--http-port" => {
                    if let Some(v) = it.next().and_then(|v| v.parse().ok()) {
                        args.http_port = v;
                    }
                }
                "--data-dir" => {
                    if let Some(v) = it.next() {
                        args.data_dir = PathBuf::from(v);
                    }
                }
                "--name" => args.name = it.next(),
                "--pair-ttl" => {
                    if let Some(v) = it.next().and_then(|v| v.parse().ok()) {
                        args.pair_ttl = v;
                    }
                }
                _ => {}
            }
        }
        args
    }
}

pub fn default_data_dir() -> PathBuf {
    // 便于测试/便携：允许用 QRRELAY_DATA_DIR 覆盖数据目录。
    if let Some(v) = std::env::var_os("QRRELAY_DATA_DIR") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".qrrelay")
}

fn local_ip() -> String {
    // 优先真正的局域网地址（192.168/10/172.16-31），
    // 避免 VPN/TUN 的假地址（如 198.18.x）被广播给手机。
    let mut best: Option<(u8, IpAddr)> = None;
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            if iface.is_loopback() {
                continue;
            }
            let ip = match iface.addr {
                if_addrs::IfAddr::V4(v4) => IpAddr::V4(v4.ip),
                if_addrs::IfAddr::V6(v6) => IpAddr::V6(v6.ip),
            };
            let IpAddr::V4(v4) = ip else { continue };
            if v4.is_link_local() {
                continue;
            }
            let octets = v4.octets();
            let rank = if octets[0] == 192 && octets[1] == 168 {
                0
            } else if octets[0] == 10 {
                1
            } else if octets[0] == 172 && (16..=31).contains(&octets[1]) {
                2
            } else {
                3
            };
            if best.as_ref().map(|(r, _)| rank < *r).unwrap_or(true) {
                best = Some((rank, ip));
            }
        }
    }
    if let Some((_, ip)) = best {
        return ip.to_string();
    }
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                return addr.ip().to_string();
            }
        }
    }
    "127.0.0.1".to_string()
}
