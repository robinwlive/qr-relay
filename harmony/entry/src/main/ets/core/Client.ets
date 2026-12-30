import { abilityAccessCtrl, common } from '@kit.AbilityKit';
import { photoAccessHelper } from '@kit.MediaLibraryKit';
import { fileIo } from '@kit.CoreFileKit';
import { dataSharePredicates } from '@kit.ArkData';
import { Codec, T_JSON } from './Codec';
import { Identity } from './Identity';
import { TlsClient, MessageQueue } from './Transport';
import {
  AuthMsg, BaseMsg, AuthOkMsg, AuthReqMsg, ChallengeMsg, DisplayOffer, ErrMsg, FrameAckMsg,
  FrameMetaMsg, PairMsg, PairOkMsg, PairedDisplay
} from './Types';

const VERSION: number = 1;

/** 显示端配对二维码/URI 的解析结果。 */
export function parsePairUri(uri: string): DisplayOffer {
  if (!uri.startsWith('qrrelay://pair?')) {
    throw new Error('不是 QR Relay 配对码');
  }
  const q = uri.substring('qrrelay://pair?'.length);
  const params: Map<string, string> = new Map<string, string>();
  for (const kv of q.split('&')) {
    const i = kv.indexOf('=');
    if (i > 0) {
      params.set(kv.substring(0, i), decodeURIComponent(kv.substring(i + 1)));
    }
  }
  const host = params.get('h');
  const port = Number(params.get('p'));
  const fp = params.get('f');
  if (host === undefined || fp === undefined || !(port > 0)) {
    throw new Error('配对码缺少地址信息');
  }
  const certB64 = params.get('c');
  const offer: DisplayOffer = {
    v: 1,
    id: 'qr-' + fp.substring(0, 8),
    name: '扫码目标 ' + host,
    port: port,
    fp: fp,
    pairing: params.get('m') !== undefined ? params.get('m') as string : 'auto',
    host: host,
    cert: certB64 !== undefined ? Codec.text(Codec.fromB64url(certB64)) : undefined
  };
  return offer;
}

/** 手机端协议客户端：配对、鉴权、发帧。 */
export class RelayClient {
  private identity: Identity;

  constructor(identity: Identity) {
    this.identity = identity;
  }

  async pair(offer: DisplayOffer, code: string | null): Promise<PairedDisplay> {
    if (offer.host === undefined || offer.cert === undefined || offer.cert.length === 0) {
      throw new Error('显示端没有提供证书，请升级桌面端后重试');
    }
    const t = new TlsClient();
    const q = new MessageQueue();
    t.setHandler((type: number, payload: Uint8Array) => {
      if (type === T_JSON) {
        q.push(JSON.parse(Codec.text(payload)) as Object);
      }
    });
    try {
      console.log('[pair] 连接 ' + offer.host + ':' + offer.port);
      await t.connect(offer.host, offer.port, offer.cert);
      console.log('[pair] TLS 已建立，发送配对请求');
      const msg: PairMsg = {
        t: 'pair', v: VERSION, device_id: this.identity.deviceId, name: this.identity.name,
        pubkey: this.identity.pubKeyB64, platform: 'harmonyos', code: code, nonce: null
      };
      await t.sendJson(msg);
      const reply = await q.next(10000);
      console.log('[pair] 收到响应 ' + JSON.stringify(reply));
      if (isErr(reply)) {
        throw new Error(errText(reply));
      }
      const ok = reply as PairOkMsg;
      const now = Math.floor(Date.now() / 1000);
      const pd: PairedDisplay = {
        id: ok.display_id,
        name: ok.name,
        host: offer.host,
        port: offer.port,
        fingerprint: offer.fp,
        cert: offer.cert,
        deviceId: this.identity.deviceId,
        refreshToken: ok.refresh_token,
        refreshExpiresAt: ok.refresh_expires_at,
        ticket: '',
        ticketExpiresAt: 0,
        lastUsed: now
      };
      return pd;
    } finally {
      t.close();
    }
  }

