//! qrrelay-core — 跨屏二维码接力的协议、传输、身份与图像处理。
//!
//! 设计目标：一套协议同时供桌面端（Rust）与手机端（ArkTS）实现。
//! 协议细节见 `docs/protocol.md`。

pub mod branding;
pub mod discovery;
pub mod identity;
pub mod proto;
pub mod qr;
pub mod store;
pub mod tls;

pub use discovery::{discover, Offer, DISCOVERY_PORT};
pub use identity::{auth_message, DeviceIdentity};
pub use proto::{
    read_frame, read_json, write_binary, write_json, ClientMsg, ServerMsg, MAX_FRAME,
    PAIR_MODE_AUTO, PAIR_MODE_CODE, T_BINARY, T_JSON,
};
pub use qr::{decode_and_crop, ensure_png, image_info, qr_png, Crop};
pub use store::{now_ms, now_secs, random_hex, DisplayStore, PairedDevice, PairingTicket};
pub use tls::{connect_pinned, server_config, sha256_hex, DisplayTls};
