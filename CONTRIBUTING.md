# 参与开发

这份文档写的是这个仓库**现在真实能跑的流程**，不是理想流程。命令都跟着仓库里的代码和脚本走，改了哪一步记得回来一起改。

先读 [README.md](README.md)：里面讲了这条链路为什么存在、「常驻服务 + 薄 UI」的运行模型、协议与配对的三条路，以及一节**已知问题**。已知问题里列出来的缺口不用再开 issue 确认一遍。

## 目录与分工

| 路径 | 内容 |
|:--|:--|
| `crates/qrrelay-core` | 协议帧、Ed25519 身份与签名、令牌/票据存储、TLS（自签 + 指纹锁定）、二维码识别与裁剪、UDP/mDNS 发现 |
| `crates/qrrelayd` | 显示端服务：TLS 长连接、配对/鉴权/令牌轮换、本地 HTTP 小前端、发现维护 |
| `crates/qrrelayd/ui` | 显示页与悬浮窗，原生 HTML/CSS/JS，无构建步骤 |
| `crates/qrrelay-sim` | 手机端的命令行参照实现，鸿蒙 ArkTS 端按它对齐 |
| `crates/qrrelay-desktop` | Tauri 桌面壳，内嵌 `qrrelayd`，另有托盘与悬浮窗 |
| `harmony/` | 鸿蒙工程（ArkTS，发送/显示双模式），细节见 [harmony/README.md](harmony/README.md) |
| `scripts/` | `bundle_macos.sh` 打 .app / .dmg，`gen_harmony_icon.py` 生成鸿蒙图标 |

工作区是一个 Cargo workspace，成员为 `qrrelay-desktop`、`qrrelay-core`、`qrrelayd`、`qrrelay-sim`。

## 环境

- **Rust**：stable 工具链即可，仓库没有 `rust-toolchain` 文件，全部 crate 是 edition 2021。装好后 `cargo fmt` 与 `cargo check` 都要能跑。
- **macOS 桌面端**：需要 Xcode Command Line Tools（打包脚本用到 `sips`、`iconutil`、`codesign`）。
- **鸿蒙端**：DevEco Studio（API 12 / HarmonyOS 5.0.0 及以上）。真机联调需要鸿蒙 6.0+ 的手机，模拟器没有真实摄像头与局域网环境。
- **图标脚本**：Python 3 + `numpy` + `Pillow`。

## 起显示端

显示端是唯一的服务端，一个进程里同时开 TCP `47653`（TLS）、HTTP `47654`（显示页与管理接口）、UDP `47655`（局域网发现）。

```bash
cargo run -p qrrelayd -- --name "书桌 Mac"
```

启动参数只有五个：`--port`（默认 47653）、`--http-port`（默认 47654）、`--data-dir`、`--name`、`--pair-ttl`（默认 600 秒）。起完打开 <http://127.0.0.1:47654> 就是显示页；桌面壳的主窗口也是加载这个地址。

数据目录默认 `~/.qrrelay`，可用环境变量 `QRRELAY_DATA_DIR` 覆盖（测试或便携场景用）。里面有：

- `display.json`：显示端身份、TLS 证书与私钥、已配对设备、票据、刷新令牌哈希、配对模式与配对码，权限 0600，写临时文件再 rename。
- `debug-frame-*.bin`：解不出二维码时落盘的原始帧，用于排查。**这是已知缺口**，和「不落盘」的目标冲突，正式版应关掉。

## 手机端参照实现

`qrrelay-sim` 是手机端的协议参照实现。改协议时先在它上面跑通，再对齐 ArkTS，能省掉真机反复装包的循环。

