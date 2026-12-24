<p align="center"><img src="resources/TingKey.svg" alt="TingKey 听键" width="124"></p>

# TingKey · 听键

**按住说话，松手成字。**

TingKey 是用 Rust 和 AppKit 编写的 macOS 菜单栏语音输入工具。**0.3.1 默认直连火山引擎的豆包语音识别服务，无需安装豆包输入法。** 在编辑器中按住右 Command 说话，松手后听键把最终文字输入当前编辑框。日常输入法保持原样，默认不改剪贴板。

支持 Apple Silicon 和 macOS 13 及以上版本。可以在菜单「语音识别设置」里选择以下两种识别方式。

| 识别方式 | 准备工作 | 谁处理录音和上屏 |
| --- | --- | --- |
| 直连豆包语音（默认） | 开通火山引擎流式语音识别，准备服务凭据和资源 ID | 听键通过麦克风采集声音，发送给火山引擎识别，收到最终结果后输入文字 |
| 豆包输入法（兼容模式） | 安装并启用豆包输入法，无需在听键配置云端凭据 | 听键模拟语音快捷键，豆包输入法负责收音、识别和提交文字 |

**升级注意**　0.1 的配置没有 `backend` 字段。从 0.2 起，听键会按默认值使用直连模式，没有凭据时不会启用快捷键。想延续原来的行为，在菜单中选「豆包输入法（兼容模式）」保存，或在配置中加入 `backend = "ime"`。

## 安装和第一次使用

1. 若已运行旧版，点屏幕顶部的听键图标，选择「退出 TingKey」。
2. 双击 `dist/TingKey.dmg`，将 **TingKey.app 拖到旁边的 Applications（应用程序）**。复制完成后推出安装磁盘。使用 ZIP 的用户可解压后把应用拖入「应用程序」。双击散装的 `.app` 只会在当前位置运行，移动后可能需要重新授权。
3. 在「应用程序」双击 TingKey。首次启动会打开「使用引导」，展示当前识别方式、所需权限、每项用途和完成进度。听键常驻屏幕顶部菜单栏，Dock 不显示图标。
4. 点「设置识别…」，填写下方的服务凭据，或切换到豆包输入法兼容模式。逐项点击「允许访问…」或「打开设置」，在 macOS 的「隐私与安全性」中允许 **TingKey**。兼容模式会跳过听键的麦克风权限。
5. 返回窗口会自动更新状态，也可点「重新检查」。若系统要求重新打开，请退出后再启动。点击「完成设置」，在「文本编辑」中按住**右 Command**，等菜单栏变成麦克风图标后说一句话，松手时保持光标位置不变。「就绪」只说明本机检查通过，云端鉴权发生在实际录音时。

<p align="center"><img src="resources/Setup.png" alt="首次启动的听键使用引导，包含识别设置和三项系统权限" width="570"></p>

**找回引导**　点「稍后设置」可先关闭窗口。再次双击已运行的听键，或点菜单栏的「使用引导」或「检查系统权限」，即可继续。完成记录只保存在本机的 `~/Library/Application Support/TingKey/setup-v1.done`。未完成或权限、配置缺失时，下次启动会再次显示引导。

### 设置直连识别

听键默认使用**流式语音识别 2.0 小时版**（`volc.seedasr.sauc.duration`）。新建配置或省略 `resource_id` 时使用该默认值。升级会保留已填写的资源 ID。若账号开通的是旧版流式时长资源，请在「语音识别设置」中填写 `volc.bigasr.sauc.duration`。

