import { common, bundleManager } from '@kit.AbilityKit';
import { deviceInfo } from '@kit.BasicServicesKit';
import { image } from '@kit.ImageKit';
import { scanBarcode, scanCore } from '@kit.ScanKit';
import { Identity } from '../core/Identity';
import { Store } from '../core/Store';
import { Discovery } from '../core/Discovery';
import { DisplayOffer, PairedDisplay } from '../core/Types';
import { findLatestQr, parsePairUri, pickImage, pickLatestScreenshot, readImageUri, RelayClient, RelaySession } from '../core/Client';
import { DisplayServer } from '../core/DisplayServer';
import { errText } from '../core/Errors';
import { BUILD_TIME } from '../core/BuildInfo';

@Entry
@Component
struct Index {
  @State tab: number = 0;
  @State status: string = '就绪';
  @State offers: DisplayOffer[] = [];
  @State paired: PairedDisplay[] = [];
  @State selectedId: string = '';
  @State code: string = '';
  @State displayRunning: boolean = false;
  @State displayCode: string = '------';
  @State displayStatus: string = '未启动';
  @State framePixmap: image.PixelMap | undefined = undefined;
  @State deviceName: string = '';
  @State versionName: string = '0.1.0';
  @State busy: boolean = false;
  /** 系统分享面板分享进来的图片 URI（EntryAbility 写入 AppStorage）。 */
  @StorageLink('sharedImageUri') @Watch('onSharedUri') sharedImageUri: string = '';

  private identity: Identity | null = null;
  private store: Store | null = null;
  private server: DisplayServer | null = null;

  aboutToAppear(): void {
    this.init();
  }

  private ctx(): common.UIAbilityContext {
    return getContext(this) as common.UIAbilityContext;
  }

  /** 默认设备名：优先系统市场名（如 HUAWEI Mate 60），其次产品型号。 */
  private defaultDeviceName(): string {
    const market = deviceInfo.marketName;
    if (market !== undefined && market.length > 0) {
      return market;
    }
    const model = deviceInfo.productModel;
    return (model !== undefined && model.length > 0) ? model : '鸿蒙手机';
  }

  async init(): Promise<void> {
    try {
      const defName = this.defaultDeviceName();
      this.identity = await Identity.loadOrCreate(this.ctx(), defName);
      if (this.identity.name.length === 0 || this.identity.name === '鸿蒙手机') {
        await this.identity.setName(this.ctx(), defName);
      }
      this.deviceName = this.identity.name;
      try {
        this.versionName = bundleManager.getBundleInfoForSelfSync(
          bundleManager.BundleFlag.GET_BUNDLE_INFO_DEFAULT).versionName;
      } catch (e) {
        console.warn('[app] 读取版本失败：' + errText(e as Object));
      }
      this.store = await Store.open(this.ctx());
      this.paired = await this.store.paired();
      if (this.selectedId.length === 0 && this.paired.length > 0) {
        this.selectedId = this.paired[0].id;
      }
      this.status = '已就绪 · ' + this.identity.deviceId;
      if (this.sharedImageUri.length > 0) {
        const uri = this.sharedImageUri;
        AppStorage.setOrCreate<string>('sharedImageUri', '');
        this.sendShared(uri);
      }
    } catch (e) {
      this.status = '初始化失败：' + JSON.stringify(e);
    }
  }

  build() {
    Column() {
      Row() {
        Text('QR Relay').fontSize(22).fontWeight(FontWeight.Bold).fontColor('#2B2620')
        Blank()
        Text(this.status).fontSize(12).fontColor('#6B6259').maxLines(2).textAlign(TextAlign.End).width('60%')
      }.width('100%').padding({ left: 20, right: 20, top: 16, bottom: 8 })

      Tabs({ barPosition: BarPosition.Start }) {
        TabContent() { this.sendTab() }.tabBar('发送')
        TabContent() { this.displayTab() }.tabBar('显示')
        TabContent() { this.settingsTab() }.tabBar('设置')
      }.width('100%').layoutWeight(1).barMode(BarMode.Fixed)
    }.width('100%').height('100%').backgroundColor('#FAF8F5')
  }

