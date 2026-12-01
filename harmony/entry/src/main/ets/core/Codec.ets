import { util } from '@kit.ArkTS';
import { cryptoFramework } from '@kit.CryptoArchitectureKit';

/** 帧类型：1=JSON，2=二进制画面。 */
export const T_JSON: number = 1;
export const T_BINARY: number = 2;
export const MAX_FRAME: number = 4 * 1024 * 1024;

const encoder = new util.TextEncoder();
const decoder = util.TextDecoder.create('utf-8');
const b64 = new util.Base64Helper();

export class Frame {
  type: number;
  payload: Uint8Array;

  constructor(type: number, payload: Uint8Array) {
    this.type = type;
    this.payload = payload;
  }
}

export class Codec {
  static utf8(text: string): Uint8Array {
    return encoder.encodeInto(text);
  }

  static text(bytes: Uint8Array): string {
    return decoder.decodeWithStream(bytes);
  }

  static b64url(bytes: Uint8Array): string {
    return b64.encodeToStringSync(bytes).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  }

  static fromB64url(s: string): Uint8Array {
    let v = s.replace(/-/g, '+').replace(/_/g, '/');
    while (v.length % 4 !== 0) {
      v += '=';
    }
    return b64.decodeSync(v);
  }

  static standardB64(bytes: Uint8Array): string {
    return b64.encodeToStringSync(bytes);
  }

  static fromB64(s: string): Uint8Array {
    return b64.decodeSync(s);
  }

  static concat(a: Uint8Array, b: Uint8Array): Uint8Array {
    const out = new Uint8Array(a.length + b.length);
    out.set(a, 0);
    out.set(b, a.length);
    return out;
  }

  static encodeJson(value: Object): Uint8Array {
    const body = Codec.utf8(JSON.stringify(value));
    const out = new Uint8Array(body.length + 5);
    const len = body.length + 1;
    out[0] = (len >>> 24) & 0xff;
    out[1] = (len >>> 16) & 0xff;
    out[2] = (len >>> 8) & 0xff;
    out[3] = len & 0xff;
    out[4] = T_JSON;
    out.set(body, 5);
    return out;
  }

  static encodeBinary(body: Uint8Array): Uint8Array {
    const out = new Uint8Array(body.length + 5);
    const len = body.length + 1;
    out[0] = (len >>> 24) & 0xff;
    out[1] = (len >>> 16) & 0xff;
    out[2] = (len >>> 8) & 0xff;
    out[3] = len & 0xff;
    out[4] = T_BINARY;
    out.set(body, 5);
    return out;
  }

  /**
   * 从累计缓冲里尽量多地切出完整帧。
   * 返回 [帧列表, 剩余未消费字节]。
   */
  static takeFrames(pending: Uint8Array): FrameResult {
    const frames: Frame[] = [];
    let off = 0;
    let len = pending.length;
    while (len >= 5) {
      const n = ((pending[off] << 24) | (pending[off + 1] << 16) | (pending[off + 2] << 8) | pending[off + 3]) >>> 0;
      if (n === 0 || n > MAX_FRAME || n < 1) {
        throw new Error('bad frame length ' + n);
      }
      if (len < 4 + n) {
        break;
      }
      const type = pending[off + 4];
      const payload = pending.slice(off + 5, off + 4 + n);
      frames.push(new Frame(type, payload));
      off += 4 + n;
      len -= 4 + n;
    }
    return new FrameResult(frames, pending.slice(off));
  }

  static hex(bytes: Uint8Array): string {
    let s = '';
    for (let i = 0; i < bytes.length; i++) {
      s += bytes[i].toString(16).padStart(2, '0');
    }
    return s;
  }

  static randomBytes(n: number): Uint8Array {
    const r = cryptoFramework.createRandom();
    const blob = r.generateRandomSync(n);
    return blob.data;
  }

  static async sha256(bytes: Uint8Array): Promise<Uint8Array> {
    const md = cryptoFramework.createMd('SHA256');
    await md.update({ data: bytes });
    const d = await md.digest();
    return d.data;
  }

  /** DER 转 PEM（标签如 PUBLIC KEY / PRIVATE KEY / CERTIFICATE）。 */
  static pem(label: string, der: Uint8Array): string {
    const b = Codec.standardB64(der);
    let out = '-----BEGIN ' + label + '-----\n';
    for (let i = 0; i < b.length; i += 64) {
      out += b.substring(i, Math.min(i + 64, b.length)) + '\n';
    }
    out += '-----END ' + label + '-----';
    return out;
  }
}

export class FrameResult {
  frames: Frame[];
  rest: Uint8Array;

  constructor(frames: Frame[], rest: Uint8Array) {
    this.frames = frames;
    this.rest = rest;
  }
}
