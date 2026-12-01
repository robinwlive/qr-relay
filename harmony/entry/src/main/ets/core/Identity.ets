import { cryptoFramework } from '@kit.CryptoArchitectureKit';
import { preferences } from '@kit.ArkData';
import { common } from '@kit.AbilityKit';
import { Codec } from './Codec';
import { errText } from './Errors';

/** Ed25519 设备身份：生成、持久化、挑战签名。 */
export class Identity {
  deviceId: string;
  name: string;
  pubKeyB64: string;
  private pubDer: Uint8Array;
  private priDer: Uint8Array;
  private priKey: cryptoFramework.PriKey;
  private signer: cryptoFramework.Sign;

  private constructor(deviceId: string, name: string, pubKeyB64: string, pubDer: Uint8Array, priDer: Uint8Array,
    priKey: cryptoFramework.PriKey) {
    this.deviceId = deviceId;
    this.name = name;
    this.pubKeyB64 = pubKeyB64;
    this.pubDer = pubDer;
    this.priDer = priDer;
    this.priKey = priKey;
    this.signer = cryptoFramework.createSign('Ed25519');
  }

  static async loadOrCreate(ctx: common.Context, fallbackName: string): Promise<Identity> {
    const pref = await preferences.getPreferences(ctx, 'qrrelay');
    const raw = await pref.get('identity', '') as string;
    if (raw.length > 0) {
      try {
        return await Identity.fromJson(raw, fallbackName);
      } catch (e) {
        console.error('[identity] 恢复失败，重新生成：' + errText(e as Object));
      }
    }
    const id = await Identity.generate(fallbackName);
    await pref.put('identity', id.toJson());
    await pref.flush();
    return id;
  }

  private static async fromJson(raw: string, fallbackName: string): Promise<Identity> {
    const o = JSON.parse(raw) as StoredIdentity;
    let pubDer: Uint8Array;
    let priDer: Uint8Array;
    if (o.pub_b64 !== undefined && o.pub_b64.length > 0 && o.pri_b64 !== undefined && o.pri_b64.length > 0) {
      pubDer = Codec.fromB64(o.pub_b64);
      priDer = Codec.fromB64(o.pri_b64);
    } else {
      // 兼容旧版本：之前存的是 PEM 文本，convertKey 要 DER。
      pubDer = pemToDer(o.pub_pem ?? '');
      priDer = pemToDer(o.pri_pem ?? '');
    }
    const gen = cryptoFramework.createAsyKeyGenerator('Ed25519');
    const kp = await gen.convertKey({ data: pubDer }, { data: priDer });
    return new Identity(o.device_id, o.name.length > 0 ? o.name : fallbackName,
      Codec.standardB64(rawPub(pubDer)), pubDer, priDer, kp.priKey);
  }

  private static async generate(name: string): Promise<Identity> {
    const gen = cryptoFramework.createAsyKeyGenerator('Ed25519');
    const kp = gen.generateKeyPairSync();
    const pubDer = kp.pubKey.getEncoded().data;
    const priDer = kp.priKey.getEncoded().data;
    const rawKey = rawPub(pubDer);
    const digest = await Codec.sha256(rawKey);
    const deviceId = Codec.hex(digest.slice(0, 8));
    return new Identity(deviceId, name, Codec.standardB64(rawKey), pubDer, priDer, kp.priKey);
  }

  /** 对 `qrrelay-auth-v1|nonce|device_id` 签名，返回 base64。 */
  async signChallenge(nonce: string): Promise<string> {
    const msg = Codec.utf8('qrrelay-auth-v1|' + nonce + '|' + this.deviceId);
    await this.signer.init(this.priKey);
    const sig = await this.signer.sign({ data: msg });
    return Codec.standardB64(sig.data);
  }

  toJson(): string {
    const o: StoredIdentity = {
      device_id: this.deviceId, name: this.name,
      pub_b64: Codec.standardB64(this.pubDer), pri_b64: Codec.standardB64(this.priDer)
    };
    return JSON.stringify(o);
  }

  async setName(ctx: common.Context, name: string): Promise<void> {
    this.name = name;
    const pref = await preferences.getPreferences(ctx, 'qrrelay');
    await pref.put('identity', this.toJson());
    await pref.flush();
  }
}

interface StoredIdentity {
  device_id: string;
  name: string;
  pub_b64?: string;
  pri_b64?: string;
  pub_pem?: string;
  pri_pem?: string;
}

/** 旧格式兼容：PEM 文本 → DER 字节。 */
function pemToDer(pem: string): Uint8Array {
  const lines = pem.split('\n').filter((l: string) => !l.startsWith('-----') && l.trim().length > 0);
  return Codec.fromB64(lines.join(''));
}

/** Ed25519 的 SPKI DER 末 32 字节就是原始公钥。 */
function rawPub(spkiDer: Uint8Array): Uint8Array {
  if (spkiDer.length < 32) {
    throw new Error('Ed25519 公钥长度异常：' + spkiDer.length);
  }
  return spkiDer.slice(spkiDer.length - 32);
}
