import { socket, connection } from '@kit.NetworkKit';
import { common } from '@kit.AbilityKit';
import { Codec, Frame, T_JSON, T_BINARY } from './Codec';
import {
  AuthOkMsg, AuthReqMsg, ErrMsg, FrameAckMsg, FrameMetaMsg, PairOkMsg, PairMsg, PongMsg
} from './Types';

/**
 * 手机显示模式：TLS 服务端 + UDP 广播 + 配对码。
 *
 * 说明：这是正式版的“手机当副屏”路径。第三方应用不能静默截屏，
 * 发送端由用户手动选择截图；服务端只负责接收、显示与即焚。
 * TLS 使用打包的开发证书（原型阶段），正式发布应改为首次运行生成设备证书。
 */
export class DisplayServer {
  private server: socket.TLSSocketServer | null = null;
  private offer: socket.UDPSocket | null = null;
  private conns: number = 0;
  private devices: Map<string, string> = new Map<string, string>();
  private displayId: string = '';
  private displayName: string = 'QR Relay 显示端';
  private code: string = '000000';
  private port: number = 47653;
  private certPem: string = '';
  private offerTimer: number = -1;
  onFrame: ((png: Uint8Array) => void) | null = null;
  onStatus: ((text: string) => void) | null = null;

  async start(ctx: common.Context, name: string): Promise<void> {
    this.displayName = name;
    const files = ctx.resourceManager.getRawFileContentSync('dev-cert.pem');
    this.certPem = Codec.text(files);
    const key = Codec.text(ctx.resourceManager.getRawFileContentSync('dev-key.pem'));
    this.displayId = 'hm-' + Codec.hex(Codec.randomBytes(4));
    this.code = this.newCode();

    const server = socket.constructTLSSocketServerInstance();
    this.server = server;
    server.on('connect', (conn: socket.TLSSocketConnection) => {
      this.conns += 1;
      this.status();
      this.handleConn(conn);
    });
    server.on('error', (err: Object) => {
      console.error('[display] TLS 服务错误：' + JSON.stringify(err));
      this.status();
    });

    const listenOptions: socket.TLSConnectOptions = {
      address: { address: '0.0.0.0', port: this.port, family: 1 },
      secureOptions: { cert: this.certPem, key: key }
    };
    await server.listen(listenOptions);
    await this.startBroadcast(ctx);
    this.status();
  }

  private newCode(): string {
    const b = Codec.randomBytes(4);
    const n = ((b[0] << 24) | (b[1] << 16) | (b[2] << 8) | b[3]) >>> 0;
    return (n % 1000000).toString().padStart(6, '0');
  }

  currentCode(): string {
    return this.code;
  }

  rotateCode(): string {
    this.code = this.newCode();
    this.status();
    return this.code;
  }

  private status(): void {
    if (this.onStatus !== null) {
      this.onStatus('监听中 · ' + this.conns + ' 个连接 · 配对码 ' + this.code);
    }
  }

  private async startBroadcast(ctx: common.Context): Promise<void> {
    const udp = socket.constructUDPSocketInstance();
    this.offer = udp;
    await udp.bind({ address: '0.0.0.0', port: 0, family: 1 });
    try {
      await udp.setExtraOptions({ broadcast: true });
    } catch (e) {
      console.warn('[display] 广播开关设置失败：' + JSON.stringify(e));
    }
    const ip = await localIp();
    const payload = 'QRRELAY/1 OFFER ' + JSON.stringify({
      v: 1, id: this.displayId, name: this.displayName, port: this.port,
      fp: '', pairing: 'code', host: ip, cert: this.certPem
    });
    const tick = async (): Promise<void> => {
      try {
        await udp.send({ data: payload, address: { address: '255.255.255.255', port: 47655, family: 1 } });
      } catch (e) {
        console.warn('[display] 广播失败：' + JSON.stringify(e));
      }
    };
    await tick();
    this.offerTimer = setInterval(() => {
      tick();
    }, 1500);
  }

