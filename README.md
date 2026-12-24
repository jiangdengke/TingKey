<p align="center">
  <img src="docs/cover.svg" width="100%" alt="TingKey · 听键 — 按住说话，松手成字。支持 macOS 13 及以上版本的 Apple Silicon Mac。">
</p>

<p align="center">
  <a href="#安装"><strong>安装</strong></a> ·
  <a href="#首次设置">设置</a> ·
  <a href="#常见问题">常见问题</a> ·
  <a href="docs/guide.md">使用手册</a> ·
  <a href="docs/development.md">开发指南</a>
</p>

**听键（TingKey）** 是一款常驻 Mac 菜单栏的原生语音输入工具。写邮件、记笔记或回消息时，按住右侧 <kbd>⌘</kbd> 说话，松手后文字就出现在光标处。默认保留当前输入法和剪贴板内容。

<table>
  <tr>
    <th width="280">长按右侧 <kbd>⌘</kbd></th>
    <th width="280">双击右侧 <kbd>⌘</kbd></th>
    <th width="280">按 <kbd>Esc</kbd></th>
  </tr>
  <tr>
    <td align="center">按住说话，松手输入</td>
    <td align="center">免按说话，再按结束</td>
    <td align="center">取消识别</td>
  </tr>
</table>

## 安装

适用于搭载 **Apple Silicon** 的 Mac，需要 **macOS 13 或更高版本**。

**从源码构建**　准备好 Xcode Command Line Tools 和 [Rust Stable](https://www.rust-lang.org/tools/install)，在终端运行以下命令。构建时无需语音服务密钥。

```bash
git clone https://github.com/jiangdengke/TingKey.git
cd TingKey
./scripts/build.sh
open dist/TingKey.dmg
```

**下载构建包**　也可以登录 GitHub，打开 [GitHub Actions](https://github.com/jiangdengke/TingKey/actions/workflows/macos.yml)，在 `main` 分支成功运行的 **Artifacts** 中下载 `TingKey.dmg`。如果没有可用的构建包，请使用上面的命令。

打开磁盘映像，把 **TingKey.app** 拖到 **Applications（应用程序）**，推出磁盘，再从「应用程序」启动。听键图标会出现在屏幕顶部的菜单栏，Dock 中没有图标。

> [!NOTE]
> 默认构建使用本机临时签名，未经 Apple 公证。macOS 可能拦截下载的应用，遇到这种情况可以在自己的 Mac 上从源码构建。

## 首次设置

点击「使用引导」里的 **设置识别…**，选择适合你的方式。随时可以从菜单栏重新打开引导。

| 识别方式 | 需要准备 | 语音由谁处理 |
| --- | --- | --- |
| **直连豆包语音**（默认） | 火山引擎语音服务凭据，无需安装豆包输入法 | 听键录音，火山引擎识别 |
| [豆包输入法兼容模式](docs/guide.md#豆包输入法兼容模式) | 安装并启用豆包输入法，无需在听键填写密钥 | 豆包输入法录音、识别和输入 |

### 直连豆包语音

1. 在[豆包语音控制台](https://console.volcengine.com/speech/new/setting/activate)确认已开通 **流式语音识别 2.0 小时版**。听键默认的资源 ID 是 `volc.seedasr.sauc.duration`。
2. 在同一项目的 [API 管理](https://console.volcengine.com/speech/new/setting/apikeys) 获取 API Key，填入听键的「密钥」栏，**App ID 留空**。旧版凭据请分别填写 App ID 和 Access Token。
3. 按引导允许**麦克风**、**辅助功能**和**输入监控**，点「完成设置」。打开「文本编辑」的新文稿，按住右侧 <kbd>⌘</kbd>，等「录音中」出现，说一句「下午三点见」，再松手。

> [!IMPORTANT]
> 直连会把音频和自定义热词发送给火山引擎，可能产生费用。请先查看[服务额度与计费说明](https://docs.volcengine.com/docs/doubao-voice/console-guidance?lang=zh)。密钥保存在 Mac 钥匙串里，听键不保存录音或识别历史。

<details>
<summary>查看首次启动引导和权限说明</summary>

<p align="center">
  <img src="resources/Setup.png" width="520" alt="听键首次启动窗口，依次列出识别设置、麦克风、辅助功能和输入监控。">
</p>

麦克风用于触发后的录音，辅助功能用于检查输入焦点和输入文字，输入监控用于识别全局快捷键。兼容模式由豆包输入法使用麦克风。听键不记录日常键入的字符。

</details>

## 常见问题

**长按右 Command 没反应？**<br>
点菜单栏图标，先看第一行状态，再打开「使用引导」检查设置。默认需要单独按住右侧 <kbd>⌘</kbd> 至少 260 毫秒。若系统要求重新启动应用，请退出听键后重新打开。

**显示已就绪，为什么识别仍然失败？**<br>
「就绪」表示本机检查通过。第一次录音时才会验证云端凭据。请确认密钥与服务属于同一项目，资源 ID 对应已开通的版本。升级会保留原来的资源 ID。

**能换快捷键吗？**<br>
在「快捷键设置」里修改。左右 Command、Option、Control 和 Shift 可以分别设置，也支持组合键。正常按下 <kbd>⌘</kbd> + <kbd>C</kbd> 或 <kbd>⌘</kbd> + <kbd>V</kbd> 会在长按生效前取消触发。

**有些编辑器收不到文字？**<br>
先在「文本编辑」中试一下。如果只有特定应用收不到文字，可在「语音识别设置 → 直连输出」选择「复制并粘贴」。此选项会覆盖剪贴板。

---

[完整配置](docs/guide.md#配置) · [隐私与数据](docs/guide.md#权限和隐私) · [排查问题](docs/guide.md#常见问题) · [卸载](docs/guide.md#卸载) · [构建与测试](docs/development.md) · [反馈问题](https://github.com/jiangdengke/TingKey/issues)

感谢 [Just Talk](https://github.com/whoamihappyhacking/just-talk-go) 和 [Doubao Voice Bridge](https://github.com/xubihang/Doubao-Voice-Bridge) 提供的实现思路。