  @Builder
  sendTab() {
    Scroll() {
      Column({ space: 14 }) {
        Text('1 · 找到显示端').fontSize(15).fontWeight(FontWeight.Medium)
        Row({ space: 10 }) {
          Button('自动发现').onClick(() => this.scan())
          Button('扫码配对').backgroundColor('#E8532E').onClick(() => this.scanPairCode())
        }.width('100%')

        if (this.offers.length === 0) {
          Text('还没有发现设备。确保电脑上的 QR Relay 显示端在运行，且两台设备在同一 Wi-Fi。')
            .fontSize(12).fontColor('#8A8079')
        } else {
          ForEach(this.offers, (o: DisplayOffer) => {
            Row() {
              Column() {
                Text(o.name).fontSize(15)
                Text((o.host ?? '') + ':' + o.port + ' · ' + (o.pairing === 'code' ? '配对码模式' : '自动模式'))
                  .fontSize(11).fontColor('#8A8079')
              }.alignItems(HorizontalAlign.Start).layoutWeight(1)
              Button(this.isPaired(o.id) ? '已配对' : '配对')
                .backgroundColor(this.isPaired(o.id) ? '#E5DFD7' : '#E8532E')
                .fontColor(this.isPaired(o.id) ? '#8A8079' : Color.White)
                .onClick(() => this.pairOffer(o)).enabled(!this.busy && !this.isPaired(o.id))
            }.width('100%').padding(12).backgroundColor(Color.White).borderRadius(10)
          }, (o: DisplayOffer) => o.id)
        }

        if (this.code.length > 0) {
          TextInput({ placeholder: '显示端上的 6 位配对码', text: this.code })
            .onChange((v: string) => { this.code = v; })
            .type(InputType.Number).maxLength(6)
        }

        Divider()
        Text('2 · 选择截图并发送').fontSize(15).fontWeight(FontWeight.Medium)
        Text('微信登录二维码页面截屏后，在这里选最新截图；显示端会全屏显示，手机微信扫显示端屏幕。')
          .fontSize(12).fontColor('#8A8079')
        Row({ space: 10 }) {
          Button(this.busy ? '发送中…' : '选择截图并发送').layoutWeight(1)
            .onClick(() => this.sendShot()).enabled(!this.busy)
          Button('发送最近一张').layoutWeight(1).backgroundColor('#EFEAE4').fontColor('#2B2620')
            .onClick(() => this.sendLatest()).enabled(!this.busy)
        }.width('100%')
        Text('也可以在微信里截屏后点「分享」→ 选 QR Relay，App 收到图后自动推给显示端。')
          .fontSize(12).fontColor('#8A8079')

        if (this.paired.length > 0) {
          Divider()
          Text('已配对显示端').fontSize(15).fontWeight(FontWeight.Medium)
          ForEach(this.paired, (d: PairedDisplay) => {
            Row() {
              Column() {
                Text(d.name).fontSize(14)
                Text(d.host + ':' + d.port).fontSize(11).fontColor('#8A8079')
              }.alignItems(HorizontalAlign.Start).layoutWeight(1)
              Button(this.selectedId === d.id ? '已选' : '选它')
                .backgroundColor(this.selectedId === d.id ? '#E8532E' : '#EFEAE4')
                .fontColor(this.selectedId === d.id ? Color.White : '#2B2620')
                .onClick(() => { this.selectedId = d.id; })
            }.width('100%').padding(10).backgroundColor(Color.White).borderRadius(10)
          }, (d: PairedDisplay) => d.id)
        }
      }.padding(20).alignItems(HorizontalAlign.Start)
    }
  }

  @Builder
  displayTab() {
    Column({ space: 14 }) {
      Text('手机当副屏').fontSize(18).fontWeight(FontWeight.Medium)
      Text('启动后，手机以配对码模式等待；发送端发现它后输入下面的配对码即可。')
        .fontSize(12).fontColor('#8A8079')
      Text(this.displayCode).fontSize(44).fontWeight(FontWeight.Bold).letterSpacing(8).fontColor('#2B2620')
      Text(this.displayStatus).fontSize(12).fontColor('#8A8079')
      Row({ space: 10 }) {
        Button(this.displayRunning ? '停止' : '启动显示模式')
          .backgroundColor(this.displayRunning ? '#EFEAE4' : '#E8532E')
          .fontColor(this.displayRunning ? '#2B2620' : Color.White)
          .onClick(() => this.toggleDisplay())
        Button('换配对码').enabled(this.displayRunning)
          .onClick(() => { if (this.server !== null) { this.displayCode = this.server.rotateCode(); } })
      }
      if (this.framePixmap !== undefined) {
        Image(this.framePixmap).objectFit(ImageFit.Contain).width('100%').layoutWeight(1)
      } else {
        Column() {
          Text('等待画面…').fontSize(13).fontColor('#8A8079')
        }.layoutWeight(1)
      }
    }.padding(20).alignItems(HorizontalAlign.Start).height('100%')
  }

