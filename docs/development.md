[听键首页](../README.md)　/　[使用手册](guide.md)　/　**开发指南**

# 开发指南

[本地构建](#本机开发与联调) · [GitHub Actions](#常规构建用-github-actions) · [发布正式版](#发布正式版) · [代码结构](#代码结构) · [验证范围](#验证范围)

## 本机开发与联调

需要 macOS 图形登录会话、Xcode Command Line Tools、Rust Stable、Cargo、rustfmt 和 Clippy。运行时无需安装 Rust、Python 或脚本工具。常规打包直接使用仓库中的 ICNS。修改 SVG 后可在安装了 `rsvg-convert` 的开发机执行 `./scripts/icon.sh`。

```bash
./scripts/check.sh
open dist/TingKey.dmg
```

检查脚本执行格式、Clippy、测试、release 构建、签名和打包。随后校验 DMG 和两个 ZIP，将安装镜像只读挂载，把应用复制到临时目录，对比 ZIP 内的副本并检查签名、麦克风声明与音频输入权限，最后启动原生菜单并检查引导控件。仅打包可用 `./scripts/build.sh`。可通过 `CODE_SIGN_IDENTITY` 指定签名证书。编译测试均无需提供服务密钥。

如果 `dist/TingKey.app` 正在运行，脚本会保留该副本，把新应用放到 `dist/<版本号>/TingKey.app`，具体路径会打印在构建日志中。安装镜像和 ZIP 均包含新版本。调试时请按输出路径修改下方的 `app`。

```bash
app="dist/TingKey.app/Contents/MacOS/TingKey"
"$app" --diagnose
"$app" --smoke-test
"$app" --probe-tap
"$app" --probe-editor
tail -f "$HOME/Library/Logs/TingKey/TingKey.log"
```

- `--diagnose` 显示权限、配置可读性和识别方式。兼容模式另显示当前输入源和豆包检测结果。不会读取钥匙串或连接服务。
- `--smoke-test` 启动原生菜单，检查识别设置、首次授权、等待确认、重开后仍未生效和就绪状态。不注册登录项、不安装监听、不打开麦克风、不读取凭据。可加环境变量 `TINGKEY_SETUP_PREVIEW="$PWD/target/setup.png"` 测试窗口关闭和再显示，保存模拟引导界面。`TINGKEY_SETUP_STAGE` 可选 `initial`（默认）、`restart`、`repair` 或 `ready`。加上 `TINGKEY_MENU_PREVIEW="$PWD/target/menu.tiff"` 可导出菜单栏就绪图标。
- 修改 `resources/TingKey.svg` 后运行 `bash scripts/icon.sh` 生成 `resources/TingKey.icns`，需要 `librsvg` 的 `rsvg-convert`。常规打包直接使用仓库里的 ICNS。菜单栏和录音浮窗共用 `src/brand.rs` 里的配色。
- `--probe-tap` 在已有权限时创建并立即释放 CGEventTap，不进入监听循环、不发键。
- `--probe-editor` 运行后有 5 秒时间切到目标应用、把光标放进输入框。它使用与正式录音相同的控件预检，报告写入方式或未通过的原因，不读输入内容、不发键、不录音、不联网。预检通过后仍需试说，确认控件会响应和正确回报文字变化。命令行进程的辅助功能权限可能和已安装的听键不同。
- 日志在 `~/Library/Logs/TingKey/TingKey.log`，设置 `debug` 可查看状态转换。启动时若旧日志达到 1 MiB，会保留一份 `.log.1`。同一用户仅允许一个正常运行实例。
- 排查首字慢时，临时设置 `log_level = "debug"`，在空白输入框说一句长话，结束后恢复原日志级别。以麦克风开始录音为起点，`first_send_ms` 表示首包发出时间，`first_partial_ms` 表示首次收到可显示的中间结果，`first_confirmed_ms` 表示首次通过辅助功能确认已有文字。对照 `phase=Tail`（已松手）和 `phase=Transcribing`（已停止采集）可判断文字出现在哪个阶段。重连会再次记录首包时间。耗时不包含长按阈值，也不代表用户开口的准确时刻。

## 常规构建用 GitHub Actions

[macos.yml](../.github/workflows/macos.yml) 在 GitHub 托管的 [Apple Silicon runner](https://docs.github.com/en/actions/reference/runners/github-hosted-runners) 上使用 Rust Stable 构建。提交 PR、推送到 `main` 或 `master` 都会触发。自动构建首次使用 `macos-26`，如果 GitHub 无法分配机器，可在该次运行中选择「Re-run failed jobs」，重试时会用 `macos-15`。每次只请求一台 Mac。推送正式版标签时，优先复用主分支已验证的同一提交，通常只需 Linux 运行器完成发布。

在 [Actions → Build TingKey for macOS](https://github.com/jiangdengke/TingKey/actions/workflows/macos.yml) 选择「Run workflow」可以手动构建。手动构建和重试都使用所选镜像。勾选 **只读发布预检** 则只检查所选提交，找到产物后会跨运行下载四个文件、核对 SHA-256，并比对源码包中的 `Cargo.toml` 和 `Info.plist`。若缺少产物，运行摘要会说明正式打标签时需要补建。预检不会申请 macOS 运行器或创建 Release。

要回放历史构建，在 **回放历史构建** 填写所选分支历史中的完整提交 SHA，即可自动进入只读预检。这样可以用当前工作流检查旧包，无需重跑旧版构建。正式发布始终使用标签所指的提交。

在运行详情页的 **Artifacts** 下载所需文件，保留期为 14 天。

| 文件 | 内容 |
| --- | --- |
| `TingKey.dmg` | 推荐。拖放安装磁盘，含应用、「应用程序」快捷方式和中文安装说明 |
| `TingKey.zip` | 包含已做 ad-hoc 签名的 arm64 应用，解压后可安装 |
| `TingKey-source.zip` | 包含 Rust 源码、Cargo.lock、图标、配置、脚本和工作流 |
| `SHA256SUMS.txt` | 与本次构建的 DMG 和两个 ZIP 对应。把四个文件放在同一目录，执行 `shasum -a 256 -c SHA256SUMS.txt` 校验 |

Runner 执行 `bash scripts/check.sh --ci`，检查版本一致性、格式、Clippy、测试、release 构建和打包。脚本会重新解压，检查签名、arm64 架构、执行权限、Info.plist 和源码包中的关键文件。使用 [upload-artifact 的单文件直传](https://github.com/actions/upload-artifact) 保留原始 ZIP，避免二次打包。构建任务只有仓库读取权限，使用临时签名，不提交 Apple 公证。

云端不启动菜单、不申请系统权限。真实录音、服务鉴权、菜单交互、文字上屏及输入法恢复仍需在有图形会话的 Mac 上验证。

## 发布正式版

只有推送 `v主版本.次版本.修订号` 格式的标签才会触发发布。标签必须匹配 `Cargo.toml` 和 `resources/Info.plist` 的版本。预发布标签、分支推送和 PR 都不会创建 Release。

1. 更新版本、`Cargo.lock` 和 `CFBundleVersion`。可按[首版说明](releases/v0.4.1.md)的格式添加 `docs/releases/v版本号.md`，发布时会附在 GitHub 自动生成的更新记录之前。
2. 在 Mac 上运行 `./scripts/check.sh`，将待发布的提交推送到 `main`。确认本地 HEAD 就是待发布提交后执行以下命令。标签可以紧接着主分支推送，无需手动等构建结束。

```bash
version="$(plutil -extract CFBundleShortVersionString raw resources/Info.plist)"
git tag -a "v$version" -m "TingKey v$version"
git push origin "refs/tags/v$version"
```

3. 在 [Actions](https://github.com/jiangdengke/TingKey/actions/workflows/macos.yml) 查看标签运行摘要，确认所用的构建。只有最终发布任务获得 `contents: write`。该任务不检出或执行项目代码，会复核文件摘要、SHA-256 清单及远端标签指向，再通过 [GitHub CLI](https://cli.github.com/manual/gh_release_create) 创建 [Release](https://github.com/jiangdengke/TingKey/releases)。

### 如何避免重复构建

标签任务在 Linux 上检查版本，并用完整提交 SHA [查询构建记录](https://docs.github.com/en/rest/actions/workflow-runs#list-workflow-runs-for-a-workflow)。只接受本仓库同一工作流由 `main` 或 `master` 推送触发的成功构建，排除 PR、分叉仓库、手动运行和其他标签。

| 同一提交的主分支构建 | 标签任务的处理 |
| --- | --- |
| 构建成功，四个文件齐全且有效 | 锁定运行 ID 和四个产物 ID，[跨运行下载](https://github.com/actions/download-artifact/blob/v8.0.2/action.yml)，跳过 macOS 构建 |
| 正在排队或构建 | 每 15 秒复查一次。查询任务限时 50 分钟，超时即停止 |
| 尚无记录 | 给并发推送预留 30 秒，仍无记录时补建一次 |
| 构建失败、取消、缺少文件，或文件将在 10 分钟内过期 | 找不到其他合格构建时，由标签任务在 Mac 上完整构建一次 |
| 查询出错、下载校验失败或标签指向改变 | 停止发布，检查日志后重试 |

可运行 `bash tests/release-source.sh` 离线测试选择逻辑，需要 Bash、Cargo 和 jq。若只有发布任务失败，优先在 Actions 选择「Re-run failed jobs」，保留已通过的构建。

若运行器暂时不可用，可重跑原标签的工作流。发布任务发现已有同名 Release 或草稿时会停止，避免覆盖已上传的文件。正式版的[固定下载地址](https://github.com/jiangdengke/TingKey/releases/latest/download/TingKey.dmg)始终指向标记为 Latest 的版本。

## 代码结构

通过 [Just Talk 流式识别实现](https://github.com/whoamihappyhacking/just-talk-go/blob/46d4613a5b160b0d24260eb17fab51013d058b99/plugins/voice/asr.go) 和[断线处理](https://github.com/whoamihappyhacking/just-talk-go/blob/46d4613a5b160b0d24260eb17fab51013d058b99/plugins/voice/recovery.go) 核对协议，使用 Rust 独立实现。默认使用 `wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async` 和二遍识别。能安全实时更新时使用 100 ms 音频包，按[实时语音识别接口](https://docs.volcengine.com/docs/doubao-voice/bidirectional-streaming-automatic-speech-recognition-websocket?lang=zh)开启首字加速。只输出最终结果时沿用 200 ms 分包。语音服务返回的文字不再交给其他大模型处理。听键保留原生菜单栏、右 Command 手势和默认无剪贴板输出。

| 文件 | 职责 |
| --- | --- |
| `hotkey.rs`、`config.rs` | 物理键匹配、TOML 校验、保留注释的配置更新 |
| `state_machine.rs`、`voice.rs` | 手势和会话状态、超时、版本策略和输入源选择。通过 `Bridge` 隔离平台调用 |
| `recording.rs` | 两种直连方式共用的录音缓存和重试逻辑，录音中持续接收麦克风数据，停止后单独计算重试次数 |
| `asr.rs`、`wetype.rs` | 分别处理豆包和微信输入法直连的连接建立、音频分包、响应解析和可重试错误分类 |
| `inline.rs`、`platform/editor.rs` | 比较整段识别结果、核对 UTF-16 范围和光标、通过辅助功能替换变化的后缀 |
| `platform/audio.rs`、`platform/dictation.rs` | 录音回调、会话线程、焦点检查、结果交付 |
| `platform/credentials.rs`、`platform/keyboard.rs` | 钥匙串、CGEventTap、按键和 Unicode 输出 |
| `platform/input_source.rs`、`platform/cf.rs` | TIS 输入源、系统通知、Core Foundation 对象生命周期 |
| `feedback.rs`、`feedback/motion.rs` | 非激活浮窗、音量声柱和过渡动画。单独的动画计时器不驱动语音状态机，浮窗关闭时停止 |
| `app.rs`、`menu.rs`、`setup.rs`、`logging.rs` | 主线程调度、原生菜单、首次使用引导、权限检查和日志过滤 |

全局键盘回调只排队手势信号，模拟事件携带防递归标记。主线程管理状态和单次定时器，录音回调通过有界通道交给每次会话专属的工作线程。开始和完成通过主队列通知菜单。取消会断开本次会话的结果接收端，旧会话无法给新会话上屏。

兼容模式参考 [Doubao-Voice-Bridge](https://github.com/xubihang/Doubao-Voice-Bridge/blob/4398e01b09aee6fd2e3fc9613d01b8a9f3f61e92/Sources/DoubaoVoiceBridge/main.swift)。通过 TIS 通知和当前 ID 复查确认切换，准备期间提前松手会处理迟到的切换。检测到用户改用其他输入源后放弃恢复。

## 验证范围

**本机已验证**　Apple Silicon 上执行格式检查、Clippy、单元测试、内存 WebSocket 模拟服务、断线重发、Unicode 事件构造及读回、release 打包、DMG 挂载与复制、签名校验、AppKit 菜单和引导窗口创建、关闭与再次显示。自动化测试不会向实际输入框投递按键或上传音频。

**人工验证**　在一台 Apple Silicon Mac 上，0.3.1 使用火山引擎流式语音识别 2.0 小时版，已确认长按右 Command 录音、松手识别并输入文字的完整流程。实时输入分别通过了模拟流式服务、AppKit 单行和多行文本框、独立的 Electron 44.9.2 普通和富文本输入框测试。后者是外部测试目标，听键自身无需安装 Electron。

听键 0.4.1 在 Kettu 对话框中通过了真实语音测试，听键 0.4.3 在微信 4.2.1 的「文件传输助手」中通过了同样的测试。两次均确认长按右 Command 期间文字逐步出现，松手后正常定稿。其他应用的兼容性仍需分别验证。

**Hermes 空白输入框**　在独立的 Electron 40.10.2 测试窗口中，按 Hermes 编辑器的结构复现了首批文字出现后停止的问题。Chromium 可能把 `::before` 占位提示计入字符数，将光标放在提示末尾，随后短暂地同时报告提示和新文字。0.4.4 通过控件角色和边框范围识别这类占位提示。只有首批文字、UTF-16 字符总数和光标位置都匹配时，才把本次输入的起点移到零。若提示和首批文字恰好等长且光标未变，还要核对提示控件已经消失。

0.4.4 在 Hermes 的空白对话框里通过了单次听写测试，后续使用中仍有首批文字已出现却无法确认写入的情况。0.4.6 在创建实时草稿和中间结果通道前检查应用标识。默认对 `com.nousresearch.hermes` 只发送最终结果，保留原有焦点、权限和安全输入检查。

异步输入框超过 800 毫秒仍未确认时，录音和识别继续，检查间隔从 24 毫秒放宽到 200 毫秒。期间只保留最新的中间结果。服务返回最终结果、取消或录音出错时，输入框的确认不会无限阻塞收尾。核对失败时不重发已提交的按键。

微信适配限于 `com.tencent.xinWeChat` 的多行文本框。微信 4.2.1 的聊天框允许设置 `AXSelectedTextRange`，声明支持 `AXStringForRange`，但 `AXSelectedText` 不可写。听键复用定向 Unicode 输入和异步确认机制。其他应用若缺少写入或核对能力，继续采用松手输入。打开调试日志可查看退出实时模式的原因，不记录应用名称或输入内容。

**仍需实机验收**　请分别验证双击免按、Esc 取消、连续短句、切换窗口、不同编辑器上屏、钥匙串授权弹窗、睡眠唤醒、权限撤销、登录自启与资源占用。兼容模式还需按豆包输入法版本验证实际切换、提交和恢复。

[回到首页](../README.md) · [使用手册](guide.md)
