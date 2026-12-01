import { preferences } from '@kit.ArkData';
import { common } from '@kit.AbilityKit';
import { PairedDisplay } from './Types';

/** 本机偏好：已配对显示端列表与设置。 */
export class Store {
  private pref: preferences.Preferences;

  private constructor(pref: preferences.Preferences) {
    this.pref = pref;
  }

  static async open(ctx: common.Context): Promise<Store> {
    return new Store(await preferences.getPreferences(ctx, 'qrrelay'));
  }

  async paired(): Promise<PairedDisplay[]> {
    const raw = await this.pref.get('paired', '[]') as string;
    try {
      const list = JSON.parse(raw) as PairedDisplay[];
      // 最近用过的排在前面，发送时默认选它。
      list.sort((a: PairedDisplay, b: PairedDisplay) => b.lastUsed - a.lastUsed);
      return list;
    } catch (e) {
      return [];
    }
  }

  async savePaired(list: PairedDisplay[]): Promise<void> {
    await this.pref.put('paired', JSON.stringify(list));
    await this.pref.flush();
  }

  async upsertPaired(d: PairedDisplay): Promise<PairedDisplay[]> {
    const list = await this.paired();
    const next: PairedDisplay[] = [];
    let replaced = false;
    for (const item of list) {
      if (item.id === d.id) {
        next.push(d);
        replaced = true;
      } else {
        next.push(item);
      }
    }
    if (!replaced) {
      next.push(d);
    }
    await this.savePaired(next);
    return next;
  }

  async removePaired(id: string): Promise<PairedDisplay[]> {
    const next = (await this.paired()).filter((x: PairedDisplay) => x.id !== id);
    await this.savePaired(next);
    return next;
  }

  async setString(key: string, value: string): Promise<void> {
    await this.pref.put(key, value);
    await this.pref.flush();
  }

  async getString(key: string, def: string): Promise<string> {
    return await this.pref.get(key, def) as string;
  }
}