  @Builder
  settingsTab() {
    Column({ space: 14 }) {
      Text('设备').fontSize(15).fontWeight(FontWeight.Medium)
      if (this.identity !== null) {
        Text('ID：' + this.identity.deviceId).fontSize(12).fontColor('#8A8079')
      }
      TextInput({ placeholder: '设备名', text: this.deviceName })
        .onChange((v: string) => { this.deviceName = v; })
      Button('保存设备名').onClick(async () => {
        if (this.identity !== null) {
          await this.identity.setName(this.ctx(), this.deviceName);
          this.status = '设备名已保存';
        }
      })
      Divider()
      Text('已配对设备').fontSize(15).fontWeight(FontWeight.Medium)
      ForEach(this.paired, (d: PairedDisplay) => {
        Row() {
          Text(d.name + ' · ' + d.host).fontSize(13).layoutWeight(1)
          Button('移除').backgroundColor('#EFEAE4').fontColor('#C0392B')
            .onClick(() => this.forget(d.id))
        }.width('100%').padding(10).backgroundColor(Color.White).borderRadius(10)
      }, (d: PairedDisplay) => d.id)
      Divider()
      Text('同协议的其他端').fontSize(15).fontWeight(FontWeight.Medium)
      Text('macOS / Windows 桌面端已可用；安卓发送端与 Windows 安装包在后续版本。').fontSize(12).fontColor('#8A8079')
      Divider()
      Text('版本 ' + this.versionName + ' · 构建 ' + BUILD_TIME)
        .fontSize(11).fontColor('#B3A99C').width('100%').textAlign(TextAlign.Center)
      Text('QR Relay · 跨屏二维码接力')
        .fontSize(11).fontColor('#C7BEB2').width('100%').textAlign(TextAlign.Center)
    }.padding(20).alignItems(HorizontalAlign.Start)
  }

  async scan(): Promise<void> {
    this.status = '正在发现…';
    try {
      this.offers = await Discovery.scan(2500);
      this.status = this.offers.length > 0 ? `发现 ${this.offers.length} 台显示端` : '没有发现显示端';
    } catch (e) {
      this.status = '发现失败：' + errText(e as Object);
    }
  }

  async scanPairCode(): Promise<void> {
    try {
      const result = await scanBarcode.startScanForResult(this.ctx(), {
        scanTypes: [scanCore.ScanType.QR_CODE], enableMultiMode: false, enableAlbum: false
      });
      if (result.originalValue === undefined) {
        return;
      }
      const offer = parsePairUri(result.originalValue);
      await this.pairOffer(offer);
    } catch (e) {
      this.status = '扫码失败：' + JSON.stringify(e);
    }
  }

  async pairOffer(o: DisplayOffer): Promise<void> {
    if (this.identity === null || this.store === null) {
      return;
    }
    this.busy = true;
    this.status = '正在与 ' + o.name + ' 配对…';
    try {
      const client = new RelayClient(this.identity);
      const needCode = o.pairing === 'code' || this.code.length > 0;
      const pd = await client.pair(o, needCode ? this.code : null);
      this.paired = await this.store.upsertPaired(pd);
      this.selectedId = pd.id;
      this.status = '已配对：' + pd.name;
      this.offers = [];
    } catch (e) {
      this.status = '配对失败：' + errText(e as Object);
    } finally {
      this.busy = false;
    }
  }

  async sendShot(): Promise<void> {
    try {
      const shot = await pickImage();
      await this.sendBytes(shot.bytes, shot.mime);
    } catch (e) {
      console.error('[send] 选择截图失败：' + errText(e as Object) + ' raw=' + JSON.stringify(e));
      this.status = '发送失败：' + errText(e as Object);
    }
  }

  /** 取相册最新一张（微信截屏后就在第一张）直接发送。 */
  async sendLatest(): Promise<void> {
    this.busy = true;
    try {
      const target = this.currentTarget();
      if (target === undefined) {
        this.status = '还没有配对显示端';
        return;
      }
      if (this.identity === null || this.store === null) {
        this.status = '应用还没初始化完成';
        return;
      }
      this.status = '在最近 8 张图片里找二维码…';
      const found = await findLatestQr(this.ctx(), this.identity, target, 8, (msg: string) => {
        this.status = msg;
      });
      if (found === null) {
        this.status = '最近 8 张图片里没有二维码';
        return;
      }
      this.paired = await this.store.upsertPaired(found.paired);
      this.selectedId = found.paired.id;
      this.status = '找到二维码，正在发送…';
      await this.sendBytes(found.shot.bytes, found.shot.mime);
    } catch (e) {
      console.error('[send] 找最近二维码失败：' + errText(e as Object) + ' raw=' + JSON.stringify(e));
      this.status = '发送失败：' + errText(e as Object);
    } finally {
      this.busy = false;
    }
  }