点「如何获取密钥？」查看火山引擎的[大模型流式语音识别说明](https://docs.volcengine.com/docs/doubao-voice/large-model-streaming-automatic-speech-recognition-api-1?lang=zh)。开通和使用服务可能产生费用。已有 Just Talk 的用户可以沿用服务凭据，无需安装 Just Talk。

| 你拥有的凭据 | App ID 栏 | 密钥栏 |
| --- | --- | --- |
| 新版 API Key | 留空 | API Key |
| 旧版 App ID 和 Access Token | App ID，对应 Just Talk 的 App Key | Access Token，对应 Just Talk 的 Access Key |

两项都留空会保留已存的凭据。更换旧版凭据时需同时填写两项。密钥保存在 macOS 登录钥匙串，不回显、不写入 TOML。不要把密钥放进代码、聊天、命令行或问题报告。删除时在「语音识别设置」点「移除凭据…」。

默认使用本机 ad-hoc 签名，未做 Apple 公证。其他 Mac 可能拦截收到的副本。仅打开来源可信的应用，也可在目标 Mac 上自行构建。移动、重新构建或更换签名后，可能需要为最终位置的应用重新授权并确认钥匙串访问。

## 手势和输出

直连时，屏幕底部会显示录音、等待识别或错误状态。等「录音中」出现后再说话。提示窗不抢占输入焦点，不展示识别文本。长按时，听键会结合按键事件和系统修饰键标志判断左右按键是否仍按住。


| 操作 | 行为 |
| --- | --- |
| 按住右 Command | 持续 260 ms 后启动。松手后默认额外采集 180 ms 尾音，停止录音并等待最终结果 |
| 双击右 Command | 第一次松开后 320 ms 内再次按下，两次均为短按。第二次松开进入免按，再按一次结束 |
| Esc | 直连时取消本次录音或等待，丢弃晚到结果。已发往服务端的音频无法撤回。输入法模式由豆包决定能否取消未提交内容 |
| 暂停或退出 | 取消当前工作，卸载监听，释放模拟按键。兼容模式会尝试恢复原输入法 |

「快捷键设置」可编辑触发键和双击免按。左右修饰键分别匹配。正常的 Command+C/V 在长按阈值前会取消触发。直连长按录音期间再按其他普通键也会取消该段录音。等待最终结果时忽略新的录音手势。登录自启默认关闭，使用 [SMAppService](https://developer.apple.com/documentation/servicemanagement/smappservice) 管理，必要时到「系统设置 → 通用 → 登录项与扩展」中批准。

直连模式支持三种输出。部分终端、远程桌面、游戏或自绘控件会忽略 Unicode 键盘事件，遇到这类情况可以手动选择「复制并粘贴」。

| 选项 | 配置值 | 剪贴板行为 |
| --- | --- | --- |
| 直接输入（默认） | `unicode` | 通过 Core Graphics 发送 Unicode 事件，不读写剪贴板 |
| 复制并粘贴 | `paste` | 将最终结果写入剪贴板，模拟 Command+V，保留新内容 |
| 仅复制 | `copy` | 将最终结果写入剪贴板，等待你自行粘贴 |

切换前台应用、休眠、停用监听或权限失效会中断会话。自动输入前再次检查安全输入状态和前台进程。若目标应用支持辅助功能焦点查询，还会比对输入控件身份。部分编辑器无法区分同一窗口中的不同输入框。请保持光标位置稳定，避免在密码框中使用。

## 权限和隐私

- [辅助功能](https://support.apple.com/zh-sg/guide/mac-help/mh43185/mac)用于拦截自定义触发键、检查焦点身份和发送模拟键。[输入监控](https://support.apple.com/zh-hans/guide/mac-help/mchl4cedafb6/mac)用于接收全局按键事件。听键不提取正常输入的字符，不保存按键序列，不读取编辑框正文。
- 直连模式需要[麦克风权限](https://support.apple.com/zh-sg/guide/mac-help/mchla1b1e1fe/mac)。通过 Core Audio 的 Audio Queue 采集默认输入设备，使用 16 kHz、单声道、16 位 PCM。仅在触发后建立 WSS 连接。音频和配置的热词发送到 `openspeech.bytedance.com`，服务端数据处理和费用由服务商及账号设置决定。听键没有自建中转服务。
- 每次会话只在内存中缓存音频，最长录音约 5 分钟。网络中断、超时或服务暂时异常时，最多间隔 1、2、4 秒重试三次，从头重发本段，可能重复消耗用量。停止录音后等待上限为 45 秒。失败、取消或退出后不保存录音或识别历史。鉴权或配置错误需修正后重录。
- 日志只记录听键自身的状态与错误类别。可选的复制和粘贴模式会把文本留在系统剪贴板，可能被剪贴板历史工具或跨设备同步服务保留。配置里的热词以明文保存，请避免填写敏感内容。
- 兼容模式由豆包输入法申请麦克风权限并处理语音。听键在这一模式下不打开麦克风、不连接识别服务。

## 可选的输入法兼容模式

安装 [豆包输入法 macOS 版](https://shurufa.doubao.com/pc)，在「系统设置 → 键盘 → 文本输入 → 编辑」添加并验证能正常语音输入。把听键的识别方式改为输入法兼容模式，点「检测豆包输入法」核对版本。在「快捷键设置」中确保豆包语音键与豆包内设置相同，默认左 Option。触发后请等豆包自己的语音界面出现再说话。

### 挑选唤起方式

| 设置 | 使用条件和行为 |
| --- | --- |
| `activation = "switch"`（默认） | 记录当前输入源 ID，选择可用的豆包模式，检查系统当前 ID 并等待稳定，再复核一次才发键。已经是目标时跳过切换。超时就停止 |
| `activation = "global"` | 适合在豆包中已开启「全局唤起语音」或「跨输入法启用语音」的用户。如果该版本提供临时模式，建议同时开启。直接发送语音键，让豆包处理切换。结束时若仍停在选定的豆包 ID，TingKey 再尝试恢复 |

全局方式仍要求系统中有已启用的豆包输入源。不同版本的开关和恢复行为有差异，可参考[跨输入法使用记录](https://wiloon.com/doubao-voice-auto-restore/)。TingKey 不读写豆包私有设置，不能可靠探测开关状态，也不会在一次触发失败后重复发键。若全局方式无响应，请手动改回 `switch`。若豆包自身绑定了同一个触发键，请先解除冲突，避免两边都响应。

### 版本策略

自动策略参考 [Doubao-Voice-Bridge 1.0.9 的版本判断](https://github.com/xubihang/Doubao-Voice-Bridge/blob/4398e01b09aee6fd2e3fc9613d01b8a9f3f61e92/Sources/DoubaoVoiceBridgeCore/DoubaoImeVersionDetector.swift)，按数字分段比较。它是兼容性经验，尚未在本次环境中逐版本验证。优先按你在豆包中实际设置的行为选择。

| `voice_strategy` | `auto` 的选择条件 | 语音键动作 |
| --- | --- | --- |
| `hold` | 1.0.1 及以上、版本未知、全局唤起 | 按住直到松手或结束免按。未知版本采用单次长按，降低多发一次快捷键的风险 |
| `tap` | 0.9.2 至低于 1.0.1 | 旧版兼容，仅在开始时点按一次，结束依赖豆包行为和输入源恢复。不会主动点第二次 |
| `warmup_hold` | 早于 0.9.2 | 点按预热，等待间隔后再按住 |
| `toggle` | 需显式选择 | 点按开始，正常结束时再点按一次。适用于豆包的开关式快捷键 |

建议先验证 `hold`。TingKey 的双击免按在长按策略下通过持续按住模拟键实现。若点按版本在松手后仍录音，请用豆包界面停止并改用匹配的 `toggle` 或 `hold`。外部取消、抢焦点、权限撤销或直接退出时，开关式语音可能需在豆包中手动结束。

## 配置

首次启动生成 `~/Library/Application Support/TingKey/config.toml`，完整模板见 [config.example.toml](config.example.toml)。未写入的项使用默认值。菜单保存时会先校验再原子替换文件，保留注释。空闲时每 2.5 秒检查文件元数据和权限，活动会话期间推迟自动重载。解析失败时保留已生效的配置，首次启动即配置无效时停用监听，修复保存后可恢复。

| 配置项 | 默认值 | 含义 |
| --- | --- | --- |
| `backend` | `asr` | 直连模式，兼容模式选 `ime` |
| `resource_id` | `volc.seedasr.sauc.duration` | 默认使用流式语音识别 2.0 小时版，请与账号开通的资源保持一致 |
| `output` | `unicode` | `unicode`、`paste`、`copy` |
| `stop_delay_ms` | 180 | 直连松手后收尾时长，0–2000 ms |
| `hotwords` | `[]` | 最多 100 个非空热词，如 `["听键", "TingKey"]` |
| `trigger_hotkey` | `RightCommand` | 用户触发键 |
| `voice_hotkey` | `LeftOption` | 模拟给豆包的语音键 |
| `hold_threshold_ms` | 260 | 长按阈值，80–3000 ms |
| `double_click_ms` | 320 | 双击间隔，100–1500 ms |
| `hands_free` | true | 允许双击免按 |
| `activation` | `switch` | `switch` 或 `global` |
| `voice_strategy` | `auto` | 上表中的策略或自动选择 |
| `input_source_id` | 空字符串 | 多个模式时可复制「检测豆包输入法」显示的完整 ID。自动选择优先当前豆包模式，其次拼音 |
| `switch_timeout_ms` | 2000 | 等待切换或恢复确认的上限，100–10000 ms |
| `settle_ms` | 350 | 切换确认后再等待，0–3000 ms |
| `restore_delay_ms` | 1000 | 松手到尝试恢复的缓冲时间，0–15000 ms |
| `tap_ms` | 120 | 点按持续时间，20–500 ms |
| `warmup_gap_ms` | 220 | 预热后等待时间，10–2000 ms |
| `launch_at_login` | false | 是否注册为登录项 |
| `log_level` | `info` | `error`、`warn`、`info`、`debug`、`trace` |

按键名称不区分大小写。修饰键为 `Left` 或 `Right` 加上 `Command`、`Option`、`Control`、`Shift`。可只写修饰键，也可用 `+` 搭配一个字母、数字、常用 ANSI 标点、`Space`、`Tab` 或 `F1`–`F20`。功能键可单独使用。普通字符按美式键盘物理位置匹配。暂不支持 Fn、地球仪键和数字小键盘。

例如 `RightCommand+Space`、`LeftControl+RightShift+V`。在兼容模式下两组快捷键不能共用物理键。避免选用与系统、编辑器或其他软件冲突的组合。自定义带普通键的组合一旦完整匹配，即使短按也会拦截该普通键。默认右 Command 自身透传，在长按阈值之前按 C、V 或其他键会取消本次触发。长按已生效时再使用组合键可能打断语音。

## 构建和调试

### 本机开发与联调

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
tail -f "$HOME/Library/Logs/TingKey/TingKey.log"
```

- `--diagnose` 显示权限、配置可读性和识别方式。兼容模式另显示当前输入源和豆包检测结果。不会读取钥匙串或连接服务。
- `--smoke-test` 启动原生菜单，检查识别设置、未授权和已完成两种引导状态。不注册登录项、不安装监听、不打开麦克风、不读取凭据。可加环境变量 `TINGKEY_SETUP_PREVIEW="$PWD/target/setup.png"` 测试窗口关闭和再显示，保存模拟首次使用的引导界面。
- `--probe-tap` 在已有权限时创建并立即释放 CGEventTap，不进入监听循环、不发键。
- 日志在 `~/Library/Logs/TingKey/TingKey.log`，设置 `debug` 可查看状态转换。启动时若旧日志达到 1 MiB，会保留一份 `.log.1`。同一用户仅允许一个正常运行实例。

### 常规构建用 GitHub Actions

[macos.yml](.github/workflows/macos.yml) 在 GitHub 托管的 [Apple Silicon runner](https://docs.github.com/en/actions/reference/runners/github-hosted-runners) 上使用 Rust Stable 构建。提交 PR、推送到 `main` 或 `master`、推送 `v*` 标签都会触发，默认使用 `macos-15`。在 [Actions → Build TingKey for macOS](https://github.com/jiangdengke/TingKey/actions/workflows/macos.yml) 选择「Run workflow」可手动运行，也可改选 `macos-26` 验证较新的系统镜像。

在运行详情页的 **Artifacts** 下载所需文件，保留期为 14 天。

| 文件 | 内容 |
| --- | --- |
| `TingKey.dmg` | 推荐。拖放安装磁盘，含应用、「应用程序」快捷方式和中文安装说明 |
| `TingKey.zip` | 包含已做 ad-hoc 签名的 arm64 应用，解压后可安装 |
| `TingKey-source.zip` | 包含 Rust 源码、Cargo.lock、图标、配置、脚本和工作流 |
| `SHA256SUMS.txt` | 与本次构建的DMG 和两个 ZIP 对应。把四个文件放在同一目录，执行 `shasum -a 256 -c SHA256SUMS.txt` 校验 |

Runner 执行 `bash scripts/check.sh --ci`，完成格式、Clippy、测试、release 构建和打包。脚本会重新解压，检查签名、arm64 架构、执行权限、Info.plist 和源码包中的关键文件。使用 [upload-artifact 的单文件直传](https://github.com/actions/upload-artifact) 保留原始 ZIP，避免二次打包。工作流只有仓库读取权限，无需配置签名证书，不会自动发布 GitHub Release 或提交 Apple 公证。

云端不启动菜单、不申请系统权限。真实录音、服务鉴权、菜单交互、文字上屏及输入法恢复仍需在有图形会话的 Mac 上验证。

## 常见问题

- **长按无反应**　先看菜单第一行。直连需要凭据和三类系统权限。切换识别方式或修改配置后可点「重新加载配置」。检查系统安全输入、其他全局快捷键和应用独占快捷键。
- **鉴权失败或请求被拒绝**　检查资源 ID 是否已开通双向流式识别，确认新旧鉴权方式对应正确。仅有豆包账号或聊天模型的访问令牌不能代替语音服务凭据。
- **末尾缺字**　直连可将 `stop_delay_ms` 提高到 300–500。输入法兼容模式可将 `restore_delay_ms` 调到 1500–2500。兼容模式没有可靠的跨应用提交回执，恢复依赖可配置延迟。
- **识别结束但编辑器没有文字**　检查辅助功能权限及焦点状态。可先在「文本编辑」验证。部分编辑器不支持直接输入，改选「复制并粘贴」再试。听键不会自动重发按键或改用剪贴板，以免重复上屏。
- **切到豆包没有语音界面**　仅兼容模式需排查。先单独验证豆包语音键，可将 `settle_ms` 调至 500–800，或尝试已开启的全局模式。
- **监听中断**　睡眠前会取消会话，唤醒时重建监听。权限失效后停止监听，重新授权后定时复查。强制结束进程或系统拒绝发键时无法保证清理成功，可手动轻按对应修饰键并切回原输入法。

## 实现和验证边界

通过 [Just Talk 流式识别实现](https://github.com/whoamihappyhacking/just-talk-go/blob/46d4613a5b160b0d24260eb17fab51013d058b99/plugins/voice/asr.go) 和[断线处理](https://github.com/whoamihappyhacking/just-talk-go/blob/46d4613a5b160b0d24260eb17fab51013d058b99/plugins/voice/recovery.go) 核对协议，使用 Rust 独立实现。默认使用 `wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async`、200 ms 分包和二遍识别。语音服务返回的文字不再交给其他大模型处理。听键保留原生菜单栏、右 Command 手势和默认无剪贴板输出。本版没有 Just Talk 的 HTTP 省流量模式或无限期等待手动重试。

| 文件 | 职责 |
| --- | --- |
| `hotkey.rs`、`config.rs` | 物理键匹配、TOML 校验、保留注释的配置更新 |
| `state_machine.rs`、`voice.rs` | 手势和会话状态、超时、版本策略和输入源选择。通过 `Bridge` 隔离平台调用 |
| `asr.rs` | TLS WebSocket、两种鉴权、音频分包、响应解析和重连 |
| `platform/audio.rs`、`platform/dictation.rs` | 录音回调、会话线程、焦点检查、结果交付 |
| `platform/credentials.rs`、`platform/keyboard.rs` | 钥匙串、CGEventTap、按键和 Unicode 输出 |
| `platform/input_source.rs`、`platform/cf.rs` | TIS 输入源、系统通知、Core Foundation 对象生命周期 |
| `app.rs`、`menu.rs`、`setup.rs`、`feedback.rs`、`logging.rs` | 主线程调度、原生菜单、首次使用引导、权限检查和日志过滤 |

全局键盘回调只排队手势信号，模拟事件携带防递归标记。主线程管理状态和单次定时器，录音回调通过有界通道交给每次会话专属的工作线程。开始和完成通过主队列通知菜单。取消会断开本次会话的结果接收端，旧会话无法给新会话上屏。

兼容模式参考 [Doubao-Voice-Bridge](https://github.com/xubihang/Doubao-Voice-Bridge/blob/4398e01b09aee6fd2e3fc9613d01b8a9f3f61e92/Sources/DoubaoVoiceBridge/main.swift)。通过 TIS 通知和当前 ID 复查确认切换，准备期间提前松手会处理迟到的切换。检测到用户改用其他输入源后放弃恢复。

**本机已验证**　Apple Silicon 上执行格式检查、Clippy、单元测试、内存 WebSocket 模拟服务、断线重发、Unicode 事件构造及读回、release 打包、DMG 挂载与复制、签名校验、AppKit 菜单和引导窗口创建、关闭与再次显示。测试不会向实际输入框投递按键或上传音频。

**仍需实机验收**　真实麦克风录音、钥匙串读写及授权弹窗、真实服务鉴权与识别、不同编辑器上屏、输入法版本兼容、睡眠唤醒、权限撤销、登录自启和资源占用尚需验证。建议先在「文本编辑」测试长按、双击、Esc、切换窗口和连续短句，再到日常编辑器验证。兼容模式需另测真实输入法切换和文字提交。

## 卸载

先在菜单中关闭「登录时自动启动」。如已存过密钥，在「语音识别设置」点「移除凭据…」并确认。退出听键，从「应用程序」移到废纸篓，按需撤销辅助功能、输入监控和麦克风权限。若已删除应用，可在「钥匙串访问」中查找 `local.tingkey.TingKey.asr`，核对账户 `volcengine` 后移除。清理本机凭据不会注销云端密钥或关闭计费服务。

如无需保留配置和日志，在访达按 Shift+Command+G 分别前往 `~/Library/Application Support/TingKey` 和 `~/Library/Logs/TingKey`，移除对应目录。