  /** 建立一次已鉴权会话（配对/鉴权 + 发送帧在同一连接内完成）。 */
  async session(pd: PairedDisplay): Promise<RelaySession> {
    const t = new TlsClient();
    const q = new MessageQueue();
    t.setHandler((type: number, payload: Uint8Array) => {
      if (type === T_JSON) {
        q.push(JSON.parse(Codec.text(payload)) as Object);
      }
    });
    await t.connect(pd.host, pd.port, pd.cert);

    const now = Math.floor(Date.now() / 1000);
    const useTicket = pd.ticket.length > 0 && pd.ticketExpiresAt > now + 5;
    const req: AuthReqMsg = {
      t: 'auth_req', device_id: this.identity.deviceId,
      refresh_token: useTicket ? null : pd.refreshToken,
      ticket: useTicket ? pd.ticket : null
    };
    await t.sendJson(req);

    let refreshToken = pd.refreshToken;
    let refreshExpiresAt = pd.refreshExpiresAt;
    let authed: PairedDisplay | null = null;

    for (let round = 0; round < 3 && authed === null; round++) {
      const reply = await q.next(10000);
      if (isErr(reply)) {
        throw new Error(errText(reply));
      }
      const kind = (reply as BaseMsg).t;
      if (kind === 'challenge') {
        const c = reply as ChallengeMsg;
        const sig = await this.identity.signChallenge(c.nonce);
        const auth: AuthMsg = { t: 'auth', sig: sig };
        await t.sendJson(auth);
        continue;
      }
      if (kind === 'auth_ok') {
        const ok = reply as AuthOkMsg;
        if (ok.refresh_token !== undefined && ok.refresh_token !== null) {
          refreshToken = ok.refresh_token;
        }
        if (ok.refresh_expires_at !== undefined && ok.refresh_expires_at !== null) {
          refreshExpiresAt = ok.refresh_expires_at;
        }
        authed = {
          id: pd.id, name: pd.name, host: pd.host, port: pd.port, fingerprint: pd.fingerprint,
          cert: pd.cert, deviceId: pd.deviceId, refreshToken: refreshToken,
          refreshExpiresAt: refreshExpiresAt, ticket: ok.session_ticket,
          ticketExpiresAt: ok.ticket_expires_at, lastUsed: now
        };
        break;
      }
    }
    if (authed === null) {
      t.close();
      throw new Error('鉴权失败，请重新配对');
    }
    return new RelaySession(t, q, authed);
  }
}

/** 一次已鉴权的连接，用于发送一帧。 */
export class RelaySession {
  private t: TlsClient;
  private q: MessageQueue;
  /** 鉴权后更新过的配对信息（新的会话票据与刷新令牌）。 */
  paired: PairedDisplay;

  constructor(t: TlsClient, q: MessageQueue, paired: PairedDisplay) {
    this.t = t;
    this.q = q;
    this.paired = paired;
  }

  async sendFrame(image: Uint8Array, mime: string, ttlSec: number, senderName: string,
    probe: boolean = false): Promise<string | undefined> {
    const nowMs = Date.now();
    const meta: FrameMetaMsg = {
      t: 'frame_meta',
      frame_id: Codec.hex(Codec.randomBytes(8)),
      expires_at: Math.floor(nowMs / 1000) + ttlSec,
      sender_name: senderName,
      mime: mime,
      cropped: false,
      sent_at_ms: nowMs
    };
    if (probe) {
      meta.probe = true;
    }
    await this.t.sendJson(meta);
    await this.t.sendBinary(image);
    const ack = await this.q.next(15000);
    if (isErr(ack)) {
      throw new Error('显示端拒绝：' + errText(ack));
    }
    const ok = ack as FrameAckMsg;
    if (ok.t !== 'frame_ack') {
      throw new Error('未收到显示端确认');
    }
    return ok.text;
  }

  close(): void {
    this.t.close();
  }
}

function isErr(v: Object): boolean {
  return (v as ErrMsg).t === 'err';
}

function errText(v: Object): string {
  const e = v as ErrMsg;
  return e.code + '：' + e.msg;
}

/** 打开系统相册选择一张截图，返回字节与 MIME。 */
export async function pickImage(): Promise<PickResult> {
  console.info('[pick] 打开相册选择器');
  const picker = new photoAccessHelper.PhotoViewPicker();
  const options: photoAccessHelper.PhotoSelectOptions = {
    MIMEType: photoAccessHelper.PhotoViewMIMETypes.IMAGE_TYPE,
    maxSelectNumber: 1
  };
  const res = await picker.select(options);
  console.info('[pick] 选中 ' + res.photoUris.length + ' 张');
  if (res.photoUris.length === 0) {
    throw new Error('没有选择图片');
  }
  return readImageUri(res.photoUris[0]);
}