```bash
# 发现（UDP 广播，等 OFFER）
cargo run -p qrrelay-sim -- discover --timeout 2000

# 配对：自动发现 / 6 位配对码 / 扫出来的 qrrelay:// 链接
cargo run -p qrrelay-sim -- pair --discover
cargo run -p qrrelay-sim -- pair --code 123456
cargo run -p qrrelay-sim -- pair --uri 'qrrelay://pair?v=1&h=192.168.1.10&p=47653&f=...'

# 发一张整屏截图（显示端自己找码、裁剪、放大）
cargo run -p qrrelay-sim -- send --file /tmp/shot.png --ttl 120

# 只探测不上屏：加 --probe，显示端只解码、回 frame_ack
cargo run -p qrrelay-sim -- send --file /tmp/shot.png --probe

# 监听目录，有新图就发（手机端「截屏 → 自动接力」的模拟）
cargo run -p qrrelay-sim -- watch --dir ~/Desktop/shots --ttl 120
```

配对结果存在 `~/.qrrelay/sim-paired.json`。`--display <id>` 可以指定发到哪一块显示端，不指定就用 `lastUsed` 最近的那个。

## 鸿蒙端

### 构建与安装

用 DevEco Studio 打开 `harmony/`，在 `File → Project Structure → Signing Configs` 勾选自动签名（首次要华为账号），然后运行到真机。未签名产物装不上，只能验证编译。

命令行只想验证 ArkTS 与资源时：

```bash
cd harmony
DEVECO_SDK_HOME=/Applications/DevEco-Studio.app/Contents/sdk \
  /Applications/DevEco-Studio.app/Contents/tools/node/bin/node \
  /Applications/DevEco-Studio.app/Contents/tools/hvigor/bin/hvigorw.js \
  assembleHap --mode module -p product=default -p module=entry@default --no-daemon
# 产物：entry/build/default/outputs/default/entry-default-unsigned.hap
```

装机走 DevEco 自动签名产出的已签名 hap（未签名那个装不上），连上真机后：

```bash
hdc list targets
hdc install -r <DevEco 签名产出的 hap 路径>
```

`build-profile.json5` 里 `compatibleSdkVersion` 是 `5.0.0(12)`，`targetSdkVersion` 是 `26.0.1`；实际验收机型是 KLE-AL00U（API 26）。

### 首次联调前必须生成开发证书

手机显示模式要跑 TLS 服务端，得先有一张自签证书。证书含私钥，**已被 `.gitignore` 排除，绝不能提交**（`/harmony/entry/src/main/resources/rawfile/dev-cert.pem` 与 `dev-key.pem`）：

```bash
cargo run -q -p qrrelay-core --example gen_dev_cert -- harmony/entry/src/main/resources/rawfile
```

参数是输出目录，省略时默认就是 `harmony/entry/src/main/resources/rawfile`。脚本生成 ECDSA P-256 自签证书（CN/SAN 为 `qrrelay.local`），写出 `dev-cert.pem` 与 `dev-key.pem`。clone 之后没跑过这一步，手机显示模式起不来——这是新人最常踩的坑。

### 图标

桌面端母版 `crates/qrrelay-desktop/icons/icon.png` 四周有约 10% 透明边（Apple icon grid），直接拷去鸿蒙会显得小一圈。母版改过之后重新生成：

```bash
python3 scripts/gen_harmony_icon.py               # 默认 --glyph 0.61
python3 scripts/gen_harmony_icon.py --glyph 0.65  # 别超过 ~0.7
```

脚本会把两处一起写掉：`harmony/AppScope/resources/base/media/app_icon.png` 和 `harmony/entry/src/main/resources/base/media/icon.png`，都是 1024 全出血。`--glyph` 必须大于 0.54，否则盖不住原图形会出现重影。

## 改协议的规矩

协议的真相在两端各有一份实现，必须一起改，否则就是「Rust 通了、手机连不上」这种最难查的问题：

- Rust 侧：`crates/qrrelay-core/src/proto.rs`，以及用到它的 `qrrelayd`、`qrrelay-sim`。
- ArkTS 侧：`harmony/entry/src/main/ets/core/Types.ets`（与 Rust serde 的 `t` 标签逐字段一致）、`Codec.ets`、`Transport.ets`、`Client.ets`，显示模式还要看 `DisplayServer.ets`。

几条不能随手破的约束：