  /** 分享面板进来的图片：读取并发送。 */
  async sendShared(uri: string): Promise<void> {
    try {
      this.status = '收到分享图片，准备发送…';
      const shot = await readImageUri(uri);
      await this.sendBytes(shot.bytes, shot.mime);
    } catch (e) {
      console.error('[send] 分享图片失败：' + errText(e as Object));
      this.status = '分享发送失败：' + errText(e as Object);
    }
  }

  onSharedUri(): void {
    if (this.sharedImageUri.length === 0) {
      return;
    }
    const uri = this.sharedImageUri;
    AppStorage.setOrCreate<string>('sharedImageUri', '');
    this.tab = 0;
    this.sendShared(uri);
  }

  async sendBytes(bytes: Uint8Array, mime: string): Promise<void> {
    if (this.identity === null || this.store === null) {
      return;
    }
    const target = this.currentTarget();
    if (target === undefined) {
      this.status = '先配对一台显示端（图片已收到，配对后再发送）';
      return;
    }
    this.busy = true;
    try {
      console.info('[send] 准备发送 ' + bytes.length + ' 字节 ' + mime + ' 到 ' + target.host + ':' + target.port);
      this.status = '发送 ' + bytes.length + ' 字节…';
      const client = new RelayClient(this.identity);
      const session: RelaySession = await client.session(target);
      await session.sendFrame(bytes, mime, 15, this.identity.name);
      const updated = session.paired;
      session.close();
      this.paired = await this.store.upsertPaired(updated);
      this.status = '已发送，显示端已全屏显示（15 秒后即焚）';
    } catch (e) {
      this.status = '发送失败：' + errText(e as Object);
    } finally {
      this.busy = false;
    }
  }

  isPaired(id: string): boolean {
    return this.paired.some((d: PairedDisplay) => d.id === id);
  }

  currentTarget(): PairedDisplay | undefined {
    if (this.selectedId.length > 0) {
      const hit = this.paired.find((d: PairedDisplay) => d.id === this.selectedId);
      if (hit !== undefined) {
        return hit;
      }
    }
    // 没显式选择时，默认最近一次连接过的显示端（paired 已按 lastUsed 倒序）。
    return this.paired.length > 0 ? this.paired[0] : undefined;
  }

  async forget(id: string): Promise<void> {
    if (this.store === null) {
      return;
    }
    this.paired = await this.store.removePaired(id);
    if (this.selectedId === id || this.paired.find((d: PairedDisplay) => d.id === this.selectedId) === undefined) {
      this.selectedId = this.paired.length > 0 ? this.paired[0].id : '';
    }
    this.status = '已移除设备';
  }

  async toggleDisplay(): Promise<void> {
    if (this.displayRunning) {
      if (this.server !== null) {
        await this.server.stop();
        this.server = null;
      }
      this.displayRunning = false;
      this.displayStatus = '未启动';
      this.framePixmap = undefined;
      return;
    }
    const server = new DisplayServer();
    server.onStatus = (t: string) => { this.displayStatus = t; };
    server.onFrame = (png: Uint8Array) => { this.showFrame(png); };
    try {
      await server.start(this.ctx(), this.deviceName.length > 0 ? this.deviceName : '鸿蒙副屏');
      this.server = server;
      this.displayRunning = true;
      this.displayCode = server.currentCode();
      this.displayStatus = '监听中';
    } catch (e) {
      this.displayStatus = '启动失败：' + JSON.stringify(e);
    }
  }

  async showFrame(png: Uint8Array): Promise<void> {
    try {
      const src: image.ImageSource = image.createImageSource(
        png.buffer.slice(png.byteOffset, png.byteOffset + png.byteLength));
      try {
        this.framePixmap = await src.createPixelMap();
      } finally {
        await src.release().catch((e: Error) => {
          console.warn('[display] 释放图片源失败：' + JSON.stringify(e));
        });
      }
    } catch (e) {
      this.displayStatus = '画面解码失败：' + JSON.stringify(e);
    }
  }
}
