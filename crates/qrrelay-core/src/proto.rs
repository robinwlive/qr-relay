//! 线上帧格式与消息定义。
//!
//! 每个帧：`u32 大端长度` + `1 字节类型` + `负载`。长度包含类型字节。
//! 类型 1 = JSON 控制消息；类型 2 = 二进制图片（JPEG/PNG）。

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const MAX_FRAME: usize = 4 * 1024 * 1024;
pub const T_JSON: u8 = 1;
pub const T_BINARY: u8 = 2;

/// 配对模式：自动接受 / 必须输入配对码。
pub const PAIR_MODE_AUTO: &str = "auto";
pub const PAIR_MODE_CODE: &str = "code";

/// 手机（发送端）发给显示端的消息。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientMsg {
    /// 首次配对。`code` 是人工输入的 6 位码，`nonce` 是扫二维码带来的票据；
    /// 两者满足其一即可（auto 模式下都不需要）。
    Pair {
        v: u32,
        device_id: String,
        name: String,
        pubkey: String,
        platform: String,
        code: Option<String>,
        nonce: Option<String>,
    },
    /// 重连：优先用会话票据，其次用刷新令牌，都没有就走挑战签名。
    AuthReq {
        device_id: String,
        refresh_token: Option<String>,
        ticket: Option<String>,
    },
    /// 挑战应答签名。
    Auth {
        sig: String,
    },
    /// 一帧图片的元数据，后面紧跟一个二进制帧。
    FrameMeta {
        frame_id: String,
        expires_at: i64,
        sender_name: String,
        mime: String,
        cropped: bool,
        /// 仅探测：显示端只解码，不上屏、不占用画面。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        probe: Option<bool>,
        sent_at_ms: i64,
    },
    Ping {
        ts: i64,
    },
}

/// 显示端发给手机的消息。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerMsg {
    PairOk {
        display_id: String,
        name: String,
        pubkey: String,
        refresh_token: String,
        refresh_expires_at: i64,
        pairing_mode: String,
    },
    Challenge {
        nonce: String,
    },
    AuthOk {
        session_ticket: String,
        ticket_expires_at: i64,
        refresh_token: Option<String>,
        refresh_expires_at: Option<i64>,
    },
    Err {
        code: String,
        msg: String,
    },
    Pong {
        ts: i64,
    },
    FrameAck {
        frame_id: String,
        received_at_ms: i64,
        /// 探测模式下返回解出的文本。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
}

pub async fn write_json<W, T>(w: &mut W, value: &T) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let data =
        serde_json::to_vec(value).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let mut buf = Vec::with_capacity(5 + data.len());
    buf.extend_from_slice(&((data.len() + 1) as u32).to_be_bytes());
    buf.push(T_JSON);
    buf.extend_from_slice(&data);
    w.write_all(&buf).await?;
    w.flush().await
}

pub async fn write_binary<W>(w: &mut W, data: &[u8]) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
{
    let mut header = [0u8; 5];
    header[..4].copy_from_slice(&((data.len() + 1) as u32).to_be_bytes());
    header[4] = T_BINARY;
    w.write_all(&header).await?;
    w.write_all(data).await?;
    w.flush().await
}

pub async fn read_frame<R>(r: &mut R) -> io::Result<(u8, Vec<u8>)>
where
    R: AsyncRead + Unpin,
{
    let mut len_buf = [0u8; 4];
    r.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("bad frame length {len}"),
        ));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await?;
    let ty = buf[0];
    Ok((ty, buf[1..].to_vec()))
}

pub async fn read_json<R, T>(r: &mut R) -> io::Result<T>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let (ty, data) = read_frame(r).await?;
    if ty != T_JSON {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("expected json frame, got type {ty}"),
        ));
    }
    serde_json::from_slice(&data).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}
