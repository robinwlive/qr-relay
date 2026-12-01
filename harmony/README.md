# 鸿蒙端（ArkTS）

手机 App 的双模式实现：**发送端**（截屏 → 选图 → 配对 → 推送）与**显示端**（手机当副屏）。

## 目录

```
entry/src/main/ets/
  core/Types.ets        协议消息（与 Rust serde 的 t 标签逐字段一致）
  core/Codec.ets        u32 长度 + 类型字节的帧编解码、base64url、sha256、PEM
  core/Identity.ets     Ed25519 身份（生成/持久化/签名）
  core/Store.ets        配对表（Preferences）
  core/Discovery.ets    UDP 广播发现（QRRELAY/1 DISCOVER / OFFER）
  core/Transport.ets    TLS 1.3 客户端（CA = 显示端从二维码/广播下发的证书）
  core/Client.ets       配对、鉴权（票据/刷新令牌）、发送、相册选图、最新截图
  core/DisplayServer.ets 手机显示模式：TLS 服务端 + UDP 广播 + 配对码
  pages/Index.ets       发送 / 显示 / 设置三个页签
  entryability/EntryAbility.ets
resources/rawfile/
  dev-cert.pem / dev-key.pem  手机显示模式的开发证书（ECDSA P-256，自签）
```

## 协议要点

- 连接：TCP + TLS 1.3，显示端使用自签证书，证书 PEM 通过 UDP `OFFER.cert` 或配对二维码的 `c=` 参数下发给手机，手机把它作为唯一受信 CA。
- 帧：`u32 大端长度（含类型字节） + 1 字节类型 + 负载`；`1` = JSON，`2` = 二进制图片。
- 配对：`pair{v,device_id,name,pubkey,platform,code,nonce}` → `pair_ok{display_id,name,pubkey,refresh_token,refresh_expires_at,pairing_mode}`。
- 重连：优先 `auth_req{ticket}`；其次 `auth_req{refresh_token}`（每次轮换）；都失效才回 `challenge` 走 Ed25519 签名。
- 发帧：`frame_meta{frame_id,expires_at,sender_name,mime,cropped,sent_at_ms}` + 二进制帧 → `frame_ack`。

## 截图的两种进入方式（AB 两条路）

- **A · 系统分享（Share Kit）**：微信里截屏 → 缩略图「分享」→ 选 QR Relay。App 通过 `ohos.want.action.sendData` + `general.image` 接收图片 URI，`EntryAbility` 把 URI 写进 `AppStorage`，首页监听后自动读取并推送，无需再点选图。
- **B · 发送最近一张**：首页「发送最近一张」按钮，经 `READ_IMAGEVIDEO` 运行时授权后，用 `photoAccessHelper` 按 `date_added` 倒序取最近 8 张，逐张以 `probe=true` 发给显示端只解码、不上屏；找到含二维码的那张再正常推送。没有一张含码时提示“最近 8 张图片里没有二维码”。
- 两者都走同一条发送链路（配对表 → TLS 鉴权 → `frame_meta` + 二进制），显示端行为一致。

## 构建

1. 安装 DevEco Studio（API 12 / HarmonyOS 5.0.0 及以上），打开本目录。
2. `File → Project Structure → Signing Configs` 勾选自动签名（首次需要华为账号）。
3. 运行到鸿蒙 6.0+ 真机（模拟器没有真实摄像头与 Wi-Fi 局域网环境）。

命令行编译（不签名，验证 ArkTS 与资源）：

```bash
cd harmony
DEVECO_SDK_HOME=/Applications/DevEco-Studio.app/Contents/sdk \
  /Applications/DevEco-Studio.app/Contents/tools/node/bin/node \
  /Applications/DevEco-Studio.app/Contents/tools/hvigor/bin/hvigorw.js \
  assembleHap --mode module -p product=default -p module=entry@default --no-daemon
# 产物：entry/build/default/outputs/default/entry-default-unsigned.hap
```

