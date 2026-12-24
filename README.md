<p align="center"><img src="resources/TingKey.svg" alt="TingKey 听键" width="124"></p>

# TingKey · 听键

**按住说话，松手成字。**

TingKey 是一个 Rust 编写的 macOS 菜单栏应用。平时使用你习惯的输入法，需要说话时按住右 Command。TingKey 负责唤起已安装的豆包输入法，豆包负责收音、识别和把文字写入前台编辑器。

当前版本 **0.1.0**，交付包面向 **Apple Silicon，macOS 13 及以上**。本次构建机没有安装豆包，真实语音上屏、不同版本的唤起方式以及实际切回效果仍需真机联调。请先用非敏感的测试文本试用。

## 安装和第一次使用

1. 安装 [豆包输入法 macOS 版](https://shurufa.doubao.com/pc)。在「系统设置 → 键盘 → 文本输入 → 编辑」中添加豆包输入法。先单独切到豆包，确认可以语音输入。
2. 建议在豆包里把「按住说话」设为 **左 Option**。如使用其他键，稍后在 TingKey 中填入同一组合。麦克风访问由豆包自行申请。
3. 将 `dist/TingKey.app` 拖到「应用程序」，或者解压 `dist/TingKey.zip` 后再拖入，双击打开。应用只显示在菜单栏。正常就绪时是波形图标，缺少输入法或权限时会显示警告或锁形图标。
4. 点「检测豆包输入法」查看可用模式和版本。再点「检查系统权限」，按提示为 **TingKey.app** 打开缺少的权限。系统可能要求退出并重新打开应用。
5. 回到日常输入法，在「文本编辑」空白文稿里长按右 Command。**等豆包自己的语音界面出现后再说话**。松手后等文字提交、输入法切回，再开始下一句。

打包默认使用本机 ad-hoc 签名，未做 Apple 公证。其他电脑可能拦截收到的副本。仅打开来源可信的应用，也可以在目标 Mac 上自行构建。移动或重新签名后，如果权限未生效，请在系统设置中重新添加最终位置的应用。

### 权限和隐私

- [辅助功能](https://support.apple.com/zh-sg/guide/mac-help/mh43185/mac)用于过滤完整的自定义快捷键、发送模拟键。菜单还会单独检查系统是否允许发送按键。
- [输入监控或输入监视](https://support.apple.com/zh-hans/guide/mac-help/mchl4cedafb6/mac)用于接收全局键盘事件。若检查未通过，可在「系统设置 → 隐私与安全性」中添加应用。命令行诊断可能继承终端的权限，以双击启动后的菜单检查为准。
- TingKey 不申请麦克风、屏幕录制或完全磁盘访问权限。应用不联网、不需要 API Key、不录音、不读取编辑器内容、不操作剪贴板。事件回调只判断键码、修饰键、按键方向和重复状态，不提取字符，也不记录正常输入的键码、语音或识别文本。
- 语音数据如何处理取决于豆包及其设置。请勿把 TingKey 的本地运行理解为豆包离线识别。

## 手势和设置

| 操作 | 行为 |
| --- | --- |
| 按住右 Command | 默认持续 260 ms 后才开始准备语音。松开后停止长按 |
| 两次短按右 Command | 默认在第一次松开后 320 ms 内再次按下，第二次短按松开后进入免按，再按一次结束 |
| Esc | 取消准备，语音已触发时将不带修饰键的 Esc 交给前台并释放模拟键。能否撤销未提交内容取决于豆包，已提交文字不会被删除 |
| 暂停语音输入 | 释放模拟按键、尝试恢复原输入源并卸载监听。再次启用即恢复，重启后默认启用 |

「快捷键设置」可编辑触发键、豆包语音键、唤起方式、双击免按。菜单还提供登录时自动启动、权限检查、豆包检测、打开配置、重新加载、查看日志、关于和退出。登录项默认关闭，使用 [SMAppService](https://developer.apple.com/documentation/servicemanagement/smappservice) 管理，不安装保活守护进程。若系统要求，请在「通用 → 登录项与扩展」中批准。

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

例如 `RightCommand+Space`、`LeftControl+RightShift+V`。两组快捷键不能共用物理键。避免选用与系统、编辑器或其他软件冲突的组合。自定义带普通键的组合一旦完整匹配，即使短按也会拦截该普通键。默认右 Command 自身透传，在长按阈值之前按 C、V 或其他键会取消本次触发。长按已生效时再使用组合键可能打断语音。

## 构建和调试

### 常规构建用 GitHub Actions

[macos.yml](.github/workflows/macos.yml) 在 GitHub 托管的 [Apple Silicon runner](https://docs.github.com/en/actions/reference/runners/github-hosted-runners) 上使用 Rust Stable 构建。提交 PR、推送到 `main` 或 `master`、推送 `v*` 标签都会触发，默认使用 `macos-15`。在 [Actions → Build TingKey for macOS](https://github.com/jiangdengke/TingKey/actions/workflows/macos.yml) 选择「Run workflow」可手动运行，也可改选 `macos-26` 验证较新的系统镜像。

在运行详情页的 **Artifacts** 下载所需文件，保留期为 14 天。

| 文件 | 内容 |
| --- | --- |
| `TingKey.zip` | 包含已做 ad-hoc 签名的 arm64 应用，解压后可安装 |
| `TingKey-source.zip` | 包含 Rust 源码、Cargo.lock、图标、配置、脚本和工作流 |
| `SHA256SUMS.txt` | 与本次构建的两个 ZIP 对应。把三个文件放在同一目录，执行 `shasum -a 256 -c SHA256SUMS.txt` 校验 |

Runner 执行 `bash scripts/check.sh --ci`，完成格式、Clippy、测试、release 构建和打包。脚本会重新解压，检查签名、arm64 架构、执行权限、Info.plist 和源码包中的关键文件。使用 [upload-artifact 的单文件直传](https://github.com/actions/upload-artifact) 保留原始 ZIP，避免二次打包。工作流只有仓库读取权限，无需配置签名证书，不会自动发布 GitHub Release 或提交 Apple 公证。

云端不启动菜单、不申请系统权限。菜单交互、豆包上屏及输入法恢复仍需在有图形会话的 Mac 上验证。

### 本机开发与联调

需要 macOS 图形登录会话、Xcode Command Line Tools 和 Rust Stable（建议 1.90 或更新版本，含 rustfmt 和 Clippy）。运行时只需要 macOS 和已安装的豆包输入法。常规打包直接使用仓库中的 ICNS。修改 SVG 后可选用安装了 `rsvg-convert` 的开发机执行 `./scripts/icon.sh`。

```bash
./scripts/check.sh
open dist/TingKey.app
```

不带参数的检查脚本还会从解压出的应用启动原生菜单，随后自动退出。仅打包可用 `./scripts/build.sh`。如需使用自己的证书，可设置 `CODE_SIGN_IDENTITY` 后打包。

```bash
app="dist/TingKey.app/Contents/MacOS/TingKey"
"$app" --diagnose
"$app" --smoke-test
"$app" --probe-tap
tail -f "$HOME/Library/Logs/TingKey/TingKey.log"
```

- `--diagnose` 只显示权限、当前输入源 ID、配置可读性和豆包检测结果。
- `--smoke-test` 短暂启动原生菜单，检查状态按钮和菜单项后自动退出。不注册登录项、不安装事件监听。
- `--probe-tap` 在已有权限时创建并立即释放 CGEventTap，不进入监听循环、不发键。
- 日志在 `~/Library/Logs/TingKey/TingKey.log`，设置 `debug` 可查看状态转换。启动时若旧日志达到 1 MiB，会保留一份 `.log.1`。同一用户仅允许一个正常运行实例。

### 故障处理

- **切到豆包但没有语音界面**。先在豆包里单独验证语音键，确认选择了正确的输入模式。可将 `settle_ms` 调至 500–800，或尝试已开启的全局模式。
- **文字没上屏、末尾丢字或仍有下划线**。先把 `restore_delay_ms` 调至 1500–2500。当前实现没有可靠的跨应用文字提交回执，不读取输入框内容，也不主动来回切换前台窗口。特定编辑器可能仍需手动确认候选文字。
- **长按无反应**。检查菜单状态、授权和输入源。系统安全输入、密码框、部分远程桌面、应用独占快捷键都可能限制事件或输入法。不要在密码框中测试。
- **监听中断**。睡眠前会释放模拟键，唤醒时重建监听。权限被撤销后会停止监听，恢复权限后重新检查。强制结束进程、系统拒绝按键或输入法故障时无法保证清理成功，可手动轻按对应修饰键并切回原输入法。

## 实现和验证边界

核心逻辑在 `src/lib.rs` 暴露，不依赖 AppKit。可以用 `cargo test --lib --tests` 运行测试。主要模块如下。

| 文件 | 职责 |
| --- | --- |
| `hotkey.rs`、`config.rs` | 物理键匹配、按键发送序列、TOML 校验与更新 |
| `state_machine.rs`、`voice.rs` | 单调时钟、手势和会话状态、版本策略、目标选择。通过 `Bridge` 隔离平台调用 |
| `app.rs`、`menu.rs`、`logging.rs` | 主线程调度、AppKit 菜单与设置、日志过滤 |
| `platform/` | TIS、Core Foundation 生命周期、Core Graphics、权限和登录项 |

参考 [Swift 入口实现](https://github.com/xubihang/Doubao-Voice-Bridge/blob/4398e01b09aee6fd2e3fc9613d01b8a9f3f61e92/Sources/DoubaoVoiceBridge/main.swift) 后独立用 Rust 编写。使用 [会话级事件监听](https://developer.apple.com/documentation/coregraphics/cgevent/tapcreate%28tap%3Aplace%3Aoptions%3Aeventsofinterest%3Acallback%3Auserinfo%3A%29) 和单次定时器，模拟事件携带标记以防递归。监听回调只传递手势信号，输入法操作在主线程执行。通过 [输入源标识符](https://developer.apple.com/documentation/appkit/nstextinputcontext/keyboardinputsources) 和 TIS 分布式通知确认切换，松手后仅在目标仍属于当前会话时恢复。准备期间提前松手会处理迟到的切换，等待提交或恢复期间忽略新触发。检测到用户改用其他输入源便放弃恢复。

另参考了 [Just Talk 的 macOS 快捷键处理](https://github.com/whoamihappyhacking/just-talk-go/blob/46d4613a5b160b0d24260eb17fab51013d058b99/hotkey/provider_darwin.go)和[原生构建流程](https://github.com/whoamihappyhacking/just-talk-go/blob/46d4613a5b160b0d24260eb17fab51013d058b99/.github/workflows/release.yml)。听键会忽略已释放修饰键的残留左右标志，缺少左右信息时查询对应的物理修饰键。语音处理仍完全交由豆包。

**本次已验证**　Apple Silicon、macOS 27.0.1、Rust Stable 1.96.0。已执行单元和模拟会话测试，实际创建过带标记的 CGEvent 但未投递。已验证命令行进程的事件监听创建和释放、系统当前输入源读取、缺失豆包提示、打包签名、解压后通过 LaunchServices 启动菜单、临时用户目录下配置生成与热重载、单实例和正常退出。未做完整资源占用基准测试。

**仍需实机验收**　以下项目需要已安装且可用的豆包和用户授权。它们没有被模拟测试替代。

- [ ] 在文本编辑、浏览器和常用编辑器各测试一次短句、长句、连续说话和延迟提交，确认内容只出现一次且原输入法恢复。
- [ ] 验证右 Command+C/V、快速松手、左右修饰键、自定义组合键、双击免按、再次触发和 Esc。
- [ ] 分别测试切换与全局临时模式、用户中途手动切换、豆包旧版本点按和预热策略。
- [ ] 测试暂停、退出、睡眠唤醒、权限撤销再授权、登录自启，以及浅色和深色模式下的实际菜单交互。

## 卸载

先在菜单中关闭「登录时自动启动」，退出 TingKey，再从「应用程序」移到废纸篓。可在系统设置中撤销辅助功能与输入监控授权。如果无需保留设置和日志，在访达按 Shift+Command+G 分别前往 `~/Library/Application Support/TingKey` 和 `~/Library/Logs/TingKey` 并移除这两个目录。无需修改其他输入法。