- 帧格式是 `u32 大端长度（含类型字节）+ 1 字节类型 + 负载`，`1` 为 JSON、`2` 为二进制图，单帧上限 4MB。
- 连上 `47653` 的第一条消息必须是 `pair` 或 `auth_req`，否则回 `bad_state`。
- 新增字段给默认值，别改已有字段的语义；`t` 标签是两端的连接点。
- 证书 SAN 里必须带 IP。鸿蒙 `TLSSocket` 按连接地址校验主机名，只有 DNS 名时用 IP 连接会握手失败。

改完至少跑一遍 `qrrelay-sim` 的 discover → pair → send，再用真机确认同样的链路。协议改动请把两端的改动和验证结果都写进 PR 描述。

## 提交前

```bash
cargo fmt
cargo check --workspace --exclude qrrelay-desktop
```

`.github/workflows/ci.yml` 比这两条更严：Linux 上跑 `cargo fmt --all --check`、`cargo clippy --workspace --exclude qrrelay-desktop --all-targets -- -D warnings` 和 `cargo test --workspace --exclude qrrelay-desktop`，macOS 上单独 `cargo check -p qrrelay-desktop`。想本地一次过 CI，照着整组跑：

```bash
cargo fmt --all --check
cargo clippy --workspace --exclude qrrelay-desktop --all-targets -- -D warnings
cargo test --workspace --exclude qrrelay-desktop
cargo check -p qrrelay-desktop
```

`qrrelay-desktop` 依赖 Tauri 与系统 WebView 构建链，在 CI/无桌面环境里容易卡住，所以本地快速校验先排除它；动了桌面壳的代码，自己再单独 `cargo build -p qrrelay-desktop` 或走打包脚本验一遍：

```bash
./scripts/bundle_macos.sh --dmg
open "dist/QR Relay.app"
```

动了 ArkTS 就再跑一次 `hvigorw assembleHap`，别只靠 IDE 的增量编译。

### 不要提交的东西

- `target/`、`dist/`、`harmony/.hvigor/`、`harmony/build/`、`entry/build/`、`oh_modules/`、`node_modules/`。
- 任何 `.pem` 私钥：`dev-cert.pem`、`dev-key.pem`。
- `harmony/.sign/`（本机签名配置）、`.idea/`、`*.iml`、`.DS_Store`。

提交前用 `git status` 和 `git diff --cached` 过一眼，确认没有被忽略规则漏掉的本机文件。

## 提交信息

- **用中文写**，和仓库里已有的说明、注释、日志保持一致。
- **一个提交只做一件事**。改协议、修 bug、调图标、改文档分开提交，回滚和 review 都靠这个。
- 第一行说清做了什么，需要时在正文补「为什么」和「怎么验证的」。不要写「update」「fix bug」这种。
- 改动了行为、命令或配置时，`README.md` 与 `README.en.md` 两版一起改，别只更新一边。

## Pull Request

- 从 `main` 切分支，一个 PR 对应一个主题。
- 描述里写清：改了哪一端、在哪个平台验过、怎么复现验证、有没有碰协议。
- 涉及 UI 的贴一张截图；涉及连接的贴 `cargo run -p qrrelayd` 的日志片段（脱敏后）。
- 没验过的平台不要写成「已通过」，写「未验收」就够了——README 里也是这么记的。
- 性能/成功率相关的改动（自动发现成功率、配对耗时、截屏到显示的时延、扫码识别率），给数字，别给「感觉快了不少」。

## Issue

提问题请用 `.github/ISSUE_TEMPLATE/` 里的表单：缺陷报告会要复现步骤、环境（含显示端运行方式与鸿蒙 API 版本）、是否已配对和日志；功能建议要的是问题、方案、替代方案。

贴日志时注意两件事：`display.json` 里有 TLS 私钥，`debug-frame-*.bin` 里是你收到过的原始截图（上面可能就是登录二维码）。公开前删掉或打码。

## 许可

本项目以 **AGPL-3.0**（GNU Affero General Public License v3.0）发布，见 [LICENSE](LICENSE)。

你提交贡献（代码、文档、图标、issue 里的方案）即表示同意以 AGPL-3.0 授权本项目使用与再分发。仓库没有单独的 CLA，也不需要签。