/** 读取一个图片 URI（相册 asset、分享进来的 file:// 均可），返回字节与 MIME。 */
export async function readImageUri(uri: string): Promise<PickResult> {
  console.info('[read] 打开 ' + uri);
  const file: fileIo.File = await fileIo.open(uri, fileIo.OpenMode.READ_ONLY);
  try {
    const stat: fileIo.Stat = await fileIo.stat(file.fd);
    console.info('[read] 大小 ' + stat.size + ' 字节');
    const buf = new ArrayBuffer(stat.size);
    await fileIo.read(file.fd, buf);
    const lower = uri.toLowerCase();
    let mime = 'image/jpeg';
    if (lower.endsWith('.png')) {
      mime = 'image/png';
    } else if (lower.endsWith('.webp')) {
      mime = 'image/webp';
    } else if (lower.endsWith('.gif')) {
      mime = 'image/gif';
    }
    return { bytes: new Uint8Array(buf), mime: mime };
  } finally {
    await fileIo.close(file);
  }
}

/**
 * 取相册里最新的一张图片（微信截图后相册里的第一张），用于「发送最近一张截图」。
 * 需要 READ_IMAGEVIDEO 权限；未授权时先向用户申请。
 */
export async function pickLatestScreenshot(ctx: common.UIAbilityContext): Promise<PickResult> {
  const atManager = abilityAccessCtrl.createAtManager();
  console.info('[latest] 申请相册权限');
  const grant = await atManager.requestPermissionsFromUser(ctx, ['ohos.permission.READ_IMAGEVIDEO']);
  console.info('[latest] 授权结果 ' + JSON.stringify(grant.authResults));
  if (grant.authResults.length === 0 || grant.authResults[0] !== 0) {
    throw new Error('需要相册读取权限才能取最新截图');
  }
  const helper = photoAccessHelper.getPhotoAccessHelper(ctx);
  const predicates = new dataSharePredicates.DataSharePredicates();
  predicates.orderByDesc(photoAccessHelper.PhotoKeys.DATE_ADDED);
  const options: photoAccessHelper.FetchOptions = {
    fetchColumns: [photoAccessHelper.PhotoKeys.URI, photoAccessHelper.PhotoKeys.DISPLAY_NAME],
    predicates: predicates
  };
  const assets = await helper.getAssets(options);
  console.info('[latest] 相册数量 ' + assets.getCount());
  try {
    if (assets.getCount() === 0) {
      throw new Error('相册里还没有截图');
    }
    const asset = await assets.getFirstObject();
    return readImageUri(asset.uri);
  } finally {
    assets.close();
  }
}

export interface QrShot {
  shot: PickResult;
  paired: PairedDisplay;
}

/**
 * 从相册最近 N 张里找第一张能解出二维码的图。
 * 探测走显示端解码（probe=true），不上屏；找到后返回图片与更新过的配对信息。
 */
export async function findLatestQr(ctx: common.UIAbilityContext, identity: Identity, target: PairedDisplay,
  limit: number, onProgress: (msg: string) => void): Promise<QrShot | null> {
  const atManager = abilityAccessCtrl.createAtManager();
  const grant = await atManager.requestPermissionsFromUser(ctx, ['ohos.permission.READ_IMAGEVIDEO']);
  if (grant.authResults.length === 0 || grant.authResults[0] !== 0) {
    throw new Error('需要相册读取权限才能取最新截图');
  }
  const helper = photoAccessHelper.getPhotoAccessHelper(ctx);
  const predicates = new dataSharePredicates.DataSharePredicates();
  predicates.orderByDesc(photoAccessHelper.PhotoKeys.DATE_ADDED);
  const options: photoAccessHelper.FetchOptions = {
    fetchColumns: [photoAccessHelper.PhotoKeys.URI, photoAccessHelper.PhotoKeys.DISPLAY_NAME],
    predicates: predicates
  };
  const assets = await helper.getAssets(options);
  const client = new RelayClient(identity);
  const session = await client.session(target);
  try {
    const n = Math.min(assets.getCount(), limit);
    let i = 0;
    while (i < n) {
      const asset = await assets.getNextObject();
      if (asset === undefined || asset === null) {
        break;
      }
      i++;
      onProgress('检查第 ' + i + ' 张图片…');
      try {
        const shot = await readImageUri(asset.uri);
        console.info('[latest] 探测第 ' + i + ' 张，' + shot.bytes.length + ' 字节');
        const text = await session.sendFrame(shot.bytes, shot.mime, 15, identity.name, true);
        if (text !== undefined && text.length > 0) {
          console.info('[latest] 第 ' + i + ' 张有二维码：' + text);
          return { shot: shot, paired: session.paired };
        }
      } catch (e) {
        console.info('[latest] 第 ' + i + ' 张没有二维码：' + errText(e as Object));
      }
    }
    return null;
  } finally {
    assets.close();
    session.close();
  }
}

export interface PickResult {
  bytes: Uint8Array;
  mime: string;
}