  private handleConn(conn: socket.TLSSocketConnection): void {
    let pending: Uint8Array = new Uint8Array(0);
    let deviceId = '';
    let authed = false;
    let frameMeta: FrameMetaMsg | null = null;

    conn.on('message', (info: socket.SocketMessageInfo) => {
      pending = Codec.concat(pending, new Uint8Array(info.message));
      let frames: Frame[];
      try {
        const r = Codec.takeFrames(pending);
        frames = r.frames;
        pending = r.rest;
      } catch (e) {
        conn.close();
        return;
      }
      for (const f of frames) {
        if (f.type === T_JSON) {
          const msg = JSON.parse(Codec.text(f.payload)) as Object;
          const t = (msg as PairMsg).t;
          if (t === 'pair') {
            const p = msg as PairMsg;
            if (p.code !== this.code) {
              this.err(conn, 'code', '配对码不正确');
              continue;
            }
            deviceId = p.device_id;
            const token = Codec.hex(Codec.randomBytes(32));
            this.devices.set(deviceId, token);
            authed = true;
            const ok: PairOkMsg = {
              t: 'pair_ok', display_id: this.displayId, name: this.displayName,
              pubkey: '', refresh_token: token,
              refresh_expires_at: Math.floor(Date.now() / 1000) + 30 * 86400,
              pairing_mode: 'code'
            };
            this.sendJson(conn, ok);
          } else if (t === 'auth_req') {
            const a = msg as AuthReqMsg;
            deviceId = a.device_id;
            const stored = this.devices.get(deviceId);
            if (a.ticket !== null && a.ticket.length > 0) {
              this.authOk(conn);
              authed = true;
            } else if (a.refresh_token !== null && stored !== undefined && stored === a.refresh_token) {
              authed = true;
              const next = Codec.hex(Codec.randomBytes(32));
              this.devices.set(deviceId, next);
              this.authOkWithRefresh(conn, next);
            } else {
              this.err(conn, 'auth', '需要重新配对');
            }
          } else if (t === 'frame_meta' && authed) {
            frameMeta = msg as FrameMetaMsg;
          } else if (t === 'ping') {
            const pong: PongMsg = { t: 'pong', ts: Math.floor(Date.now() / 1000) };
            this.sendJson(conn, pong);
          }
        } else if (f.type === T_BINARY && frameMeta !== null) {
          const meta = frameMeta;
          frameMeta = null;
          const ack: FrameAckMsg = {
            t: 'frame_ack', frame_id: meta.frame_id, received_at_ms: Date.now()
          };
          this.sendJson(conn, ack);
          if (this.onFrame !== null) {
            this.onFrame(f.payload);
          }
        }
      }
    });
    conn.on('close', () => {
      this.conns = Math.max(0, this.conns - 1);
      this.status();
    });
  }

  private authOk(conn: socket.TLSSocketConnection): void {
    const ok: AuthOkMsg = {
      t: 'auth_ok', session_ticket: Codec.hex(Codec.randomBytes(24)),
      ticket_expires_at: Math.floor(Date.now() / 1000) + 900,
      refresh_token: null, refresh_expires_at: null
    };
    this.sendJson(conn, ok);
  }

  private authOkWithRefresh(conn: socket.TLSSocketConnection, next: string): void {
    const ok: AuthOkMsg = {
      t: 'auth_ok', session_ticket: Codec.hex(Codec.randomBytes(24)),
      ticket_expires_at: Math.floor(Date.now() / 1000) + 900,
      refresh_token: next, refresh_expires_at: Math.floor(Date.now() / 1000) + 30 * 86400
    };
    this.sendJson(conn, ok);
  }

  private sendJson(conn: socket.TLSSocketConnection, value: Object): void {
    const bytes = Codec.encodeJson(value);
    const buf = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
    conn.send(buf);
  }

  private err(conn: socket.TLSSocketConnection, code: string, msg: string): void {
    const e: ErrMsg = { t: 'err', code: code, msg: msg };
    this.sendJson(conn, e);
  }

  async stop(): Promise<void> {
    if (this.offerTimer >= 0) {
      clearInterval(this.offerTimer);
      this.offerTimer = -1;
    }
    if (this.offer !== null) {
      this.offer.close();
      this.offer = null;
    }
    if (this.server !== null) {
      await this.server.close();
      this.server = null;
    }
  }
}

async function localIp(): Promise<string> {
  try {
    const net = await connection.getDefaultNet();
    const props = await connection.getConnectionProperties(net);
    for (const link of props.linkAddresses) {
      if (link.address.family === 1 && link.address.address !== '127.0.0.1') {
        return link.address.address;
      }
    }
  } catch (e) {
    console.warn('[display] 获取本机地址失败：' + JSON.stringify(e));
  }
  return '0.0.0.0';
}
