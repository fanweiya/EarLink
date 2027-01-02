# EarLink

把蓝牙耳机留在一台 Windows 电脑上，听另一台的声音。需要开会时，再把耳机麦克风传回去。

[下载 Windows x64 安装包](https://github.com/fanweiya/EarLink/releases/latest/download/EarLink-Setup.exe) · [版本记录](https://github.com/fanweiya/EarLink/releases) · [反馈问题](https://github.com/fanweiya/EarLink/issues)

## 三步连接

1. **两台电脑都运行同一个安装包。** 支持 Windows 10 / 11 x64，需要 [Microsoft Edge WebView2 运行时](https://developer.microsoft.com/microsoft-edge/webview2/)。首次安装后默认登录时启动到托盘，可随时关掉。
2. **在播放音乐、视频或会议声音的电脑上**，选「这台发声音」，再点「开启共享」。在耳机电脑上选「这台连耳机」，点击发现的电脑名。找不到时可直接输入对方的局域网 IPv4 地址。
3. **核对两个屏幕上的六位码。** 完全一致时再在两台电脑上确认。播放一段声音，查看两端的音量条。配对后会记住对方，保持连接状态退出后，下次登录会自动重连。

耳机端在面板打开、等待连接时，每 5 秒自动刷新一次列表。列表使用发声端的 Windows 电脑名。已配对电脑换了 IP 时，重连会按电脑名重新查找并校验身份。

关闭窗口会收起到托盘。左键打开面板，右键可以切换连接、开关麦克风、检查更新或退出。手动断开连接会同时暂停自动重连。当前一次连接一台电脑，更换电脑前请先解除配对。

## 只听声音

直接选择输出设备即可。EarLink 使用 [WASAPI 回环采集](https://learn.microsoft.com/windows/win32/coreaudio/loopback-recording)，会复制所选播放设备上的声音。发声端原来的扬声器仍可发声。若想让发声电脑保持安静，可让 Windows 或目标应用使用已有的虚拟扬声器，并在 EarLink 中选择同一设备。

## 让另一台电脑使用麦克风

只在需要把收到的语音提供给会议、聊天或游戏应用时执行下面的步骤。

| 在哪里 | 操作 |
| --- | --- |
| 发声电脑的 EarLink | 如果没有虚拟音频线，点「安装麦克风驱动」。核对 Windows 提示的发布者，按官方安装程序提示操作，安装后重启。 |
| 发声电脑的「麦克风接收设备」 | 选择 **CABLE Input**。安装后通常会自动选中，可点「刷新」。 |
| 发声电脑的通话应用 | 麦克风选择 **CABLE Output**。应用的扬声器要选择平常播放系统声音的设备。 |
| 耳机电脑的 EarLink | 选中耳机的麦克风或其他实体输入，打开「回传麦克风」。断线或重启后麦克风会关闭。 |

同一个 CABLE Input 不能兼作系统声音来源和麦克风接收设备，否则容易产生回声。安装驱动后若系统默认输出变成了 CABLE Input，请把 Windows 播放设备切回原来的扬声器或虚拟扬声器。

发布包内含 VB-Audio 的基础版 **VB-CABLE** 原版压缩包。软件来自 [www.vb-cable.com](https://www.vb-cable.com/)，采用捐赠模式，欢迎[支持作者](https://vb-audio.com/Cable/)。VB-CABLE is donationware. All contributions are welcome. 请参阅 [VB-Audio 的分发与许可说明](https://vb-audio.com/Services/licensing.htm)。EarLink 不会在后台安装驱动或替你确认管理员权限。

## 版本更新

- 从托盘右键菜单或主窗口点「检查更新」。可在弹窗中开启「每次启动时检查更新」，默认关闭。发现新版本后，点击「下载新版」再点击「重启安装」。下载时可以继续听声音。
- 「下载线路」默认按 gh-proxy.com → gh-proxy.org → GitHub 直连的顺序尝试。可改为 gh-proxy.org 优先，或只用 GitHub 直连。两台电脑分别保存选择。下载失败或签名不通过时自动尝试下一条线路。
- 检查版本优先直连 GitHub Releases，失败后才根据线路设置尝试代理。代理是第三方服务，能看到请求的公开版本地址和网络出口 IP。EarLink 不会向代理发送登录凭据、配对信息或音频。
- 安装前会核对发布者的 Ed25519 签名、目标平台和版本。安装时保留配对、设备设置和开机启动选项。重启时音频会短暂中断。已安装的上一版会保存在 `%LOCALAPPDATA%\EarLink\EarLink.previous.exe`。
- 旧版 0.1 没有内置更新，请先从托盘退出，运行一次新安装包。如果在旧版运行时升级且文件已替换，下一次启动才会载入新版。
- 本项目的更新签名仅供 EarLink 校验，和 Windows Authenticode 是两个体系。首次手动下载可比对发行页里的 SHA256SUMS.txt。

## 常见问题

**连接不上**　两台电脑应在同一可信局域网内，自动发现使用 UDP 43867，连接使用 TCP 43867。请只在需要的受信任专用网络中允许此应用。无法广播发现时可以输入内网 IP。

**有回声或听到两路声音**　先停止其他音频转发软件里的播放。请检查目标应用的输出与 EarLink 采集的输出一致，避免把通话软件的麦克风监听再次送回系统。

**耳机能听却不能说**　请先在 Windows 录音设备中确认耳机有可用的免提输入，再回到 EarLink 刷新。使用经典蓝牙耳机麦克风时，Windows 10 可能切到单声道免提模式。想保留立体声可以使用独立麦克风。参见 [Microsoft 蓝牙音频说明](https://learn.microsoft.com/windows-hardware/drivers/bluetooth/bluetooth-classic-audio)。

**配置与卸载**　程序和配置位于 `%LOCALAPPDATA%\EarLink`。关闭「开机启动」后从托盘退出，再删除该目录即可卸载。单独安装的 VB-CABLE 驱动可按需保留。

## 技术说明

- Rust、CPAL / WASAPI、Tao、Wry 和 tray-icon。传输为 48 kHz、16 位双声道 PCM，每帧 10 毫秒，每个活动方向的音频数据约 1.54 Mbit/s。
- 发现阶段在局域网广播查找请求，回应包含电脑名。音频会话使用 Noise XX 加密，首次连接需人工核对配对码，之后校验已保存的对端公钥。Windows DPAPI 保护本机配对私钥。
- 音频不写入文件，不通过第三方服务中转。检查更新及另行下载音频驱动需要联网。

## 从源码构建

安装 Rust stable 的 x86_64-pc-windows-msvc 工具链、Visual Studio C++ 生成工具及 Windows SDK。在项目根目录运行下列命令。

```powershell
cargo test --locked --release
cargo build --locked --release
```

普通构建不要求预先下载驱动。若需要离线驱动包，可运行 `./build-release.ps1 -Unsigned`，脚本会下载并校验官方压缩包，并构建本地测试程序。此程序不能用作官方更新。发布者操作和设备测试见 [维护指南](MAINTAINING.md)。

CI quota routing: spending limit/budget 耗尽属额度耗尽、切 240；付款失败/卡异常不切；判定失败/超时默认 route=hosted，不挂发布链。
