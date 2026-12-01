import { AbilityConstant, UIAbility, Want } from '@kit.AbilityKit';
import { window } from '@kit.ArkUI';
import { hilog } from '@kit.PerformanceAnalysisKit';

/**
 * 两个入口：
 * 1. 桌面图标启动；
 * 2. 系统分享面板把截图分享给 QR Relay（Share Kit，ohos.want.action.sendData）。
 * 分享进来的图片 URI 放进 AppStorage，Index 页监听后自动发送。
 */
export default class EntryAbility extends UIAbility {
  onCreate(want: Want, launchParam: AbilityConstant.LaunchParam): void {
    hilog.info(0x0000, 'qrrelay', 'EntryAbility onCreate');
    this.acceptShare(want);
  }

  onNewWant(want: Want, launchParam: AbilityConstant.LaunchParam): void {
    hilog.info(0x0000, 'qrrelay', 'EntryAbility onNewWant');
    this.acceptShare(want);
  }

  onWindowStageCreate(windowStage: window.WindowStage): void {
    windowStage.loadContent('pages/Index', (err) => {
      if (err.code) {
        hilog.error(0x0000, 'qrrelay', '加载首页失败：%{public}s', JSON.stringify(err));
      }
    });
  }

  /** 从分享 Want 里取出图片 URI。分享面板通常放在 ability.params.stream（字符串数组）。 */
  private acceptShare(want: Want): void {
    if (want === undefined || want === null) {
      return;
    }
    const params = want.parameters;
    let uri = '';
    if (params !== undefined && params !== null) {
      const stream = params['ability.params.stream'];
      if (typeof stream === 'string' && stream.length > 0) {
        uri = stream;
      } else if (Array.isArray(stream)) {
        const list = stream as string[];
        if (list.length > 0 && typeof list[0] === 'string') {
          uri = list[0];
        }
      }
    }
    if (uri.length === 0 && want.uri !== undefined && want.uri !== null && want.uri.length > 0) {
      uri = want.uri;
    }
    if (uri.length > 0) {
      hilog.info(0x0000, 'qrrelay', '收到分享图片：%{public}s', uri);
      AppStorage.setOrCreate<string>('sharedImageUri', uri);
    }
  }
}
