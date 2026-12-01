import { socket } from '@kit.NetworkKit';
import { Codec, Frame, FrameResult } from './Codec';
import { errText } from './Errors';

export type FrameHandler = (type: number, payload: Uint8Array) => void;

/** TLS 客户端：连接显示端，收发长度前缀帧。 */
export class TlsClient {
  private tls: socket.TLSSocket | null = null;
  private pending: Uint8Array = new Uint8Array(0);
  private onFrame: FrameHandler | null = null;

  async connect(host: string, port: number, caPem: string): Promise<void> {
    const tls = socket.constructTLSSocketInstance();
    this.tls = tls;
    tls.on('error', (err: Object) => {
      console.error('[tls] 错误：' + errText(err));
    });
    const opts: socket.TLSConnectOptions = {
      address: { address: host, port: port, family: 1 },
      secureOptions: { ca: [caPem] },
      timeout: 8000
    };
    // TLSSocket 不是从 TCPSocket 升级来的，connect 前必须先 bind 本地地址，
    // 否则报 2303600 No bind socket。
    try {
      await tls.bind({ address: '0.0.0.0', port: 0, family: 1 });
    } catch (e) {
      throw new Error('TLS 本地绑定失败：' + errText(e as Object));
    }
    try {
      await tls.connect(opts);
    } catch (e) {
      throw new Error('TLS 连接失败：' + errText(e as Object));
    }
    console.log('[tls] 已连接 ' + host + ':' + port);
    tls.on('message', (info: socket.SocketMessageInfo) => {
      this.feed(new Uint8Array(info.message));
    });
  }

  setHandler(h: FrameHandler): void {
    this.onFrame = h;
  }

  private feed(chunk: Uint8Array): void {
    this.pending = Codec.concat(this.pending, chunk);
    let result: FrameResult;
    try {
      result = Codec.takeFrames(this.pending);
    } catch (e) {
      console.error('[tls] 帧解析失败，断开：' + errText(e as Object));
      this.close();
      return;
    }
    this.pending = result.rest;
    if (this.onFrame !== null) {
      for (const f of result.frames) {
        this.onFrame(f.type, f.payload);
      }
    }
  }

  async sendRaw(bytes: Uint8Array): Promise<void> {
    if (this.tls === null) {
      throw new Error('连接未建立');
    }
    const buf = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
    await this.tls.send(buf);
  }

  async sendJson(value: Object): Promise<void> {
    await this.sendRaw(Codec.encodeJson(value));
  }

  async sendBinary(value: Uint8Array): Promise<void> {
    await this.sendRaw(Codec.encodeBinary(value));
  }

  close(): void {
    if (this.tls !== null) {
      try {
        this.tls.close();
      } catch (e) {
        console.warn('[tls] 关闭失败：' + errText(e as Object));
      }
      this.tls = null;
    }
  }
}

export class MessageQueue {
  private queue: Object[] = [];
  private waiters: Array<(m: Object) => void> = [];

  push(m: Object): void {
    const w = this.waiters.shift();
    if (w !== undefined) {
      w(m);
    } else {
      this.queue.push(m);
    }
  }

  next(timeoutMs: number): Promise<Object> {
    if (this.queue.length > 0) {
      return Promise.resolve(this.queue.shift() as Object);
    }
    return new Promise<Object>((resolve, reject) => {
      let done = false;
      const timer = setTimeout(() => {
        if (!done) {
          done = true;
          reject(new Error('等待显示端响应超时'));
        }
      }, timeoutMs);
      this.waiters.push((m: Object) => {
        if (!done) {
          done = true;
          clearTimeout(timer);
          resolve(m);
        }
      });
    });
  }
}
