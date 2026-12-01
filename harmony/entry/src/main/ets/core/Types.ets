/** 与 Rust 端 qrrelay-core::proto 对齐的消息与模型定义。 */

export interface NetAddr {
  address: string;
  port: number;
  family?: number;
}

/** 显示端在 UDP/mDNS 广播里暴露的信息。 */
export interface DisplayOffer {
  v: number;
  id: string;
  name: string;
  port: number;
  fp: string;
  pairing: string;
  host?: string;
  cert?: string;
}

/** 已配对显示端的本地记录。 */
export interface PairedDisplay {
  id: string;
  name: string;
  host: string;
  port: number;
  fingerprint: string;
  cert: string;
  deviceId: string;
  refreshToken: string;
  refreshExpiresAt: number;
  ticket: string;
  ticketExpiresAt: number;
  lastUsed: number;
}

export interface BaseMsg {
  t: string;
}

export interface PairMsg {
  t: string;
  v: number;
  device_id: string;
  name: string;
  pubkey: string;
  platform: string;
  code: string | null;
  nonce: string | null;
}

export interface AuthReqMsg {
  t: string;
  device_id: string;
  refresh_token: string | null;
  ticket: string | null;
}

export interface AuthMsg {
  t: string;
  sig: string;
}

export interface FrameMetaMsg {
  t: string;
  frame_id: string;
  expires_at: number;
  sender_name: string;
  mime: string;
  cropped: boolean;
  /** 只探测：显示端只解码、不上屏。 */
  probe?: boolean;
  sent_at_ms: number;
}

export interface PingMsg {
  t: string;
  ts: number;
}

export interface PairOkMsg {
  t: string;
  display_id: string;
  name: string;
  pubkey: string;
  refresh_token: string;
  refresh_expires_at: number;
  pairing_mode: string;
}

export interface ChallengeMsg {
  t: string;
  nonce: string;
}

export interface AuthOkMsg {
  t: string;
  session_ticket: string;
  ticket_expires_at: number;
  refresh_token?: string | null;
  refresh_expires_at?: number | null;
}

export interface ErrMsg {
  t: string;
  code: string;
  msg: string;
}

export interface FrameAckMsg {
  t: string;
  frame_id: string;
  received_at_ms: number;
  /** 探测模式下返回解出的文本。 */
  text?: string;
}

export interface PongMsg {
  t: string;
  ts: number;
}
