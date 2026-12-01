import { socket } from '@kit.NetworkKit';
import { Codec } from './Codec';
import { DisplayOffer } from './Types';

export const DISCOVERY_PORT: number = 47655;

/** 局域网发现：UDP 广播 QRRELAY/1 DISCOVER，收集 OFFER。 */
export class Discovery {
  static async scan(timeoutMs: number): Promise<DisplayOffer[]> {
    const udp = socket.constructUDPSocketInstance();
    const found: Map<string, DisplayOffer> = new Map<string, DisplayOffer>();

    udp.on('message', (info: socket.SocketMessageInfo) => {
      const text = Codec.text(new Uint8Array(info.message));
      if (!text.startsWith('QRRELAY/1 OFFER ')) {
        return;
      }
      try {
        const offer = JSON.parse(text.substring('QRRELAY/1 OFFER '.length)) as DisplayOffer;
        if (offer.v === 1 && offer.id.length > 0) {
          found.set(offer.id, offer);
        }
      } catch (e) {
        console.warn('[discovery] 忽略无法解析的 OFFER：' + text);
      }
    });
    udp.on('error', (err: Object) => {
      console.error('[discovery] UDP 错误：' + JSON.stringify(err));
    });

    await udp.bind({ address: '0.0.0.0', port: 0, family: 1 });
    try {
      await udp.setExtraOptions({ broadcast: true });
    } catch (e) {
      console.warn('[discovery] 设置广播开关失败（继续尝试）：' + JSON.stringify(e));
    }

    const payload = 'QRRELAY/1 DISCOVER';
    const targets: string[] = ['255.255.255.255'];
    for (const t of targets) {
      try {
        await udp.send({ data: payload, address: { address: t, port: DISCOVERY_PORT, family: 1 } });
      } catch (e) {
        console.warn('[discovery] 广播失败 ' + t + '：' + JSON.stringify(e));
      }
    }

    await new Promise<void>((resolve) => setTimeout(resolve, timeoutMs));
    udp.off('message');
    udp.close();
    return Array.from(found.values());
  }
}
