<p align="center">
  <img src="docs/cover.svg" width="100%" alt="TingKey 听键 · 按住说话，松手成字。右侧 ⌘ 键下方是带四色声柱的实时录音提示。">
</p>

<p align="center">
  <a href="https://github.com/jiangdengke/TingKey/releases/latest/download/TingKey.dmg"><strong>下载 DMG</strong></a> ·
  <a href="#首次设置">设置</a> ·
  <a href="#常见问题">常见问题</a> ·
  <a href="docs/guide.md">使用手册</a> ·
  <a href="docs/development.md">开发指南</a>
</p>

**听键（TingKey）** 是一款常驻 Mac 菜单栏的原生语音输入工具。按住右侧 <kbd>⌘</kbd> 说话，文字会在支持的输入框中[实时出现](#实时输入)。松手后，听键会根据最终识别结果修正用字和标点。默认保留当前输入法和剪贴板内容。

> **[v0.4.8](https://github.com/jiangdengke/TingKey/releases/tag/v0.4.8) · 听写稳定性更新**　豆包和微信输入法直连在断网时会继续收音并尝试重连。识别超时会保留已输入的文字，检测到输入框切换时会停止写入。

<table>
  <tr>
    <th width="280">长按右侧 <kbd>⌘</kbd></th>
    <th width="280">双击右侧 <kbd>⌘</kbd></th>
    <th width="280">按 <kbd>Esc</kbd></th>
  </tr>
  <tr>
    <td align="center">实时出字，松手定稿</td>
    <td align="center">免按说话，再按结束</td>
    <td align="center">取消识别，尝试撤回</td>
  </tr>
</table>

## 安装

适用于搭载 **Apple Silicon** 的 Mac，需要 **macOS 13 或更高版本**。

**[下载最新版 TingKey.dmg](https://github.com/jiangdengke/TingKey/releases/latest/download/TingKey.dmg)**　·　[应用 ZIP](https://github.com/jiangdengke/TingKey/releases/latest/download/TingKey.zip)　·　[更新记录与校验文件](https://github.com/jiangdengke/TingKey/releases/latest)

1. 如果正在使用旧版，先从菜单栏退出听键。
2. 打开下载的磁盘映像，把 **TingKey.app** 拖到 **Applications（应用程序）**，然后推出磁盘。
3. 从「应用程序」启动听键。听键常驻屏幕顶部的菜单栏，Dock 中没有图标。设置完成后，菜单栏显示蓝、红、黄、绿四根声柱，录音时换成麦克风。

> [!NOTE]
> 安装包使用临时签名，未经 Apple 公证。macOS 可能拦截下载的应用，遇到这种情况可以在自己的 Mac 上从源码构建。升级会保留配置和钥匙串中的凭据，系统可能要求[重新授权](#升级后权限没打勾)。

<details>
<summary>从源码构建</summary>

准备好 Xcode Command Line Tools 和 [Rust Stable](https://www.rust-lang.org/tools/install)，在终端运行以下命令。构建时无需语音服务密钥。

```bash
git clone https://github.com/jiangdengke/TingKey.git
cd TingKey
./scripts/build.sh
open dist/TingKey.dmg
```

如需测试还未发布的改动，请参阅[开发指南](docs/development.md#常规构建用-github-actions)。

</details>

## 首次设置

点击「使用引导」里的 **设置识别…**，选择适合你的方式。随时可以从菜单栏重新打开引导。

| 识别方式 | 需要准备 | 语音由谁处理 |
| --- | --- | --- |
| **直连豆包语音**（默认） | 火山引擎语音服务凭据，无需安装豆包输入法 | 听键录音，火山引擎识别 |
| [豆包输入法兼容模式](docs/guide.md#豆包输入法兼容模式) | 安装并启用豆包输入法，无需在听键填写密钥 | 豆包输入法录音、识别和输入 |
| 微信输入法直连（协议） | 无需登录和密钥，无需安装输入法 | 听键录音，微信输入法识别服务识别 |

### 直连豆包语音

1. 在[豆包语音控制台](https://console.volcengine.com/speech/new/setting/activate)确认已开通 **流式语音识别 2.0 小时版**。听键默认的资源 ID 是 `volc.seedasr.sauc.duration`。
2. 在同一项目的 [API 管理](https://console.volcengine.com/speech/new/setting/apikeys) 获取 API Key，填入听键的「豆包密钥」栏，**App ID 留空**。旧版凭据请分别填写 App ID 和 Access Token。
3. 按引导允许**麦克风**、**辅助功能**和**输入监控**，点「完成设置」。

> [!IMPORTANT]
> 直连会把音频和自定义热词发送给火山引擎，可能产生费用。请先查看[服务额度与计费说明](https://docs.volcengine.com/docs/doubao-voice/console-guidance?lang=zh)。密钥保存在 Mac 钥匙串里，听键不保存录音或识别历史。

### 微信输入法直连（协议）

在「语音识别设置」里选**微信输入法（协议直连）**，无需登录、填写密钥或安装微信输入法。听键在触发后录音，将音频发送到微信输入法识别服务。连接中断时会自动重试，重新分包发送本次录音。

<details>
<summary>查看首次启动引导和权限说明</summary>

<p align="center">
  <img src="resources/Setup.png" width="520" alt="听键首次启动窗口，依次列出识别设置、麦克风、辅助功能和输入监控。">
</p>

麦克风用于触发后的录音，辅助功能用于检查光标、核对和更新本次输入的文字，输入监控用于识别全局快捷键。兼容模式由豆包输入法使用麦克风。听键不记录日常键入的字符。

</details>

### 升级后权限没打勾

从菜单栏打开「使用引导」。**已打勾的项目无需改动。** 如果「辅助功能」或「输入监控」还没打勾，按当前状态处理。

| 引导中的状态 | 下一步 |
| --- | --- |
| 打开设置 | 在对应的系统权限列表中打开 TingKey 的开关，返回后会自动检查。 |
| 待确认 | 开关已开，先点「重新检查」。仍未生效时点「重启听键」，无需重启 Mac。 |
| 重启后仍未生效 | 确认开关已开，再用「−」移除该列表里的旧条目，用「+」添加「应用程序」里的 TingKey.app。打开开关后重启听键。 |

点「在访达中显示」可以找到当前运行的副本。只有麦克风没打勾时，直接在「隐私与安全性 → 麦克风」中允许 TingKey。[查看权限说明](docs/guide.md#开关已打开却没打勾)

## 实时输入

直连豆包语音时默认开启。**Hermes 桌面端、微信 4.2.1 的「文件传输助手」和 Kettu 对话框**均已通过真实语音测试。同一款软件里的聊天框和搜索框可能支持不同的输入方式。

在空白输入框里按住右侧 <kbd>⌘</kbd>。看到「录音中」后，说一句「我们明天下午三点在图书馆门口见」，观察松手前后的变化。

直连录音时，底部浮窗的四色声柱随音量起伏。松手后，声柱收成跳动的圆点，处理完成时短暂显示绿色勾号。开启 macOS「减少动态效果」后，浮窗会改用静态提示。

<details>
<summary>预览浅色和深色浮窗动效</summary>

<p align="center">
  <img src="docs/feedback.gif" width="480" alt="听键浮窗从准备麦克风、录音中、正在识别切换到已完成，随后淡出。">
</p>

预览使用模拟音量和示例时长，实际识别时间取决于网络和语音服务。

</details>

| 屏幕底部的提示 | 输入框里的变化 |
| --- | --- |
| **录音中 · 实时输入** | 说话时逐步出字，前面的字可能随上下文修正。松手后更新为最终结果。 |
| **录音中 · 松手后输入** | Hermes 默认采用这种方式。输入框已有选区、不支持实时更新或关闭实时输入时也会松手后一次写入。 |
| **录音中 · 等待输入框** | 编辑器还没确认上次写入。听键继续收音，确认后再更新，不重复发送已输入的字。 |

实时模式会把音频按 100 毫秒分包发送，收到新结果就更新文字。首字出现的时间还取决于说话时机、网络和识别服务。

实时文字会直接写进应用，可能触发搜索或自动保存。若只想提交最终结果，在「语音识别设置 → 直连输出」选择「松手后输入」。两种方式都保留剪贴板内容。

## 常见问题

**听写中途断网怎么办？**<br>
豆包和微信输入法直连都会继续收音并重连。录音最长约 5 分钟，停止后最多等待 45 秒。识别超时会保留已写入的文字。重连会重新发送本段录音，可能重复消耗用量。

**按 Esc 能撤回已经出现的字吗？**<br>
松手定稿前，听键会取消识别。只有原输入框、光标和本次写入的文字仍能核对一致时，才会清除这段文字。移动光标、切换窗口或手动改字后，部分文字可能保留。[查看实时输入的工作方式](docs/guide.md#实时输入)

**长按右 Command 没反应？**<br>
点菜单栏图标，先看第一行状态，再打开「使用引导」[检查权限](#升级后权限没打勾)。默认需要单独按住右侧 <kbd>⌘</kbd> 至少 260 毫秒。

**Hermes 里为什么松手才出字？**<br>
Hermes 有时已经显示首批文字，但听键无法确认光标和文字是否一致。为避免听写中断或重复输入，从 v0.4.6 起，听键在 Hermes 里默认等松手后一次写入完整结果。其他应用仍可实时输入。[按应用调整](docs/guide.md#配置)

**显示已就绪，为什么识别仍然失败？**<br>
「就绪」表示本机检查通过。直连时，听键在触发录音后才会连接识别服务。请先检查网络。用豆包直连时，还要确认密钥与服务属于同一项目，资源 ID 对应已开通的版本。微信输入法直连无需填写这些信息。

**能换快捷键吗？**<br>
在「快捷键设置」里修改。左右 Command、Option、Control 和 Shift 可以分别设置，也支持组合键。正常按下 <kbd>⌘</kbd> + <kbd>C</kbd> 或 <kbd>⌘</kbd> + <kbd>V</kbd> 会在长按生效前取消触发。

**为什么有些应用只在松手后出字？**<br>
先在「语音识别设置 → 直连输出」选择「实时输入」，再单击输入框取消选区。如果底部仍提示「松手后输入」，听键会等到识别结束后再写入，避免改错已有文字。可以[检查输入框兼容性](docs/guide.md#检查输入框兼容性)，无需录音。

**有些编辑器收不到文字？**<br>
先在「文本编辑」中试一下。如果只有特定应用收不到文字，可在「语音识别设置 → 直连输出」选择「复制并粘贴」。若提示「无法核对输入框」，请重新聚焦，或选择「仅复制」后自行粘贴。这两种复制选项都会覆盖剪贴板。

---

[完整配置](docs/guide.md#配置) · [隐私与数据](docs/guide.md#权限和隐私) · [排查问题](docs/guide.md#常见问题) · [卸载](docs/guide.md#卸载) · [构建与测试](docs/development.md) · [反馈问题](https://github.com/jiangdengke/TingKey/issues)

感谢 [Just Talk](https://github.com/whoamihappyhacking/just-talk-go) 和 [Doubao Voice Bridge](https://github.com/xubihang/Doubao-Voice-Bridge) 提供的实现思路。