当前状态：**编译通过（0 error，仅警告）**，产物 200 KB；签名与真机安装需要在 DevEco 里配华为账号。

### 应用图标

`AppScope/resources/base/media/app_icon.png` 与 `entry/src/main/resources/base/media/icon.png`
都是**铺满 1024 画布**的全出血图，圆角交给系统蒙版去裁。

不要直接把 `crates/qrrelay-desktop/icons/icon.png` 拷过来：那是 macOS 母版，按 Apple icon grid
四周留了 96px 透明边（图形只占 832/1024）。鸿蒙桌面把整张 1024 当图标画布，透明边会一起算进去，
装到手机上就比系统图标小一圈（视觉上只有 81%）。母版改过之后重新生成：

```bash
python3 scripts/gen_harmony_icon.py              # 图形占 61%（默认）
python3 scripts/gen_harmony_icon.py --glyph 0.65 # 嫌图形小就调大，别超过 ~0.7
```

脚本除了裁掉透明边、把底色铺满画布，还会把**中间那块亮色图形单独放大到 `--glyph` 的占比**：
母版里图形只有 54%（450/832），放到鸿蒙桌面上偏空，系统图标一般落在 55%~62%。

开发证书**不入库**（含私钥，已被 `.gitignore` 挡住），clone 之后先跑一次生成：

```bash
cargo run -q -p qrrelay-core --example gen_dev_cert -- harmony/entry/src/main/resources/rawfile
```

## 分发

这个仓库只放源码，**不随附鸿蒙安装包**。鸿蒙不能把 hap 拷进手机直接装，包必须和签名、设备名单配套，所以下面四条路各有硬约束（2026-12 口径）：

| 路径 | 谁能用 | 硬约束 |
|------|--------|--------|
| 自动签名直装 | 开发调试 | AGC 里注册设备 UDID，一个账号**最多 100 台** |
| 邀请测试 | 个人开发者可以走 | ≤10000 人、≤30 个群组、≤100 个版本同时测、单轮**最长 90 天**；邀请码 30 天有效；停测后已装用户还能用 90 天；要 release 签名的 `.app` 并逐版本提审 |
| 指定设备发布 | **仅企业开发者** | 设备白名单由企业账号管理 |
| 公开测试 / 上架 | 所有开发者 | 公开测试 1000 万次下载 / 30 天；上架还要 APP 备案、资质、隐私声明 |

自己构建见上面的[构建](#构建)。注意 `harmony/build-profile.json5` 里 `signingConfigs` 是空的，靠 DevEco 的自动签名兜底，别人 clone 下来直接构建会缺签名。

测试资格目前没有公开的获取渠道，只支持自行构建安装。

## 已验证 / 未验证

- 已验证（host 侧）：协议层与 Rust 端字段一致，端到端链路在 macOS 上用 `qrrelay-sim` 跑通；UDP 发现报文格式与桌面端一致。
- 未验证（需 DevEco + 真机）：
  - `@kit.NetworkKit` 的 `TLSSocketServer` 在手机上的监听参数（`secureOptions.cert/key` 形式）与自签证书支持；
  - `scanBarcode.startScanForResult` 的返回字段与权限弹窗；
  - `PhotoViewPicker` 选图后 `fileIo` 读取该 URI 的可行性（媒体库 URI 可能需要先复制）；
  - 后台保活（长时任务/实况窗）在鸿蒙 6.0 的实际表现。
- 待办：
  - 手机显示模式改用“首次运行生成证书并存入 HUKS”，替换打包的开发证书；
  - 手机显示模式补 Ed25519 验签（当前仅凭配对码 + 刷新令牌，原型阶段够用）；
  - 分享入口（`sendData`）与“发送最近一张”（`READ_IMAGEVIDEO`）已接好，但需要在真机上验证系统分享面板是否会列出 QR Relay、分享 URI 的读取权限是否自动授予；
  - 手机显示模式的二维码出码（当前用 6 位配对码 + UDP 广播发现）。
